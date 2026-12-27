
use super::*;
use crate::errors::{AppError, AppResult};
use std::sync::atomic::{AtomicUsize, Ordering};

fn block_on<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(future)
}

fn assert_same_error(left: &AppError, right: &AppError) {
    assert_eq!(left.code, right.code);
    assert_eq!(left.params, right.params);
    assert_eq!(left.detail, right.detail);
}

#[test]
fn a_command_waiting_on_a_large_task_stays_small() {
    // Tauri builds each command's future on the main thread, whose stack is
    // 1 MB on Windows. A launch held inline (twice) overflowed it.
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
                        Err::<u32, AppError>(
                            AppError::new("resource.manualDownload")
                                .with_param("fileId", "8675309")
                                .with_detail("manual download required"),
                        )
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
                        Ok::<u32, AppError>(99)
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
    let after: AppResult<u32> = runtime.block_on(ledger.once(Some("error-1"), async {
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

#[test]
fn aurora_refreshes_replay_the_original_snapshot_without_retaining_value_trees() {
    use serde_json::{json, Value};
    let ledger = RequestLedger::default();
    let dir = crate::staging::StagingDirectory::create(
        std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
    ).unwrap();
    let fixture = |revision| json!({
        "revision": revision, "instances": [{"name": "Aurora", "notes": "Aurora".repeat(2000)}],
    });
    block_on(async {
        for n in 0..30 {
            let id = format!("Aurora-{n}");
            let reply = ledger.snapshot(Some(&id), dir.path(), async { Ok::<_, String>(fixture(n)) }).await;
            assert_eq!(reply.unwrap(), fixture(n));
        }
        let replay = ledger.snapshot(Some("Aurora-0"), dir.path(), async { Err::<Value, _>("ran again".to_owned()) }).await;
        assert_eq!(replay.unwrap(), fixture(0));
    });
    let entries = ledger.entries.lock().unwrap();
    assert_eq!(entries.len(), 30);
    assert!(!entries.values().any(|e| e.cell.is::<OnceCell<Result<Value, String>>>()));
}

#[test]
fn aurora_over_budget_snapshots_and_errors_replay_until_idle_expiry() {
    let dir = crate::staging::StagingDirectory::create(
        std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
    ).unwrap();
    let start = Instant::now();
    let now = Arc::new(Mutex::new(start));
    let clock = now.clone();
    let mut ledger = RequestLedger::with_clock(DEFAULT_TTL, Arc::new(move || *clock.lock().unwrap()));
    Arc::get_mut(&mut ledger.snapshots).unwrap().limit = 128;
    let small = serde_json::json!({"name": "Aurora"});
    let large = serde_json::json!({"name": "Aurora", "instances": (0..500).collect::<Vec<_>>()});
    block_on(async {
        for (id, reply) in [("Aurora-small", Ok(small)), ("Aurora-big", Ok(large)), ("Aurora-error", Err("Aurora".to_string()))] {
            let first = ledger.snapshot(Some(id), dir.path(), async { reply.clone() }).await;
            assert_eq!(first, reply);
            let again = ledger.snapshot(Some(id), dir.path(), async { panic!("Aurora ran twice") }).await;
            assert_eq!(again, reply);
        }
        let used = ledger.snapshots.used.load(Ordering::Relaxed);
        assert!(used > 0 && used <= 128);
        *now.lock().unwrap() = start + Duration::from_secs(599);
        ledger.expire();
        assert_eq!(ledger.entries.lock().unwrap().len(), 3);
        *now.lock().unwrap() = start + Duration::from_secs(600);
        ledger.expire();
        assert!(ledger.entries.lock().unwrap().is_empty());
        assert_eq!(ledger.snapshots.used.load(Ordering::Relaxed), 0);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    });
}

fn aurora_version(n: usize) -> crate::models::InstalledVersion {
    crate::models::InstalledVersion {
        id: format!("Aurora-{n}"), version_type: "release".into(), installed: true,
        launchable: false, reason: Some("Aurora test version".into()), reason_code: Some("fixture".into()),
        java_major: Some(21), loader: "fabric".into(), loader_version: "0.16.9".into(),
        effective_loader: Some(("fabric".into(), "0.16.9".into(), true)),
    }
}

#[test]
fn aurora_scan_replays_the_wire_reply_and_shares_the_bootstrap_budget() {
    use crate::launch_commands::scan_reply;
    let dir = crate::staging::StagingDirectory::create(
        std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
    ).unwrap();
    let ledger = RequestLedger::default();
    block_on(async {
        let first = scan_reply(&ledger, dir.path(), Some("Aurora-scan"), async {
            Ok((0..500).map(aurora_version).collect())
        }).await.unwrap();
        let replay = scan_reply(&ledger, dir.path(), Some("Aurora-scan"), async {
            panic!("Aurora scan repeated")
        }).await.unwrap();
        let wire = serde_json::to_value(&first).unwrap();
        assert_eq!(wire, serde_json::to_value(&replay).unwrap());
        assert!(wire[0].get("loader").is_none());
        let used = ledger.snapshots.used.load(Ordering::Relaxed);
        assert!(used > 0 && used < serde_json::to_vec(&wire).unwrap().len());
        ledger.snapshot(Some("Aurora-bootstrap"), dir.path(), async { Ok(wire) }).await.unwrap();
        assert!(ledger.snapshots.used.load(Ordering::Relaxed) > used);
    });
}
