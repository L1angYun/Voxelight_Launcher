//! One queue per Java process. The two readers never hold a lock across I/O.
//! The worker owns file order and sends that same sequence to the window.

use crate::models::LogEvent;
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, Weak},
    time::{Duration, Instant},
};

const MAX_LINES: usize = 2048;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const BATCH_LINES: usize = 64;
const BATCH_BYTES: usize = 128 * 1024;
const LATENCY: Duration = Duration::from_millis(125);

#[derive(Default)]
pub(crate) struct GameLogs(Mutex<Vec<Weak<Queue>>>);

struct Queue {
    id: String,
    pending: Mutex<Pending>,
    wake: Condvar,
    delivered: Condvar,
}

#[derive(Default)]
struct Pending {
    lines: VecDeque<LogEvent>,
    bytes: usize,
    skipped: u64,
    received: u64,
    delivered: u64,
    flush_through: u64,
    closed: bool,
    exiting: bool,
}

/// The last reader closes the queue. The worker can then drain and return.
pub(crate) struct GameOutput(Arc<Queue>);

impl Drop for GameOutput {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.0.wake.notify_one();
    }
}

/// A concurrent launcher close waits for crash evidence and exit publication too.
pub(crate) struct Finalizing(Arc<Queue>);

impl Drop for Finalizing {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).exiting = false;
        self.0.delivered.notify_all();
    }
}

impl GameOutput {
    pub(crate) fn exiting(&self) -> Finalizing {
        self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).exiting = true;
        Finalizing(self.0.clone())
    }

    pub(crate) fn push(&self, level: &str, line: &str) {
        let message = crate::redaction::redact(line);
        let queue = &self.0;
        let mut pending = queue.pending.lock().unwrap_or_else(|e| e.into_inner());
        // Sequence and timestamp at admission, never at disk write time.
        let event = queue.event(level, message);
        pending.received += 1;
        pending.bytes += event.message.len();
        pending.lines.push_back(event);
        // Prefer the tail (often the only crash evidence). The next batch
        // starts with an explicit gap in the same place on both destinations.
        while pending.lines.len() > MAX_LINES || pending.bytes > MAX_BYTES {
            let Some(oldest) = pending.lines.pop_front() else {
                break;
            };
            pending.bytes -= oldest.message.len();
            pending.skipped += 1;
        }
        if pending.lines.len() <= 1 || pending.lines.len() >= BATCH_LINES || pending.bytes >= BATCH_BYTES {
            queue.wake.notify_one();
        }
    }
}

impl GameLogs {
    pub(crate) fn start(
        &self,
        id: &str,
        directory: PathBuf,
        mut emit: impl FnMut(&[LogEvent]) -> Result<(), String> + Send + 'static,
    ) -> (Arc<GameOutput>, tauri::async_runtime::JoinHandle<()>) {
        let queue = Arc::new(Queue {
            id: id.to_owned(),
            pending: Mutex::default(),
            wake: Condvar::new(),
            delivered: Condvar::new(),
        });
        let input = Arc::new(GameOutput(queue.clone()));
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|other| other.strong_count() != 0);
        active.push(Arc::downgrade(&queue));
        drop(active);
        let worker = tauri::async_runtime::spawn_blocking(move || {
            while let Some((mut batch, through)) = queue.take() {
                let records: Vec<_> = batch
                    .iter()
                    .map(|line| format!("{} [{}] {}\n", line.timestamp, line.level, line.message))
                    .collect();
                if let Err(error) = crate::process_output::append_logs(&directory, &records) {
                    eprintln!(
                        "[voxelight/game] cannot write {} output records: {error}",
                        batch.len()
                    );
                    batch.push(queue.event(
                        "warn",
                        format!("Could not write {} game output records to disk.", batch.len()),
                    ));
                }
                if let Err(error) = emit(&batch) {
                    eprintln!("[voxelight/game] cannot deliver game output: {error}");
                    let warning = format!(
                        "{} [warn] Could not deliver {} game output records to the window.\n",
                        chrono::Utc::now().to_rfc3339(),
                        batch.len()
                    );
                    let _ = crate::process_output::append_log(&directory, &warning);
                }
                queue.pending.lock().unwrap_or_else(|e| e.into_inner()).delivered = through;
                queue.delivered.notify_all();
            }
        });
        (input, worker)
    }

    /// Capture a watermark instead of waiting for a still-running game to stop.
    /// The save coordinator cancels a slow close and leaves the writer intact.
    pub(crate) fn flush(&self) -> bool {
        let queues: Vec<_> = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        let deadline = Instant::now() + Duration::from_secs(5);
        for queue in queues {
            let mut pending = queue.pending.lock().unwrap_or_else(|e| e.into_inner());
            let target = pending.received;
            pending.flush_through = target;
            queue.wake.notify_one();
            let remaining = deadline.saturating_duration_since(Instant::now());
            let (pending, _) = queue
                .delivered
                .wait_timeout_while(pending, remaining, |p| p.exiting || p.delivered < target)
                .unwrap_or_else(|e| e.into_inner());
            if pending.exiting || pending.delivered < target {
                return false;
            }
        }
        true
    }
}

impl Queue {
    fn event(&self, level: &str, message: String) -> LogEvent {
        LogEvent {
            game_id: Some(self.id.clone()),
            level: level.into(),
            message,
            timestamp: chrono::Utc::now().to_rfc3339(),
        }
    }

    fn take(&self) -> Option<(Vec<LogEvent>, u64)> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let pending = self
            .wake
            .wait_while(pending, |p| !p.closed && p.received == p.delivered)
            .unwrap_or_else(|e| e.into_inner());
        if pending.received == pending.delivered {
            return None;
        }
        let (mut pending, _) = self
            .wake
            .wait_timeout_while(pending, LATENCY, |p| {
                !p.closed
                    && p.flush_through <= p.delivered
                    && p.lines.len() < BATCH_LINES
                    && p.bytes < BATCH_BYTES
            })
            .unwrap_or_else(|e| e.into_inner());
        let mut batch = Vec::with_capacity(BATCH_LINES);
        let skipped = std::mem::take(&mut pending.skipped);
        if skipped != 0 {
            let mut gap = self.event(
                "warn",
                format!("Game output queue full. Skipped {skipped} lines."),
            );
            if let Some(first) = pending.lines.front() {
                gap.timestamp.clone_from(&first.timestamp);
            }
            batch.push(gap);
        }
        let mut bytes = 0;
        while batch.len() < BATCH_LINES {
            let Some(line) = pending.lines.front() else { break };
            if bytes != 0 && bytes + line.message.len() > BATCH_BYTES {
                break;
            }
            bytes += line.message.len();
            batch.push(pending.lines.pop_front().unwrap());
        }
        pending.bytes -= bytes;
        Some((batch, pending.received - pending.lines.len() as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn directory() -> crate::staging::StagingDirectory {
        crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
        )
        .unwrap()
    }

    #[test]
    fn aurora_drains_a_partial_batch_to_disk_and_the_page_with_original_times() {
        let dir = directory();
        let logs = GameLogs::default();
        let (sent, pages) = mpsc::channel();
        let (input, writer) = logs.start("Aurora", dir.path().into(), move |batch| {
            sent.send(batch.to_vec()).unwrap();
            Ok(())
        });
        input.push("game", "Aurora --accessToken AuroraFixtureValue");
        input.push("warn", "Aurora final line");
        let before_exit = chrono::Utc::now();
        drop(input);
        tauri::async_runtime::block_on(writer).unwrap();
        let batches: Vec<_> = pages.into_iter().collect();
        assert_eq!(batches.len(), 1);
        let lines = &batches[0];
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].level, "game");
        assert!(!lines[0].message.contains("AuroraFixtureValue"));
        assert_eq!(lines[1].message, "Aurora final line");
        assert_eq!(lines[1].level, "warn");
        let text = std::fs::read_to_string(dir.path().join("launcher-current.log")).unwrap();
        let mut file = text.lines();
        for line in lines {
            assert_eq!(line.game_id.as_deref(), Some("Aurora"));
            assert!(line.timestamp.parse::<chrono::DateTime<chrono::Utc>>().unwrap() <= before_exit);
            assert_eq!(
                file.next().unwrap(),
                format!("{} [{}] {}", line.timestamp, line.level, line.message)
            );
        }
        assert_eq!(file.next(), None);
    }

    #[test]
    fn aurora_flush_waits_for_delivery_without_stalling_a_full_pipe_queue() {
        let dir = directory();
        let logs = Arc::new(GameLogs::default());
        let (sent, pages) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        let mut first = true;
        let (input, writer) = logs.start("Aurora", dir.path().into(), move |batch| {
            sent.send(batch.to_vec()).unwrap();
            if first {
                first = false;
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            Ok(())
        });
        input.push("game", "Aurora");
        assert_eq!(pages.recv_timeout(Duration::from_secs(5)).unwrap().len(), 1);
        let (done, finished) = mpsc::channel();
        let closing = logs.clone();
        let close = std::thread::spawn(move || done.send(closing.flush()).unwrap());
        assert!(finished.recv_timeout(Duration::from_millis(50)).is_err());

        for n in 0..MAX_LINES + 7 {
            input.push("game", &format!("Aurora {n}"));
        }
        drop(input);
        go.send(()).unwrap();
        assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
        close.join().unwrap();
        tauri::async_runtime::block_on(writer).unwrap();
        let lines = pages
            .into_iter()
            .flat_map(|batch| {
                assert!(batch.len() <= BATCH_LINES);
                batch
            })
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), MAX_LINES + 1);
        assert_eq!(lines[0].level, "warn");
        assert!(lines[0].message.contains("7 lines"));
        for (n, line) in lines[1..].iter().enumerate() {
            assert_eq!(line.message, format!("Aurora {}", n + 7));
        }
        let file = std::fs::read_to_string(dir.path().join("launcher-current.log")).unwrap();
        assert!(file.contains(&lines[0].message));
        assert_eq!(file.lines().count(), MAX_LINES + 2);
    }

    #[test]
    fn aurora_close_waits_through_crash_processing_even_with_an_empty_queue() {
        let dir = directory();
        let logs = Arc::new(GameLogs::default());
        let (input, writer) = logs.start("Aurora", dir.path().into(), |_| Ok(()));
        let finalizing = input.exiting();
        drop(input);
        tauri::async_runtime::block_on(writer).unwrap();
        let (done, finished) = mpsc::channel();
        let close = std::thread::spawn(move || done.send(logs.flush()).unwrap());
        assert!(finished.recv_timeout(Duration::from_millis(50)).is_err());
        drop(finalizing);
        assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
        close.join().unwrap();
    }

    #[test]
    fn aurora_large_records_hit_the_byte_budget_before_the_line_limit() {
        let queue = Arc::new(Queue {
            id: "Aurora".into(),
            pending: Mutex::default(),
            wake: Condvar::new(),
            delivered: Condvar::new(),
        });
        let input = GameOutput(queue.clone());
        let message = "A".repeat(64 * 1024);
        for _ in 0..=MAX_BYTES / message.len() {
            input.push("game", &message);
        }
        let pending = queue.pending.lock().unwrap();
        assert_eq!(pending.bytes, MAX_BYTES);
        assert_eq!(pending.skipped, 1);
        drop(pending);
        drop(input);
        let (batch, _) = queue.take().unwrap();
        assert_eq!(batch[0].level, "warn");
        assert_eq!(batch.len(), 1 + BATCH_BYTES / message.len());
    }

    #[test]
    fn aurora_reports_failed_writes_to_the_page_and_keeps_the_output() {
        let dir = directory();
        std::fs::create_dir(dir.path().join("launcher-current.log")).unwrap();
        let (sent, pages) = mpsc::channel();
        let (input, writer) = GameLogs::default().start("Aurora", dir.path().into(), move |batch| {
            sent.send(batch.to_vec()).unwrap();
            Ok(())
        });
        input.push("warn", "Aurora final line");
        drop(input);
        tauri::async_runtime::block_on(writer).unwrap();
        let batch = pages.recv().unwrap();
        assert_eq!(batch[0].message, "Aurora final line");
        assert!(batch[1].message.contains("write"));
    }
}
