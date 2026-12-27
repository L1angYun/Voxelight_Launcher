//! The pipe readers never wait for the disk or the window. One worker per
//! game writes batches, then waits for the controller to apply each sequence.
use crate::models::LogEvent;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, Weak},
    task::{Context, Waker},
    time::{Duration, Instant},
};

const MAX_LINES: usize = 2048;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const BATCH_LINES: usize = 64;
const BATCH_BYTES: usize = 128 * 1024;
const LATENCY: Duration = Duration::from_millis(125);
const ACK_TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Default, Clone)]
pub(crate) struct GameLogs(Arc<Mutex<Vec<Weak<Queue>>>>);

#[derive(Default, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OutputStatus {
    pub(crate) skipped: u64,
    pub(crate) file_failed: bool,
    pub(crate) page_failed: bool,
    pub(crate) truncated: bool,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Batch<'a> {
    game_id: &'a str,
    sequence: u64,
    skipped: u64,
    // The file's gap marker comes first. The page translates the cumulative count.
    gap: bool,
    lines: &'a [LogEvent],
    discard: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Receipt {
    game_id: String,
    sequence: u64,
}

struct Queue {
    id: String,
    pending: Mutex<Pending>,
    wake: Condvar,
    changed: Condvar,
}

#[derive(Default)]
struct Pending {
    lines: VecDeque<LogEvent>,
    bytes: usize,
    skipped: u64,
    received: u64,
    processed: u64,
    awaiting: Option<u64>,
    flush_through: u64,
    closed: bool,
    exiting: bool,
    discard: bool,
    status: OutputStatus,
    delivery_failed: bool,
    page_unconfirmed: bool,
    generation: u64,
    probes: Vec<Option<(u64, Option<Waker>)>>,
}

pub(crate) struct GameOutput(Arc<Queue>);

impl Drop for GameOutput {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.0.wake.notify_one();
    }
}

/// Keep the close barrier in place through the Java evidence save and exit event.
pub(crate) struct Finalizing(Arc<Queue>);

impl Drop for Finalizing {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).exiting = false;
        self.0.changed.notify_all();
    }
}

/// A close asks both readers to poll through their buffered data and the
/// watcher to check the child. A probe lives until EOF or observed exit.
pub(crate) struct Probe {
    queue: Arc<Queue>,
    index: usize,
}

impl Probe {
    pub(crate) fn register(&self, cx: &Context<'_>) -> u64 {
        let mut p = self.queue.pending.lock().unwrap_or_else(|e| e.into_inner());
        let (_, waker) = p.probes[self.index].as_mut().unwrap();
        if !waker.as_ref().is_some_and(|w| w.will_wake(cx.waker())) {
            *waker = Some(cx.waker().clone());
        }
        p.generation
    }

    pub(crate) fn idle(&self, generation: u64) {
        let mut p = self.queue.pending.lock().unwrap_or_else(|e| e.into_inner());
        let (observed, _) = p.probes[self.index].as_mut().unwrap();
        if *observed < generation {
            *observed = generation;
            self.queue.changed.notify_all();
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.queue
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .probes[self.index] = None;
        self.queue.changed.notify_all();
    }
}

impl GameOutput {
    pub(crate) fn probe(&self) -> Arc<Probe> {
        let mut p = self.0.pending.lock().unwrap_or_else(|e| e.into_inner());
        let index = p.probes.len();
        p.probes.push(Some((0, None)));
        Arc::new(Probe {
            queue: self.0.clone(),
            index,
        })
    }

    pub(crate) fn exiting(&self) -> Finalizing {
        self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).exiting = true;
        Finalizing(self.0.clone())
    }

    pub(crate) fn discard(&self) {
        self.0.pending.lock().unwrap_or_else(|e| e.into_inner()).discard = true;
    }

    pub(crate) fn incomplete(&self) {
        self.0
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status
            .truncated = true;
    }

    pub(crate) fn push(&self, level: &str, line: &str) {
        let message = crate::redaction::redact(line);
        let queue = &self.0;
        let mut pending = queue.pending.lock().unwrap_or_else(|e| e.into_inner());
        let event = queue.event(level, message);
        pending.received += 1;
        pending.bytes += event.message.len();
        pending.lines.push_back(event);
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
    pub(crate) fn acknowledge(&self, receipt: Receipt) {
        let queue = self
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .find(|q| q.id == receipt.game_id);
        if let Some(queue) = queue {
            queue.acknowledge(receipt.sequence);
        }
    }

    #[cfg(test)]
    pub(crate) fn start(
        &self,
        id: &str,
        directory: PathBuf,
        mut emit: impl FnMut(&[LogEvent]) -> Result<(), String> + Send + 'static,
    ) -> (Arc<GameOutput>, tauri::async_runtime::JoinHandle<OutputStatus>) {
        let page = self.clone();
        self.start_with_ack(id, directory, move |batch| {
            emit(batch.lines)?;
            page.acknowledge(Receipt {
                game_id: batch.game_id.into(),
                sequence: batch.sequence,
            });
            Ok(())
        })
    }

    pub(crate) fn start_with_ack(
        &self,
        id: &str,
        directory: PathBuf,
        mut emit: impl FnMut(Batch<'_>) -> Result<(), String> + Send + 'static,
    ) -> (Arc<GameOutput>, tauri::async_runtime::JoinHandle<OutputStatus>) {
        let queue = Arc::new(Queue {
            id: id.to_owned(),
            pending: Mutex::default(),
            wake: Condvar::new(),
            changed: Condvar::new(),
        });
        let input = Arc::new(GameOutput(queue.clone()));
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        active.retain(|other| other.strong_count() != 0);
        active.push(Arc::downgrade(&queue));
        drop(active);
        let worker = tauri::async_runtime::spawn_blocking(move || {
            while let Some((mut lines, through, skipped, gap)) = queue.take() {
                let records: Vec<_> = lines
                    .iter()
                    .map(|line| format!("{} [{}] {}\n", line.timestamp, line.level, line.message))
                    .collect();
                // A partial append is possible. Retrying the entire write could duplicate records.
                let failed = crate::process_output::append_logs(&directory, &records).is_err();
                if failed {
                    eprintln!("[voxelight/game] failed to write {} game records", lines.len());
                    lines.push(queue.event(
                        "warn",
                        format!("Could not write {} game output records to disk.", lines.len()),
                    ));
                }
                let batch = Batch {
                    game_id: &queue.id,
                    sequence: through,
                    skipped,
                    gap,
                    lines: &lines,
                    discard: false,
                };
                let sent = queue.send(batch, &mut emit, &directory);
                let mut p = queue.pending.lock().unwrap_or_else(|e| e.into_inner());
                p.status.file_failed |= failed;
                p.status.page_failed |= !sent;
                p.delivery_failed = failed || !sent;
                p.page_unconfirmed = !sent;
                p.processed = through;
                queue.changed.notify_all();
            }
            let (discard, sequence, mut status) = {
                let p = queue.pending.lock().unwrap_or_else(|e| e.into_inner());
                (p.discard, p.received + 1, p.status)
            };
            if discard {
                let batch = Batch {
                    game_id: &queue.id,
                    sequence,
                    skipped: status.skipped,
                    gap: false,
                    lines: &[],
                    discard: true,
                };
                status.page_failed |= !queue.send(batch, &mut emit, &directory);
            }
            status
        });
        (input, worker)
    }

    pub(crate) fn flush(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let queues: Vec<_> = self.0.lock().unwrap_or_else(|e| e.into_inner())
                .iter().filter_map(Weak::upgrade).collect();
            // Wake every reader and watcher before waiting on any one game.
            let requests: Vec<_> = queues.iter().map(|queue| queue.probe()).collect();
            for (queue, &(generation, _)) in queues.iter().zip(&requests) {
                let pending = queue.pending.lock().unwrap_or_else(|e| e.into_inner());
                let (p, _) = queue.changed.wait_timeout_while(
                    pending, deadline.saturating_duration_since(Instant::now()), |p| p.busy(generation),
                ).unwrap_or_else(|e| e.into_inner());
                if p.busy(generation) || p.delivery_failed {
                    return false;
                }
            }

            // Inspect one consistent snapshot. A later receipt may have given
            // an earlier game time to exit or print more. Probe again after
            // such a change, including any registrations during the wait.
            let active = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let states: Vec<_> = queues.iter().map(|q| q.pending.lock().unwrap_or_else(|e| e.into_inner())).collect();
            if states.iter().any(|p| p.delivery_failed) {
                return false;
            }
            // Our strong references keep every original queue registered.
            if active.iter().filter(|q| q.strong_count() != 0).count() == queues.len()
                && states.iter().zip(&requests).all(|(p, &(generation, received))| {
                    !p.busy(generation) && p.received == received
                })
            {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
        }
    }
}

impl Pending {
    fn busy(&self, generation: u64) -> bool {
        self.exiting || self.processed != self.received
            || self.probes.iter().flatten().any(|(observed, _)| *observed < generation)
    }
}

impl Queue {
    fn probe(&self) -> (u64, u64) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        // A quiet game has no new batch to demonstrate recovery. Confirm a
        // warning on both outputs without duplicating a partial disk append.
        if p.delivery_failed && !p.closed && p.received == p.processed {
            let warning = self.event("warn", "Some earlier game output could not be confirmed.".into());
            p.bytes += warning.message.len();
            p.lines.push_back(warning);
            p.received += 1;
        }
        p.generation += 1;
        p.flush_through = p.received;
        self.wake.notify_one();
        let request = (p.generation, p.received);
        let wakers: Vec<_> = p.probes.iter().flatten().filter_map(|(_, w)| w.clone()).collect();
        drop(p);
        for waker in wakers {
            waker.wake();
        }
        request
    }

    fn acknowledge(&self, sequence: u64) {
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if p.awaiting == Some(sequence) {
            p.awaiting = None;
            self.changed.notify_all();
        }
    }

    fn send(
        &self,
        batch: Batch<'_>,
        emit: &mut impl FnMut(Batch<'_>) -> Result<(), String>,
        directory: &Path,
    ) -> bool {
        let sequence = batch.sequence;
        let mut p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        p.awaiting = Some(sequence);
        // Even with a backlog after an outage, wait for each receipt.
        // Bound the extra delay while the window remains unresponsive.
        let backlogged = p.page_unconfirmed && !batch.discard && !p.lines.is_empty();
        let timeout = if backlogged { Duration::from_millis(25) } else { ACK_TIMEOUT };
        drop(p);
        for _ in 0..3 {
            if emit(batch).is_err() {
                std::thread::sleep(Duration::from_millis(25));
                continue;
            }
            let p = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            let (p, _) = self
                .changed
                .wait_timeout_while(p, timeout, |p| p.awaiting.is_some())
                .unwrap_or_else(|e| e.into_inner());
            if p.awaiting.is_none() {
                return true;
            }
        }
        let warning = format!(
            "{} [warn] Game output sequence {sequence} was not confirmed by the window.\n",
            chrono::Utc::now().to_rfc3339()
        );
        eprintln!("[voxelight/game] {warning}");
        let _ = crate::process_output::append_log(directory, &warning);
        false
    }

    fn event(&self, level: &str, message: String) -> LogEvent {
        LogEvent {
            game_id: Some(self.id.clone()),
            level: level.into(),
            message,
            timestamp: chrono::Utc::now().to_rfc3339(),
        }
    }

    fn take(&self) -> Option<(Vec<LogEvent>, u64, u64, bool)> {
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let pending = self
            .wake
            .wait_while(pending, |p| !p.closed && p.received == p.processed)
            .unwrap_or_else(|e| e.into_inner());
        if pending.received == pending.processed {
            return None;
        }
        let (mut pending, _) = self
            .wake
            .wait_timeout_while(pending, LATENCY, |p| {
                !p.closed
                    && p.flush_through <= p.processed
                    && p.lines.len() < BATCH_LINES
                    && p.bytes < BATCH_BYTES
            })
            .unwrap_or_else(|e| e.into_inner());
        let mut batch = Vec::with_capacity(BATCH_LINES);
        let skipped = std::mem::take(&mut pending.skipped);
        if skipped != 0 {
            pending.status.skipped += skipped;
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
        Some((
            batch,
            pending.received - pending.lines.len() as u64,
            pending.status.skipped,
            skipped != 0,
        ))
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
        let status = tauri::async_runtime::block_on(writer).unwrap();
        assert_eq!(status.skipped, 7);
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
    fn aurora_close_rechecks_the_first_game_after_the_second_games_receipt() {
        let dir = directory();
        let logs = GameLogs::default();
        let (a, first) = logs.start("Aurora A", dir.path().into(), |_| Ok(()));
        let (sent, pages) = mpsc::channel();
        let (b, second) = logs.start_with_ack("Aurora B", dir.path().into(), move |batch| {
            sent.send(batch.sequence).unwrap();
            Ok(())
        });
        let watcher = b.probe();
        b.push("game", "Aurora B");
        let closing = logs.clone();
        let (done, finished) = mpsc::channel();
        let close = std::thread::spawn(move || done.send(closing.flush()).unwrap());
        let sequence = pages.recv_timeout(Duration::from_secs(5)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while b.0.pending.lock().unwrap().generation == 0 {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let finalizing = a.exiting();
        a.push("game", "Aurora A final");
        drop(a);
        drop(watcher);
        logs.acknowledge(Receipt { game_id: "Aurora B".into(), sequence });
        let early = finished.recv_timeout(Duration::from_millis(100));
        tauri::async_runtime::block_on(first).unwrap();
        drop(finalizing);
        drop(b);
        tauri::async_runtime::block_on(second).unwrap();
        assert!(early.is_err(), "close missed the first game's exit");
        assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
        close.join().unwrap();
    }

    #[test]
    fn aurora_idle_game_can_confirm_delivery_on_the_next_close() {
        let dir = directory();
        let logs = GameLogs::default();
        let mut attempts = 0;
        let (input, writer) = logs.start("Aurora", dir.path().into(), move |_| {
            attempts += 1;
            if attempts <= 3 { Err("offline".into()) } else { Ok(()) }
        });
        input.push("game", "Aurora");
        assert!(!logs.flush());
        let recovered = logs.flush();
        drop(input);
        assert!(tauri::async_runtime::block_on(writer).unwrap().page_failed);
        assert!(recovered);
    }

    #[test]
    fn aurora_delivery_recovers_without_erasing_earlier_disk_and_page_warnings() {
        let dir = directory();
        let path = dir.path().join("launcher-current.log");
        std::fs::create_dir(&path).unwrap();
        let logs = GameLogs::default();
        let page = logs.clone();
        let (input, writer) = logs.start_with_ack("Aurora", dir.path().into(), move |batch| {
            if batch.sequence == 1 { return Err("Aurora offline".into()); }
            page.acknowledge(Receipt { game_id: batch.game_id.into(), sequence: batch.sequence });
            Ok(())
        });
        input.push("game", "Aurora offline");
        assert!(!logs.flush());
        std::fs::remove_dir(&path).unwrap();
        input.push("game", "Aurora restored");
        let recovered = logs.flush();
        drop(input);
        let status = tauri::async_runtime::block_on(writer).unwrap();
        assert!(status.file_failed && status.page_failed);
        assert!(recovered);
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
            changed: Condvar::new(),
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
        let (batch, _, skipped, gap) = queue.take().unwrap();
        assert!(gap);
        assert_eq!(skipped, 1);
        assert_eq!(batch[0].level, "warn");
        assert_eq!(batch.len(), 1 + BATCH_BYTES / message.len());
    }

    #[test]
    fn aurora_an_emitter_error_cannot_satisfy_flush() {
        let dir = directory();
        let logs = GameLogs::default();
        let (input, writer) = logs.start("Aurora", dir.path().into(), |_| Err("Aurora offline".into()));
        input.push("game", "Aurora");
        let flushed = logs.flush();
        drop(input);
        tauri::async_runtime::block_on(writer).unwrap();
        assert!(!flushed);
    }

    #[test]
    fn aurora_close_checks_the_watcher_before_accepting_an_empty_queue() {
        let dir = directory();
        let logs = Arc::new(GameLogs::default());
        let (input, writer) = logs.start("Aurora", dir.path().into(), |_| Ok(()));
        let (done, finished) = mpsc::channel();
        let watcher = input.probe();
        let close = std::thread::spawn(move || done.send(logs.flush()).unwrap());
        let early = finished.recv_timeout(Duration::from_millis(100));
        let guard = input.exiting();
        drop(watcher);
        input.push("game", "Aurora last bytes");
        drop(input);
        tauri::async_runtime::block_on(writer).unwrap();
        drop(guard);
        assert!(early.is_err(), "close overtook the watcher");
        assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
        close.join().unwrap();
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
        assert!(tauri::async_runtime::block_on(writer).unwrap().file_failed);
        let batch = pages.recv().unwrap();
        assert_eq!(batch[0].message, "Aurora final line");
        assert!(batch[1].message.contains("write"));
    }

    #[test]
    fn aurora_close_needs_a_matching_page_receipt_even_after_send_succeeds() {
        let dir = directory();
        let logs = GameLogs::default();
        let (sent, pages) = mpsc::channel();
        let (input, writer) = logs.start_with_ack("Aurora", dir.path().into(), move |batch| {
            sent.send(batch.sequence).unwrap();
            Ok(())
        });
        input.push("game", "Aurora");
        let closing = logs.clone();
        let (done, finished) = mpsc::channel();
        let close = std::thread::spawn(move || done.send(closing.flush()).unwrap());
        let sequence = pages.recv_timeout(Duration::from_secs(5)).unwrap();
        for (id, seq) in [("other", sequence), ("Aurora", sequence + 1)] {
            logs.acknowledge(Receipt {
                game_id: id.into(),
                sequence: seq,
            });
        }
        assert!(finished.recv_timeout(Duration::from_millis(50)).is_err());
        logs.acknowledge(Receipt {
            game_id: "Aurora".into(),
            sequence,
        });
        assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
        close.join().unwrap();
        drop(input);
        assert!(!tauri::async_runtime::block_on(writer).unwrap().page_failed);
    }

    #[test]
    fn aurora_a_missing_listener_has_a_bounded_explicit_failure() {
        let dir = directory();
        let logs = GameLogs::default();
        let (sent, received) = mpsc::channel();
        let (input, writer) = logs.start_with_ack("Aurora", dir.path().into(), move |batch| {
            sent.send(batch.sequence).unwrap();
            Ok(())
        });
        input.push("game", "Aurora final output");
        drop(input);
        let status = tauri::async_runtime::block_on(writer).unwrap();
        assert!(status.page_failed);
        assert!(!status.file_failed);
        assert_eq!(received.into_iter().collect::<Vec<_>>(), [1, 1, 1]);
        let text = std::fs::read_to_string(dir.path().join("launcher-current.log")).unwrap();
        assert_eq!(text.matches("Aurora final output").count(), 1);
        assert!(text.contains("not confirmed"));
    }

    #[test]
    fn aurora_failed_registration_retries_the_same_sequence_then_discards() {
        let dir = directory();
        let logs = GameLogs::default();
        let page = logs.clone();
        let (sent, received) = mpsc::channel();
        let mut first = true;
        let (input, writer) = logs.start_with_ack("Aurora", dir.path().into(), move |batch| {
            sent.send((batch.sequence, batch.discard)).unwrap();
            if first {
                first = false;
                return Err("offline".into());
            }
            page.acknowledge(Receipt {
                game_id: batch.game_id.to_owned(),
                sequence: batch.sequence,
            });
            Ok(())
        });
        input.push("game", "Aurora");
        input.discard();
        drop(input);
        assert!(!tauri::async_runtime::block_on(writer).unwrap().page_failed);
        assert_eq!(
            received.into_iter().collect::<Vec<_>>(),
            [(1, false), (1, false), (2, true)]
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("launcher-current.log"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
}
