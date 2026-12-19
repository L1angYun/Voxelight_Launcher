// SPDX-License-Identifier: GPL-3.0-only
use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::OnceCell;

const DEFAULT_TTL: Duration = Duration::from_secs(10 * 60);

struct Entry {
    cell: Arc<dyn Any + Send + Sync>,
    finished_at: Mutex<Option<Instant>>,
}

type Clock = dyn Fn() -> Instant + Send + Sync;

/// Runs a replayed IPC command at most once per request id.
pub(crate) struct RequestLedger {
    entries: Mutex<HashMap<String, Arc<Entry>>>,
    ttl: Duration,
    clock: Arc<Clock>,
}

impl Default for RequestLedger {
    fn default() -> Self {
        Self::with_clock(DEFAULT_TTL, Arc::new(Instant::now))
    }
}

impl RequestLedger {
    fn with_clock(ttl: Duration, clock: Arc<Clock>) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            ttl,
            clock,
        }
    }

    /// The task goes on the heap before anything waits on it. Tauri builds each
    /// command's future on the main thread, whose stack is 1 MB on Windows, and
    /// a launch held inline, once for each branch below, overflowed it.
    pub(crate) fn once<'a, T, F>(&'a self, request_id: Option<&'a str>, run: F) -> impl Future<Output = T> + 'a
    where
        T: Clone + Send + Sync + 'static,
        F: Future<Output = T> + 'a,
    {
        self.once_boxed(request_id, Box::pin(run))
    }

    async fn once_boxed<T, F>(&self, request_id: Option<&str>, run: Pin<Box<F>>) -> T
    where
        T: Clone + Send + Sync + 'static,
        F: Future<Output = T>,
    {
        let Some(id) = request_id.filter(|id| valid_id(id)) else {
            return run.await;
        };
        let now = (self.clock)();
        let entry = {
            let mut entries = self.entries.lock().unwrap_or_else(|error| error.into_inner());
            entries.retain(|_, entry| {
                let finished = entry
                    .finished_at
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                match *finished {
                    Some(at) => now.saturating_duration_since(at) < self.ttl,
                    None => true,
                }
            });
            if entries
                .get(id)
                .is_some_and(|entry| !entry.cell.is::<OnceCell<T>>())
            {
                entries.remove(id);
            }
            entries
                .entry(id.to_owned())
                .or_insert_with(|| {
                    let cell: Arc<dyn Any + Send + Sync> =
                        Arc::new(OnceCell::<T>::new());
                    Arc::new(Entry {
                        cell,
                        finished_at: Mutex::new(None),
                    })
                })
                .clone()
        };
        let cell = Arc::downcast::<OnceCell<T>>(Arc::clone(&entry.cell))
            .expect("request ledger entry type was checked under the lock");
        let weak = Arc::downgrade(&entry);
        let clock = Arc::clone(&self.clock);
        let value = cell
            .get_or_init(|| async {
                let value = run.await;
                if let Some(entry) = weak.upgrade() {
                    let mut finished = entry
                        .finished_at
                        .lock()
                        .unwrap_or_else(|error| error.into_inner());
                    if finished.is_none() {
                        *finished = Some(clock());
                    }
                }
                value
            })
            .await;
        value.clone()
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct TestError {
        code: &'static str,
        params: Vec<(&'static str, &'static str)>,
        detail: &'static str,
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Runtime::new().unwrap().block_on(future)
    }

    fn assert_same_error(left: &TestError, right: &TestError) {
        assert_eq!(left.code, right.code);
        assert_eq!(left.params, right.params);
        assert_eq!(left.detail, right.detail);
    }

    #[test]
    fn a_command_waiting_on_a_large_task_stays_small() {
        // Tauri builds each command's future on the main thread, whose stack is
        // 1 MB on Windows. A command holding the call inline overflowed it.
        let ledger = RequestLedger::default();
        let task = || async {
            let buffer = [7u8; 256 * 1024];
            tokio::task::yield_now().await;
            buffer[buffer.len() - 1]
        };
        assert!(std::mem::size_of_val(&task()) >= 256 * 1024);
        let command = async { ledger.once(Some("launch-1"), task()).await };
        assert!(
            std::mem::size_of_val(&command) < 4096,
            "a command holding the call takes {} bytes",
            std::mem::size_of_val(&command),
        );
        let without_id = async { ledger.once(None, task()).await };
        assert!(std::mem::size_of_val(&without_id) < 4096);
        assert_eq!(block_on(command), 7);
        assert_eq!(block_on(without_id), 7);
    }

    #[test]
    fn concurrent_calls_with_one_id_run_once_and_share_the_value() {
        let ledger = Arc::new(RequestLedger::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let gate = Arc::new(tokio::sync::Notify::new());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (first, second) = runtime.block_on(async {
            let first = {
                let ledger = ledger.clone();
                let runs = runs.clone();
                let gate = gate.clone();
                tokio::spawn(async move {
                    ledger
                        .once(Some("install-1"), async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            let _ = started_tx.send(());
                            gate.notified().await;
                            41u32
                        })
                        .await
                })
            };
            started_rx.await.unwrap();
            let second = {
                let ledger = ledger.clone();
                let runs = runs.clone();
                tokio::spawn(async move {
                    ledger
                        .once(Some("install-1"), async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            99u32
                        })
                        .await
                })
            };
            tokio::task::yield_now().await;
            gate.notify_one();
            (first.await.unwrap(), second.await.unwrap())
        });
        assert_eq!((first, second), (41, 41));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_call_after_it_finished_gets_the_stored_value_without_running() {
        let ledger = RequestLedger::default();
        let runs = AtomicUsize::new(0);
        block_on(async {
            let first = ledger
                .once(Some("finished-1"), async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    5u32
                })
                .await;
            let second = ledger
                .once(Some("finished-1"), async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    9u32
                })
                .await;
            assert_eq!(first, 5);
            assert_eq!(second, 5);
        });
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_error_result_is_shared_like_a_value() {
        let ledger = Arc::new(RequestLedger::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let gate = Arc::new(tokio::sync::Notify::new());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (first, second) = runtime.block_on(async {
            let first = {
                let ledger = ledger.clone();
                let runs = runs.clone();
                let gate = gate.clone();
                tokio::spawn(async move {
                    ledger
                        .once(Some("error-1"), async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            let _ = started_tx.send(());
                            gate.notified().await;
                            Err::<u32, TestError>(TestError {
                                code: "resource.manualDownload",
                                params: vec![("fileId", "8675309")],
                                detail: "manual download required",
                            })
                        })
                        .await
                })
            };
            started_rx.await.unwrap();
            let second = {
                let ledger = ledger.clone();
                let runs = runs.clone();
                tokio::spawn(async move {
                    ledger
                        .once(Some("error-1"), async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            Ok::<u32, TestError>(99)
                        })
                        .await
                })
            };
            tokio::task::yield_now().await;
            gate.notify_one();
            (first.await.unwrap(), second.await.unwrap())
        });
        let first = first.expect_err("the first call fails");
        let second = second.expect_err("the duplicate call gets the same error");
        assert_same_error(&first, &second);
        let after: Result<u32, TestError> = runtime.block_on(ledger.once(Some("error-1"), async {
            runs.fetch_add(1, Ordering::SeqCst);
            Ok(99)
        }));
        assert_same_error(&first, &after.expect_err("the stored error is returned again"));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn different_ids_run_separately() {
        let ledger = RequestLedger::default();
        let runs = AtomicUsize::new(0);
        block_on(async {
            let left = ledger
                .once(Some("left-1"), async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    1u32
                })
                .await;
            let right = ledger
                .once(Some("right-1"), async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    2u32
                })
                .await;
            assert_eq!((left, right), (1, 2));
        });
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn no_id_and_invalid_ids_always_run() {
        let ledger = RequestLedger::default();
        let runs = Arc::new(AtomicUsize::new(0));
        let long = "a".repeat(65);
        let valid = format!("{}{}", "a".repeat(62), "-1");
        assert_eq!(valid.len(), 64);
        block_on(async {
            for _ in 0..2 {
                ledger
                    .once(None, async {
                        runs.fetch_add(1, Ordering::SeqCst);
                    })
                    .await;
            }
            for id in ["", "bad_id", "has space", long.as_str(), "slash/"] {
                for _ in 0..2 {
                    ledger
                        .once(Some(id), async {
                            runs.fetch_add(1, Ordering::SeqCst);
                        })
                        .await;
                }
            }
            assert_eq!(runs.load(Ordering::SeqCst), 12);
            for attempt in 0..2 {
                let counter = runs.clone();
                ledger
                    .once(Some(valid.as_str()), async move {
                        counter.fetch_add(1, Ordering::SeqCst);
                        attempt
                    })
                    .await;
            }
        });
        assert_eq!(runs.load(Ordering::SeqCst), 13);
    }

    #[test]
    fn a_finished_entry_older_than_ten_minutes_is_dropped_and_a_running_one_is_not() {
        let start = Instant::now();
        let now = Arc::new(Mutex::new(start));
        let clock: Arc<Clock> = {
            let now = now.clone();
            Arc::new(move || *now.lock().unwrap())
        };
        let ledger = Arc::new(RequestLedger::with_clock(Duration::from_secs(10 * 60), clock));
        let runs = Arc::new(AtomicUsize::new(0));
        block_on(async {
            let finished = ledger
                .once(Some("finished"), async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    1u32
                })
                .await;
            assert_eq!(finished, 1);
            *now.lock().unwrap() = start + Duration::from_secs(599);
            let reused = ledger
                .once(Some("finished"), async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    2u32
                })
                .await;
            assert_eq!(reused, 1);
            assert_eq!(runs.load(Ordering::SeqCst), 1);

            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let gate = Arc::new(tokio::sync::Notify::new());
            let running = {
                let ledger = ledger.clone();
                let runs = runs.clone();
                let gate = gate.clone();
                tokio::spawn(async move {
                    ledger
                        .once(Some("running"), async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            let _ = started_tx.send(());
                            gate.notified().await;
                            10u32
                        })
                        .await
                })
            };
            started_rx.await.unwrap();
            *now.lock().unwrap() = start + Duration::from_secs(601);
            let triggered = ledger
                .once(Some("trigger"), async { 3u32 })
                .await;
            assert_eq!(triggered, 3);
            {
                let entries = ledger.entries.lock().unwrap();
                assert!(!entries.contains_key("finished"), "the expired entry is pruned");
                assert!(entries.contains_key("running"), "a running entry is never pruned");
            }
            let after_expiry = ledger
                .once(Some("finished"), async {
                    runs.fetch_add(1, Ordering::SeqCst);
                    4u32
                })
                .await;
            assert_eq!(after_expiry, 4);

            let duplicate = {
                let ledger = ledger.clone();
                let runs = runs.clone();
                tokio::spawn(async move {
                    ledger
                        .once(Some("running"), async move {
                            runs.fetch_add(1, Ordering::SeqCst);
                            99u32
                        })
                        .await
                })
            };
            tokio::task::yield_now().await;
            gate.notify_one();
            assert_eq!(running.await.unwrap(), 10);
            assert_eq!(duplicate.await.unwrap(), 10);
            assert_eq!(runs.load(Ordering::SeqCst), 3);
        });
    }
}
