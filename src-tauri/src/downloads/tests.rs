use crate::{downloads::*, part_store::{Algo, PartKey, PartStore}, state::LauncherState};
use futures_util::FutureExt;
use std::sync::{atomic::AtomicBool, mpsc};

#[test]
fn paused_transfer_does_not_spend_its_stall_budget() {
    let control = DownloadControl::default();
    let task = control.begin("resource", "fixture", "Fixture").unwrap();
    control.set_stall_limit(Duration::from_millis(100));
    tauri::async_runtime::block_on(async {
        let (sent, received) = tokio::sync::oneshot::channel();
        let pause = async {
            control.set_paused(&task, true);
            tokio::time::sleep(Duration::from_millis(200)).await;
            control.set_paused(&task, false);
            let _ = sent.send(());
        };
        let (result, _) = futures_util::future::join(
            crate::parts::within_stall(&&control, received), pause,
        ).await;
        result.unwrap().unwrap();
        let stalled = crate::parts::within_stall(&&control, std::future::pending::<()>()).await;
        assert_eq!(stalled.unwrap_err(), crate::parts::STALLED);
    });
    control.finish(&task, None);
}

#[test]
fn m04_cancellation_cannot_disappear_between_queued_and_running() {
    let control = Arc::new(DownloadControl::default());
    let (running, observed) = mpsc::channel();
    let (released, resume_publish) = mpsc::channel();
    let resume_publish = Mutex::new(resume_publish);
    let first_publication = AtomicBool::new(true);
    control.set_emitter(move |snapshot| {
        if snapshot
            .tasks
            .last()
            .is_some_and(|task| task.status == "running")
            && first_publication.swap(false, Ordering::Relaxed)
        {
            running.send(()).unwrap();
            resume_publish.lock().unwrap().recv().unwrap();
        }
    });
    let task = control.enqueue("install", "fixture", "Fixture").unwrap();
    let preparation = {
        let control = control.clone();
        let task = task.clone();
        std::thread::spawn(move || control.activate(&task))
    };
    observed.recv_timeout(Duration::from_secs(3)).unwrap();
    // Running became observable while activation's publication was still in flight.
    // Cancellation must target that exact task even in this gap.
    control.cancel(&task);
    released.send(()).unwrap();
    assert!(preparation.join().unwrap());
    assert_eq!(
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(control.checkpoint())
            .unwrap_err(),
        CANCELLED
    );
    control.finish(&task, Some(CANCELLED));
    assert_eq!(control.list()[0].status, "cancelled");
}

#[test]
fn m04_late_old_journal_write_cannot_replace_a_terminal_snapshot() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/m04-probes")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&directory).unwrap();
    let control = Arc::new(DownloadControl::load(directory.clone(), 0, &Default::default()).unwrap());
    let task = control.begin("install", "fixture", "Fixture").unwrap();

    // Hold an in-flight progress mutation until a terminal writer attempts to
    // proceed. The terminal mutation cannot overtake the progress journal write.
    let (entered, observe_edit) = mpsc::channel();
    let (release, allow_edit) = mpsc::channel();
    let early = {
        let control = control.clone();
        std::thread::spawn(move || {
            control.mutate(true, |state| {
                let job = &mut state.jobs[0];
                job.completed = 1;
                entered.send(()).unwrap();
                allow_edit.recv_timeout(Duration::from_secs(3)).unwrap();
                Some(())
            })
        })
    };
    observe_edit.recv_timeout(Duration::from_secs(3)).unwrap();
    let (attempt, attempted) = mpsc::channel();
    let terminal = {
        let (control, task) = (control.clone(), task.clone());
        std::thread::spawn(move || {
            attempt.send(()).unwrap();
            control.finish(&task, None);
        })
    };
    attempted.recv_timeout(Duration::from_secs(3)).unwrap();
    release.send(()).unwrap();
    assert!(early.join().unwrap().is_some());
    terminal.join().unwrap();

    let bytes = fs::read(directory.join("download-jobs.json")).unwrap();
    let mut disk = serde_json::from_slice::<Vec<DownloadJob>>(&bytes).unwrap();
    let disk = disk.pop().unwrap();
    assert_eq!(disk.id, task);
    assert_eq!(disk.completed, 1);
    assert_eq!(disk.status, "completed");
    assert_eq!(control.list()[0].status, "completed");
    fs::remove_dir_all(directory).unwrap();
}

#[test]
fn m01_every_terminal_result_publishes_a_new_revision_without_later_progress() {
    let control = DownloadControl::default();
    let (sender, events) = mpsc::channel();
    control.set_emitter(move |snapshot| sender.send(snapshot).unwrap());
    let first = control.enqueue("install", "one", "fixture").unwrap();
    let first_priority = events.recv().unwrap();
    assert_eq!(first_priority.tasks[0].status, "queued");
    assert!(control.activate(&first));
    let running = events.recv().unwrap();
    assert_eq!(running.tasks[0].status, "running");
    assert!(running.revision > first_priority.revision);
    control.finish(&first, None);
    let complete = events.recv().unwrap();
    assert_eq!(complete.tasks[0].status, "completed");
    assert!(complete.revision > running.revision);
    assert_eq!(control.snapshot().revision, complete.revision);

    let another = control.begin("resource", "two", "fixture").unwrap();
    let active = events.recv().unwrap();
    control.finish(&another, Some("fixture failure"));
    let fail = events.recv().unwrap();
    assert_eq!(fail.tasks[1].status, "failed");
    assert!(fail.revision > active.revision);

    let last = control.enqueue("launch", "three", "fixture").unwrap();
    let queued = events.recv().unwrap();
    control.cancel(&last);
    let cancelled = events.recv().unwrap();
    assert_eq!(cancelled.tasks[2].status, "cancelled");
    assert!(cancelled.revision > queued.revision);
    control.finish(&last, None);
    assert!(
        events.try_recv().is_err(),
        "a stale finish cannot replace a terminal state"
    );
}

#[test]
fn finishing_an_old_task_preserves_the_active_tasks_pause_and_cancellation() {
    let control = DownloadControl::default();
    let old = control.begin("install", "old", "Old").unwrap();
    control.finish(&old, None);
    let active = control.begin("launch", "fixture", "Active").unwrap();
    control.set_paused(&active, true);
    control.finish(&old, None);
    control.set_paused(&old, false);
    control.cancel(&old);
    assert_eq!(
        *control.active_signal().unwrap().borrow(),
        RunSignal::Paused
    );
    control.cancel(&active);
    control.finish(&old, None);
    assert_eq!(
        *control.active_signal().unwrap().borrow(),
        RunSignal::Cancelled
    );
    control.finish(&active, Some(CANCELLED));
    assert!(control.active_signal().is_none());
    assert_eq!(control.list()[1].status, "cancelled");
}

#[test]
fn paused_operation_cancels_promptly_and_next_job_can_run() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = DownloadControl::default();
        let task = control.begin("install", "test", "Test").unwrap();
        control.set_paused(&task, true);
        let waiter = control.checkpoint();
        tokio::pin!(waiter);
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut waiter)
            .await
            .is_err());
        control.cancel(&task);
        assert_eq!(waiter.await.unwrap_err(), CANCELLED);
        control.finish(&task, Some(CANCELLED));
        let next = control.begin("install", "next", "Next").unwrap();
        assert!(control.checkpoint().await.is_ok());
        control.finish(&next, None);
    });
}

#[test]
fn cancelling_during_final_verification_prevents_java_spawn() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = DownloadControl::default();
        let task = control.begin("launch", "test", "Test").unwrap();
        let result = control.start_game_checked(&task, |claim| {
            // The last classpath entry makes us fall back to stock.
            control.cancel(&task);
            claim()?;
            Ok("spawned")
        }).await;
        assert_eq!(result.unwrap_err(), CANCELLED);
    });
}

#[test]
fn a_pause_during_verification_rechecks_before_claiming_spawn() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = DownloadControl::default();
        let task = control.begin("launch", "test", "Test").unwrap();
        let mut checks = 0;
        let start = control.start_game_checked(&task, |claim| {
            checks += 1;
            if checks == 1 {
                control.set_paused(&task, true);
            }
            claim()?;
            Ok(checks)
        });
        tokio::pin!(start);
        assert!(futures_util::FutureExt::now_or_never(&mut start).is_none());
        control.set_paused(&task, false);
        assert_eq!(start.await.unwrap(), 2);
        control.cancel(&task);
        assert!(control.checkpoint().await.is_ok());
    });
}

#[test]
fn a_helper_process_starts_only_while_its_task_runs_and_in_one_order_with_cancel() {
    use std::sync::atomic::AtomicUsize;
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = Arc::new(DownloadControl::default());
        let starts = AtomicUsize::new(0);
        let start = || {
            starts.fetch_add(1, Ordering::SeqCst);
            Ok(())
        };
        // A cancel that returned before the start wins.
        let task = control.begin("install", "test", "Test").unwrap();
        control.cancel(&task);
        assert_eq!(control.spawn_unless_cancelled(start).await.unwrap_err(), CANCELLED);
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        control.finish(&task, Some(CANCELLED));

        // A paused task starts once it is resumed.
        let task = control.begin("install", "next", "Next").unwrap();
        control.set_paused(&task, true);
        let waiter = control.spawn_unless_cancelled(start);
        tokio::pin!(waiter);
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut waiter).await.is_err());
        control.set_paused(&task, false);
        assert!(waiter.await.unwrap().is_ok());
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        // A cancel that comes during the start waits for it, so the task's
        // cancellable wait sees the process and ends it.
        let (inside, entered) = std::sync::mpsc::channel();
        let canceller = {
            let (control, task) = (control.clone(), task.clone());
            std::thread::spawn(move || {
                entered.recv().unwrap();
                control.cancel(&task);
                std::time::Instant::now()
            })
        };
        let finished = control.spawn_unless_cancelled(|| {
            inside.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            Ok(std::time::Instant::now())
        }).await.unwrap().unwrap();
        assert!(canceller.join().unwrap() >= finished);
        assert_eq!(control.checkpoint().await.unwrap_err(), CANCELLED);
        control.finish(&task, Some(CANCELLED));
    });
}

#[test]
fn progress_is_stamped_at_source_and_stale_pause_or_cancel_does_not_touch_the_next_job() {
    let control = DownloadControl::default();
    let first = control.begin("install", "same", "Fixture").unwrap();
    let progress = control
        .record_progress(ProgressEvent {
            task_id: String::new(),
            operation: String::new(),
            version_id: "same".into(),
            stage: "download".into(),
            completed: 1,
            total: 2,
            bytes_completed: 100,
            bytes_total: 200,
            message: "fixture".into(),
        })
        .unwrap();
    control.finish(&first, None);
    let next = control.begin("launch", "same", "Fixture").unwrap();
    control.cancel(&first);
    control.set_paused(&first, true);
    assert_eq!(progress.operation, "install");
    assert_eq!(progress.task_id, first);
    let next_row = control
        .list()
        .into_iter()
        .find(|job| job.id == next)
        .unwrap();
    assert_eq!(next_row.status, "running");
    assert_eq!(next_row.completed, 0);
    assert_eq!(*control.active_signal().unwrap().borrow(), RunSignal::Ready);
}

#[test]
fn progress_bursts_publish_one_task_snapshot_but_every_progress_event() {
    let control = DownloadControl::default();
    let (sender, events) = mpsc::channel();
    control.set_emitter(move |snapshot| {
        let _ = sender.send(snapshot);
    });
    let task = control.begin("install", "fixture", "Fixture").unwrap();
    let _started = events.recv_timeout(Duration::from_secs(1)).unwrap();
    for completed in 1..=100u64 {
        let event = control
            .record_progress(ProgressEvent {
                task_id: String::new(),
                operation: String::new(),
                version_id: "fixture".into(),
                stage: "download".into(),
                completed: completed as usize,
                total: 100,
                bytes_completed: completed,
                bytes_total: 100,
                message: format!("fixture {completed}"),
            })
            .expect("progress is stamped");
        assert_eq!(event.task_id, task);
        assert_eq!(event.operation, "install");
        assert_eq!(event.completed, completed as usize);
    }
    let mut snapshots = Vec::new();
    while let Ok(snapshot) = events.try_recv() {
        snapshots.push(snapshot);
    }
    assert!(
        snapshots.len() <= 1,
        "a burst of progress folds into one task snapshot, got {}",
        snapshots.len()
    );
    assert_eq!(control.snapshot().tasks[0].completed, 100);

    let done = control
        .record_progress(ProgressEvent {
            task_id: String::new(),
            operation: String::new(),
            version_id: "fixture".into(),
            stage: "complete".into(),
            completed: 100,
            total: 100,
            bytes_completed: 100,
            bytes_total: 100,
            message: "fixture done".into(),
        })
        .unwrap();
    assert_eq!(done.stage, "complete");
    let stage_change = events
        .recv_timeout(Duration::from_secs(1))
        .expect("a stage change publishes immediately");
    assert_eq!(stage_change.tasks[0].stage, "complete");
    assert_eq!(stage_change.tasks[0].completed, 100);
    control.finish(&task, None);
    assert_eq!(
        events.recv_timeout(Duration::from_secs(1)).unwrap().tasks[0].status,
        "completed"
    );
}

#[test]
fn reserve_launch_task_runs_its_journal_write_off_the_ui_thread() {
    let source = include_str!("../download_commands.rs");
    let (_, rest) = source.split_once("pub async fn reserve_launch_task(").expect(
        "reserve_launch_task must be async so Tauri does not run it on the UI thread",
    );
    let body = &rest[..rest.find("#[tauri::command]").unwrap_or(rest.len())];
    assert!(
        body.contains("spawn_blocking"),
        "the launch reservation journal write must run on the blocking pool"
    );
}

#[test]
fn concurrent_bandwidth_slices_share_the_limit_and_observe_a_raise() {
    let clock = tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap();
    clock.block_on(async {
        let control = DownloadControl::default();
        control.set_limit(1);
        // Idle time before the first two requests must not bank any quota.
        tokio::time::advance(Duration::from_secs(2)).await;
        let start = tokio::time::Instant::now();
        let foreground = async { control.throttle(512).await.unwrap(); start.elapsed() };
        let preview = async { control.throttle_preview(512).await.unwrap(); start.elapsed() };
        let (a, b) = futures_util::future::join(foreground, preview).await;
        assert!(a.min(b) >= Duration::from_millis(700), "both tasks get a slice before either finishes");
        assert!((0.91..=1.11).contains(&a.max(b).as_secs_f64()), "foreground {a:?}, preview {b:?}");
        let raised = control.throttle(1024);
        pin_mut!(raised);
        assert!(futures_util::poll!(&mut raised).is_pending());
        control.set_limit(1024);
        tokio::time::timeout(Duration::from_millis(150), raised).await.unwrap().unwrap();
    });
}

#[test]
fn a_high_limit_is_reached_with_small_chunks() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        // Each chunk is worth 1.6 ms, far less than a Windows timer tick.
        let control = DownloadControl::default();
        control.set_limit(10 * 1024);
        let start = Instant::now();
        let connection = || async { for _ in 0..64 { control.throttle(16 * 1024).await.unwrap(); } };
        futures_util::future::join4(connection(), connection(), connection(), connection()).await;
        let seconds = start.elapsed().as_secs_f64();
        assert!((0.3..0.8).contains(&seconds), "4 MiB at 10 MiB/s took {seconds} s");
    });
}

#[test]
fn cancelling_a_large_reservation_does_not_delay_preview_or_the_next_download() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = DownloadControl::default();
        control.set_limit(1);
        let id = control.begin("install", "fixture", "Fixture").unwrap();
        let large = control.throttle(1024 * 1024);
        pin_mut!(large);
        assert!(futures_util::poll!(&mut large).is_pending());
        let preview = control.throttle_preview(1024);
        pin_mut!(preview);
        assert!(futures_util::poll!(&mut preview).is_pending());
        control.cancel(&id);
        assert_eq!(large.await.unwrap_err(), CANCELLED);
        control.finish(&id, Some(CANCELLED));
        control.set_limit(1024);
        tokio::time::timeout(Duration::from_millis(500), async {
            preview.await.unwrap();
            control.throttle(1024).await.unwrap();
        }).await.unwrap();
    });
}

#[test]
fn passive_preview_preserves_foreground_cancellation_and_reserves_the_same_quota() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = DownloadControl::default();
        control.set_limit(1000);
        let pending = control.begin("install", "fixture", "Fixture only").unwrap();
        control.cancel(&pending);
        let before = *control.next_slot.lock().await;
        control.throttle_preview(1024).await.unwrap();
        let preview_slot = *control.next_slot.lock().await;
        assert!(preview_slot >= before + Duration::from_millis(1));
        assert!(control.checkpoint().await.is_err());
        assert_eq!(control.list().len(), 1);
        control.finish(&pending, Some(CANCELLED));
        let next = control.begin("install", "another", "Fixture only").unwrap();
        control.throttle(1024).await.unwrap();
        assert!(*control.next_slot.lock().await >= preview_slot + Duration::from_millis(1));
        control.finish(&next, None);
    });
}

struct Journal(PathBuf);

impl Journal {
    fn new(rows: serde_json::Value) -> Self {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/u0256-probes").join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        if !rows.is_null() {
            fs::write(directory.join("download-jobs.json"), serde_json::to_vec(&rows).unwrap()).unwrap();
        }
        Self(directory)
    }
    fn load(&self) -> DownloadControl {
        DownloadControl::load(self.0.clone(), 0, &Default::default()).unwrap()
    }
    fn corrupt_copies(&self) -> usize {
        fs::read_dir(&self.0).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("download-jobs-corrupt-")).count()
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn row(id: &str, kind: &str, target: &str, status: &str) -> serde_json::Value {
    serde_json::json!({
        "id": id, "kind": kind, "target": target, "label": "Fixture", "status": status, "stage": status,
        "completed": 0, "total": 0, "bytesCompleted": 0, "bytesTotal": 0, "message": "", "error": null,
        "createdAt": "2026-11-20T00:00:00Z", "updatedAt": "2026-11-20T00:00:00Z"
    })
}

fn job(control: &DownloadControl, id: &str) -> DownloadJob {
    control.list().into_iter().find(|job| job.id == id).unwrap()
}

fn code(error: String) -> String {
    crate::errors::expected(error).code
}

#[test]
fn u0256_an_old_journal_loads_and_only_legacy_installs_are_retryable() {
    let journal = Journal::new(serde_json::json!([
        row("old-install", "install", "1.20.1", "failed"),
        row("old-resource", "resource", "AANobbMI", "failed"),
        row("old-loader", "loader", "1.20.1", "failed"),
        row("old-running", "install", "1.21", "running"),
    ]));
    let control = journal.load();
    assert_eq!(journal.corrupt_copies(), 0, "the history is kept");
    assert!(job(&control, "old-install").retryable, "an old install row retries by its target");
    assert!(!job(&control, "old-resource").retryable, "no payload, no runner");
    assert!(!job(&control, "old-loader").retryable, "an old loader row never recorded its loader");
    let interrupted = job(&control, "old-running");
    assert_eq!(interrupted.status, "interrupted");
    assert!(interrupted.retryable);
}

#[test]
fn empty_character_preview_history_is_migrated_once_without_touching_other_rows() {
    let mut with_file = row("preview-file", PREVIEW_TASK_KIND, "alex", "completed");
    with_file["completed"] = serde_json::json!(1);
    with_file["total"] = serde_json::json!(1);
    with_file["bytesCompleted"] = serde_json::json!(64);
    with_file["bytesTotal"] = serde_json::json!(64);
    let mut planned = row("preview-planned", PREVIEW_TASK_KIND, "steve", "failed");
    planned["total"] = serde_json::json!(2);
    let journal = Journal::new(serde_json::json!([
        row("preview-empty", PREVIEW_TASK_KIND, "steve", "completed"),
        row("preview-interrupted", PREVIEW_TASK_KIND, "alex", "running"),
        with_file,
        planned,
        row("install", "install", "1.20.1", "completed"),
    ]));

    let control = journal.load();
    let ids = |control: &DownloadControl| control.list().into_iter().map(|job| job.id).collect::<Vec<_>>();
    assert_eq!(ids(&control), ["preview-file", "preview-planned", "install"]);
    assert_eq!((job(&control, "preview-file").completed, job(&control, "preview-file").total), (1, 1));
    assert_eq!(job(&control, "preview-planned").total, 2);
    assert_eq!(job(&control, "install").status, "completed");

    // The migration is persisted, so the next start and the frontend never
    // see the empty preview rows again.
    let saved: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
    assert_eq!(saved.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["preview-file", "preview-planned", "install"]);
    let reloaded = journal.load();
    assert_eq!(ids(&reloaded), ["preview-file", "preview-planned", "install"]);

    // A new character preview is passive: it may run, but it never becomes
    // a journal row or a history entry, even before the next start.
    let preview = control.enqueue(PREVIEW_TASK_KIND, "steve", "角色预览").unwrap();
    assert_eq!(ids(&control), ["preview-file", "preview-planned", "install"]);
    let saved: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
    assert!(!saved.iter().any(|job| job.id == preview));
    let reloaded = journal.load();
    assert_eq!(ids(&reloaded), ["preview-file", "preview-planned", "install"]);
}

#[test]
fn u0256_an_unknown_payload_loads_as_not_retryable_without_losing_history() {
    let mut future = row("future", "loader", "1.20.1", "failed");
    future["retry"] = serde_json::json!({"v": 99, "request": {"kind": "teleport"}});
    let mut odd = row("odd", "install", "1.20.1", "failed");
    odd["retry"] = serde_json::json!({"v": 1, "request": {"kind": "install", "versionId": "1.20.1", "extra": true}});
    // Readable fields under a newer version may mean something else there.
    let mut newer = row("newer", "install", "1.20.1", "failed");
    newer["retry"] = serde_json::json!({"v": 2, "request": {"kind": "install", "versionId": "1.20.1"}});
    // A resource payload from before resources could be retried may hold a
    // Create whose instance was made: it is not offered.
    let mut legacy = row("legacy", "resource", "fixture-project", "interrupted");
    legacy["retry"] = serde_json::json!({"v": 1, "request": {"kind": "resource", "request": {
        "source": "modrinth", "projectId": "fixture-project", "resourceType": "mod",
        "target": {"mode": "create", "gameVersion": "1.21.1", "loader": "fabric", "loaderVersion": null, "name": "Fixture"}
    }}});
    let journal = Journal::new(serde_json::json!([future, odd, newer, legacy, row("kept", "install", "1.19", "completed")]));
    let control = journal.load();
    assert_eq!(journal.corrupt_copies(), 0);
    assert_eq!(control.list().len(), 5);
    assert!(!job(&control, "future").retryable);
    assert!(!job(&control, "newer").retryable, "a newer payload version is not read as this one");
    assert!(!job(&control, "legacy").retryable, "a version-1 resource payload is not offered");
    assert_eq!(job(&control, "legacy").retry_request(), None);
    assert!(!job(&control, "odd").retryable, "a payload this build cannot read is never guessed at");
    assert!(!job(&control, "kept").retryable, "completed tasks are not retried");
    assert_eq!(code(control.queue_retry("future").unwrap_err()), "download.retryUnsupported");
}

#[test]
fn aurora_resource_retries_keep_the_destination_across_restarts() {
    let journal = Journal::new(serde_json::Value::Null);
    let request = ResourceRequest {
        source: ResourceSource::Modrinth,
        project_id: "Aurora".into(),
        resource_type: "mod".into(),
        target: ResourceTarget::Existing {
            version_id: "1.21.1".into(), instance_id: Some("Aurora".into()),
            file_id: None, resource_version_id: None,
        },
    };
    let task = {
        let control = journal.load();
        let task = control.reserve_resource(request).unwrap();
        control.bind_resource_destination(&task, "original".into(), None).unwrap();
        task
    };
    let retry = {
        let control = journal.load();
        let (retry, _) = control.queue_retry(&task).unwrap();
        control.bind_resource_destination(&retry, "original".into(), None).unwrap();
        retry
    };
    let control = journal.load();
    let (next, _) = control.queue_retry(&retry).unwrap();
    assert_eq!(control.bind_resource_destination(&next, "replacement".into(), None).unwrap_err(), RETRY_UNSUPPORTED);
    assert!(control.retry_of(&next).is_none());
}

#[test]
fn u0256_payloads_survive_a_restart_and_an_interrupted_task_retries_with_them() {
    let journal = Journal::new(serde_json::Value::Null);
    let request = RetryRequest::Loader { loader: "fabric".into(), game_version: "1.20.1".into(), loader_version: "0.15.11".into() };
    let task = {
        let control = journal.load();
        control.enqueue_recorded("loader", "1.20.1", "安装 fabric", request.clone()).unwrap()
    };
    let control = journal.load();
    let row = job(&control, &task);
    assert_eq!(row.status, "interrupted");
    assert_eq!(row.retry_request(), Some(request.clone()));
    assert!(row.retryable);
    let on_disk = fs::read_to_string(journal.0.join("download-jobs.json")).unwrap();
    assert!(on_disk.contains("\"v\": 1") && on_disk.contains("\"loaderVersion\": \"0.15.11\""), "{on_disk}");
    let (retried, planned) = control.queue_retry(&task).unwrap();
    assert_eq!(planned, request);
    let new_row = job(&control, &retried);
    assert_eq!((new_row.kind.as_str(), new_row.status.as_str(), new_row.retried_from.as_deref()), ("loader", "queued", Some(task.as_str())));
    assert_eq!(new_row.retry_request(), Some(request));
    let old = job(&control, &task);
    assert_eq!((old.status.as_str(), old.retryable), ("interrupted", false), "the old row stays, and is not retried twice");
    assert_eq!(code(control.queue_retry(&task).unwrap_err()), "download.alreadyRetried");
    control.cancel(&retried);
}

#[test]
fn u0256_retry_refuses_live_missing_and_unsupported_tasks() {
    let journal = Journal::new(serde_json::Value::Null);
    let control = journal.load();
    let running = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
    assert_eq!(code(control.queue_retry(&running).unwrap_err()), "download.active");
    assert!(!job(&control, &running).retryable);
    control.set_paused(&running, true);
    assert_eq!(code(control.queue_retry(&running).unwrap_err()), "download.active");
    control.finish(&running, None);
    assert_eq!(code(control.queue_retry(&running).unwrap_err()), "download.retryUnsupported", "a completed task is not retried");
    assert_eq!(code(control.queue_retry("missing").unwrap_err()), "download.notFound");
    // Kinds without a runner: no payload, or a resource payload before its runner exists.
    for kind in ["export", "backup", "restore", "clone", "world-import", "server-start", "launch", "modpack"] {
        let task = control.begin(kind, "fixture", "Fixture").unwrap();
        control.finish(&task, Some("failed"));
        assert!(!job(&control, &task).retryable, "{kind}");
        assert_eq!(code(control.queue_retry(&task).unwrap_err()), "download.retryUnsupported", "{kind}");
    }
    // A resource runs again through its own reservation, claimed only with the identical request.
    let request = ResourceRequest {
        source: ResourceSource::Modrinth,
        project_id: "AANobbMI".into(),
        resource_type: "mod".into(),
        target: ResourceTarget::Existing { version_id: "1.20.1".into(), instance_id: None, file_id: None, resource_version_id: Some("abc".into()) },
    };
    let legacy = control.reserve_resource(request.clone()).unwrap();
    control.finish(&legacy, Some("failed"));
    let reopened = journal.load();
    assert!(!job(&reopened, &legacy).retryable);
    assert!(!reopened.failed_retry_snapshot().0.iter().any(|row| row.id == legacy));
    assert_eq!(reopened.queue_retry(&legacy).unwrap_err(), RETRY_UNSUPPORTED);
    let unbound = control.reserve_resource(request.clone()).unwrap();
    control.cancel(&unbound);
    assert!(!job(&control, &unbound).retryable);
    assert_eq!(control.queue_retry(&unbound).unwrap_err(), RETRY_UNSUPPORTED);
    let resource = control.reserve_resource(request.clone()).unwrap();
    control.bind_resource_destination(&resource, "Aurora".into(), None).unwrap();
    control.finish(&resource, Some("failed"));
    assert!(job(&control, &resource).retryable);
    assert!(control.failed_retry_snapshot().0.iter().any(|row| row.id == resource));
    let (retried, planned) = control.queue_retry(&resource).unwrap();
    assert_eq!(planned, RetryRequest::Resource { request: request.clone() });
    let row = job(&control, &retried);
    assert_eq!((row.kind.as_str(), row.label.as_str()), ("resource", "安装 Modrinth 资源及必需前置"));
    let other = ResourceRequest { project_id: "BBNobbMI".into(), ..request.clone() };
    assert!(control.claim_resource(&retried, other).is_err());
    control.claim_resource(&retried, request.clone()).unwrap();
    assert!(control.claim_resource(&retried, request.clone()).is_err(), "a claim is single-use");
    control.cancel(&retried);
    // A payload edited on disk into one the install would refuse is never offered.
    let edited = control.reserve_resource(ResourceRequest { project_id: "../escape".into(), ..request }).unwrap();
    control.finish(&edited, Some("failed"));
    assert!(!job(&control, &edited).retryable);
    assert_eq!(code(control.queue_retry(&edited).unwrap_err()), "download.retryUnsupported");
}

#[test]
fn u0256_a_resolved_version_replaces_latest_and_a_kept_failure_clears_the_payload() {
    let journal = Journal::new(serde_json::Value::Null);
    let control = journal.load();
    let latest = RetryRequest::Loader { loader: "fabric".into(), game_version: "1.20.1".into(), loader_version: "latest".into() };
    let task = control.begin_recorded("loader", "1.20.1", "安装 fabric", None, latest).unwrap();
    let resolved = RetryRequest::Loader { loader: "fabric".into(), game_version: "1.20.1".into(), loader_version: "0.15.11".into() };
    control.set_retry(&task, Some(resolved.clone()));
    control.finish(&task, Some("network"));
    let (_, planned) = control.queue_retry(&task).unwrap();
    assert_eq!(planned, resolved, "the retry repeats exactly what the first attempt chose");
    let pack = control.begin_recorded("modpack", "pack", "安装 Modrinth 整合包", Some("My pack"), RetryRequest::ModrinthModpack {
        project_id: "pack".into(), modpack_version_id: "v1".into(), name: Some("My pack".into()), include_optional: false,
    }).unwrap();
    control.set_retry(&pack, None);
    control.finish(&pack, Some("kept"));
    assert!(!job(&control, &pack).retryable);
}

#[test]
fn a_published_pack_is_linked_when_the_startup_scan_registers_it() {
    check_published_pack(None, "Pack");
}

#[test]
fn a_published_pack_reclaims_the_isolated_directory_of_a_missing_shared_record() {
    check_published_pack(Some(Instance {
        folder_missing_since: Some(chrono::Utc::now().to_rfc3339()),
        ..Default::default()
    }), "Pack");
}

#[test]
fn a_new_pack_revives_a_reused_hidden_record() {
    check_published_pack(Some(Instance { hidden: true, ..Default::default() }), "Pack");
}

#[test]
fn a_published_pack_does_not_complete_against_a_visible_shared_record() {
    check_published_pack(Some(Instance::default()), "Pack");
}

#[cfg(windows)]
#[test]
fn a_published_pack_recovers_after_a_case_only_rename() {
    check_published_pack(Some(Instance {
        folder_missing_since: Some(chrono::Utc::now().to_rfc3339()),
        ..Default::default()
    }), "pack");
}

fn check_published_pack(previous: Option<Instance>, recorded_version: &str) {
    let journal = Journal::new(serde_json::Value::Null);
    let game = journal.0.join("game");
    let mut data = crate::models::Persisted::default();
    data.config.game_directory = game.display().to_string();
    let pack = Instance { version_id: recorded_version.into(), game_folder: data.config.game_directory.clone(), ..Default::default() };
    let revived = previous.is_some();
    let has_child = previous.as_ref().is_some_and(|record| record.hidden);
    if let Some(record) = previous {
        data.instances.push(Instance {
            id: "old".into(), kind: "version".into(), version_id: pack.version_id.clone(),
            game_folder: pack.game_folder.clone(), game_directory: pack.game_folder.clone(),
            isolated: false, ..record
        });
        if has_child {
            data.instances.push(Instance {
                id: "child".into(), kind: "managed".into(), version_id: "Fabric".into(),
                game_folder: pack.game_folder.clone(), derived_from: Some(pack.version_id.clone()),
                ..Default::default()
            });
        }
    }
    let control = journal.load();
    let task = control.begin_recorded("modpack", "pack", "Pack", None, RetryRequest::ModrinthModpack {
        project_id: "pack".into(), modpack_version_id: "v1".into(), name: None, include_optional: false,
    }).unwrap();
    control.prepare_pack_install(&pack, format!("{:x}", Sha256::digest(b"{}"))).unwrap();
    let folder = game.join("versions/Pack");
    fs::create_dir_all(folder.join("mods")).unwrap();
    if recorded_version != "Pack" && !game.join("versions").join(recorded_version).try_exists().unwrap() {
        return; // Distinct names in a case-sensitive directory.
    }
    fs::write(folder.join(".launcher-pack.json"), b"{}").unwrap();
    fs::write(folder.join("Pack.json"), br#"{"id":"Pack","mainClass":"net.minecraft.client.main.Main"}"#).unwrap();
    drop(control); // Interrupted before instance registration.

    let restored = DownloadControl::load(journal.0.clone(), 0, &data).unwrap();
    let pending = job(&restored, &task);
    assert_eq!(pending.status, "interrupted");
    assert!(!pending.retryable && pending.result_instance_id.is_none());
    assert!(pending.interruption_action.is_none());
    assert_eq!(restored.clear_history(&[], true).unwrap().tasks, 0);
    let mut state = LauncherState::test_fixture(journal.0.clone(), data, crate::storage::test_client());
    state.control = restored;
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let mut saved = state.snapshot().unwrap();
    let scanned = saved.instances.remove(0);
    if has_child {
        assert!(!scanned.hidden, "a child of the old loader hid the new pack");
        assert_eq!(saved.instances[0].derived_from, None);
    }
    assert_eq!(scanned.version_id, "Pack");
    if revived {
        assert_eq!(scanned.id, "old");
    }
    let play = crate::instance_paths::game_directory(&saved.config, "Pack", Some(&scanned)).unwrap();
    assert_eq!(play.canonicalize().unwrap(), folder.canonicalize().unwrap());
    assert!(scanned.isolated && scanned.folder_missing_since.is_none());
    let result = job(&state.control, &task);
    assert_eq!(result.status, "completed");
    assert_eq!(result.result_instance_id, Some(scanned.id));
    assert_eq!(result.result_game_folder, Some(scanned.game_folder));
    assert!(!result.retryable);
    assert_eq!(job(&journal.load(), &task).status, "completed");
    state.update(|data| {
        data.instances[0].hidden = true;
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(state.snapshot().unwrap().instances[0].hidden);
}

#[test]
fn queued_pack_result_survives_reopening_history() {
    let journal = Journal::new(serde_json::Value::Null);
    let control = journal.load();
    let request = RetryRequest::ModrinthModpack {
        project_id: "pack".into(), modpack_version_id: "v1".into(), name: None, include_optional: false,
    };
    let id = control.enqueue_recorded("modpack", "pack", "Pack", request).unwrap();
    let operation = tokio::sync::Mutex::new(());
    let pack = Instance { id: "new".into(), game_folder: "A".into(), ..Default::default() };
    tokio::runtime::Runtime::new().unwrap().block_on(control.run_queued(&operation, &id, || async {
        control.record_instance(&id, &pack);
        assert!(job(&control, &id).result_instance_id.is_none());
        Ok(())
    })).unwrap().unwrap();
    let row = job(&journal.load(), &id);
    assert_eq!(row.result_instance_id.as_deref(), Some("new"));
    assert_eq!(row.result_game_folder.as_deref(), Some("A"));
}

#[test]
fn u0256_a_queued_retry_waits_for_the_operation_lock_and_honours_cancel() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let journal = Journal::new(serde_json::Value::Null);
        let control = journal.load();
        let operation = tokio::sync::Mutex::new(());
        let request = RetryRequest::Install { version_id: "1.20.1".into() };
        let first = control.enqueue_recorded("install", "1.20.1", "Minecraft 1.20.1", request).unwrap();
        control.cancel(&first);
        let (retried, _) = control.queue_retry(&first).unwrap();

        // Behind the lock: the runner does not start until the lock is free.
        let held = operation.lock().await;
        let ran = std::sync::atomic::AtomicBool::new(false);
        let inside = std::sync::Mutex::new(None);
        let run = control.run_queued(&operation, &retried, || async {
            ran.store(true, std::sync::atomic::Ordering::SeqCst);
            // While it runs, the lock is held and the task shows as running.
            *inside.lock().unwrap() = Some((operation.try_lock().is_err(), job(&control, &retried).status));
            Err::<(), String>("synthetic failure".into())
        });
        tokio::pin!(run);
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut run).await.is_err());
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(job(&control, &retried).status, "queued");
        drop(held);
        assert_eq!(run.await, Some(Err("synthetic failure".into())));
        assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(inside.lock().unwrap().take(), Some((true, "running".to_owned())));
        assert!(operation.try_lock().is_ok(), "the lock is released afterwards");
        let row = job(&control, &retried);
        assert_eq!((row.status.as_str(), row.retryable), ("failed", true));

        // Cancelled while waiting: the runner never starts.
        let (again, _) = control.queue_retry(&retried).unwrap();
        let held = operation.lock().await;
        let never = control.run_queued(&operation, &again, || async {
            if true {
                panic!("a cancelled task never runs");
            }
            Ok::<(), String>(())
        });
        tokio::pin!(never);
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut never).await.is_err());
        control.cancel(&again);
        assert_eq!(never.await, None);
        drop(held);
        assert_eq!(job(&control, &again).status, "cancelled");
    });
}

#[test]
fn u0256_two_retries_of_one_task_queue_only_one() {
    let journal = Journal::new(serde_json::Value::Null);
    let control = Arc::new(journal.load());
    let task = control.enqueue_recorded("install", "1.20.1", "Minecraft 1.20.1", RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
    control.cancel(&task);
    let start = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8).map(|_| {
        let control = control.clone();
        let task = task.clone();
        let start = start.clone();
        std::thread::spawn(move || {
            start.wait();
            control.queue_retry(&task).is_ok()
        })
    }).collect();
    let queued = threads.into_iter().map(|thread| thread.join().unwrap()).filter(|ok| *ok).count();
    assert_eq!(queued, 1);
    assert_eq!(control.list().iter().filter(|job| job.retried_from.as_deref() == Some(task.as_str())).count(), 1);
}

fn retry_row(id: &str, kind: &str, target: &str, status: &str, retry: serde_json::Value) -> serde_json::Value {
    let mut row = row(id, kind, target, status);
    row["retry"] = retry;
    row
}

fn payload(kind: &str) -> serde_json::Value {
    match kind {
        "install" => serde_json::json!({"v": 1, "request": {"kind": "install", "versionId": "1.20.1"}}),
        "loader" => serde_json::json!({"v": 1, "request": {"kind": "loader", "loader": "fabric", "gameVersion": "1.20.1", "loaderVersion": "0.15.11"}}),
        _ => unreachable!(),
    }
}

#[test]
fn recorded_retry_keeps_legacy_payloads_and_the_folder_stays_in_the_journal() {
    let journal = Journal::new(serde_json::json!([
        retry_row("old", "install", "1.20.1", "failed", payload("install"))
    ]));
    let control = journal.load();
    let game = journal.0.join("Game");
    control.set_retry_folder(&game.to_string_lossy());
    let (id, _) = control.queue_retry("old").unwrap();
    control.finish(&id, Some("failed"));
    assert_eq!(job(&control, &id).retry, Some(payload("install")));
    let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
    let saved = disk.iter().find(|item| item.id == id).unwrap().retry_folder().unwrap();
    assert_eq!(Path::new(saved), game);
    control.set_retry_folder(&journal.0.join("game").to_string_lossy());
    assert_eq!(control.queue_retry(&id).is_ok(), cfg!(windows));
}

#[test]
fn retry_all_queues_only_failed_retryable_not_yet_retried_tasks_in_history_order() {
    let mut retried = row("retry-queued", "install", "1.20.1", "queued");
    retried["retriedFrom"] = serde_json::json!("failed-already");
    let journal = Journal::new(serde_json::json!([
        row("completed", "install", "1.20.1", "completed"),
        retry_row("failed-install", "install", "1.20.1", "failed", payload("install")),
        retry_row("cancelled", "loader", "1.20.1", "cancelled", payload("loader")),
        retry_row("failed-loader", "loader", "1.20.1", "failed", payload("loader")),
        retry_row("interrupted", "install", "1.20.1", "interrupted", payload("install")),
        row("failed-export", "export", "fixture", "failed"),
        retry_row("failed-already", "install", "1.20.1", "failed", payload("install")),
        retried,
        retry_row("failed-after", "install", "1.20.1", "failed", payload("install")),
    ]));
    let control = journal.load();
    let plan = control.queue_failed_retries().unwrap();
    assert_eq!(plan.skipped, 2, "a non-retryable and an already retried failed task are counted");
    assert_eq!(plan.queued.len(), 3);
    let new_ids: Vec<String> = plan.queued.iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(new_ids, control.list().iter().filter(|job| job.status == "queued").map(|job| job.id.clone()).collect::<Vec<_>>());
    let listed = control.list();
    let retried_from: Vec<&str> = listed
        .iter()
        .filter(|job| job.status == "queued" && job.retried_from.is_some())
        .filter_map(|job| job.retried_from.as_deref())
        .collect();
    assert_eq!(retried_from, ["failed-install", "failed-loader", "failed-after"], "history order");
    for (new_id, request) in &plan.queued {
        let row = job(&control, new_id);
        assert_eq!(row.status, "queued");
        assert_eq!(row.retry_request().as_ref(), Some(request));
    }
    assert_eq!(job(&control, "cancelled").status, "cancelled", "cancelled tasks are not retried");
    assert_eq!(job(&control, "completed").status, "completed", "completed tasks are not retried");
    assert_eq!(job(&control, "interrupted").status, "interrupted", "interrupted tasks are not retried");
    assert_eq!(job(&control, "failed-export").status, "failed");
    assert_eq!(job(&control, "failed-already").status, "failed");
    assert_eq!(job(&control, "retry-queued").retried_from.as_deref(), Some("failed-already"));

    // The saved journal holds the same queued retries, in the same order.
    let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
    let disk_retried: Vec<&str> = disk
        .iter()
        .filter(|job| job.status == "queued")
        .filter_map(|job| job.retried_from.as_deref())
        .collect();
    assert_eq!(disk_retried, ["failed-install", "failed-loader", "failed-after"]);
    assert_eq!(disk.len(), control.list().len());
}

fn kept_part(store: &PartStore, seed: u64, bytes: usize) -> PartKey {
    owned_part(store, seed, bytes, &[])
}

/// A part of `bytes` that the tasks in `owners` used, as their transfers
/// record it; with no owners it has no record (a part from an older build).
fn owned_part(store: &PartStore, seed: u64, bytes: usize, owners: &[&str]) -> PartKey {
    let key = PartKey::new(Algo::Sha1, &format!("{seed:040x}"), bytes as u64).unwrap();
    let mut part = store.open(&key, bytes as u64).unwrap().unwrap();
    for owner in owners {
        part.note_owner(owner);
    }
    part.append(&vec![0x5a; bytes]).unwrap();
    drop(part);
    key
}

fn gone(store: &PartStore, key: &PartKey) -> bool {
    ["part", "json", "owners"].iter().all(|extension| !key.file(store.root(), extension).exists())
}

#[test]
fn aurora_clearing_a_retry_never_revives_an_interrupted_modpack_even_after_restart() {
    let request = RetryRequest::ModrinthModpack {
        project_id: "pack".into(), modpack_version_id: "release".into(), name: None, include_optional: false,
    };
    for legacy in [false, true] {
        let parent = retry_row("original", "modpack", "pack", "interrupted", request.stored());
        let mut rows = vec![parent];
        if legacy {
            let mut child = row("retried", "modpack", "pack", "completed");
            child["retriedFrom"] = serde_json::json!("original");
            rows.push(child);
        }
        let journal = Journal::new(serde_json::json!(rows));
        let control = journal.load();
        if !legacy {
            let (child, _) = control.queue_retry("original").unwrap();
            control.finish(&child, None);
        }
        assert!(!job(&control, "original").retryable);
        assert_eq!(job(&control, "original").interruption_action, Some(InterruptionAction::Dismiss));
        assert_eq!(control.clear_history(&[], true).unwrap().tasks, 2);
        for control in [control, journal.load()] {
            assert!(control.list().is_empty());
            assert!(control.queue_retry("original").is_err());
        }
    }
}

#[test]
fn aurora_history_changed_after_confirmation_keeps_all_rows() {
    let journal = Journal::new(serde_json::json!([row("done", "install", "1.20.1", "completed")]));
    let control = journal.load();
    let seen = control.snapshot().revision;
    let next = control.begin_recorded("install", "1.20.1", "Aurora", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
    control.finish(&next, Some("failed"));
    let result = control.clear_history_if(&[], true, Some(seen), || true);
    assert_eq!(crate::errors::AppError::from(result.err().unwrap()).code, "download.historyChanged");
    assert_eq!(journal.load().list().len(), 2);
}

#[test]
fn clearing_the_history_also_removes_completed_rows_but_keeps_resumable_ones() {
    let journal = Journal::new(serde_json::json!([
        row("completed", "install", "1.20.1", "completed"),
        row("failed-1", "install", "1.20.1", "failed"),
        row("interrupted", "install", "1.20.1", "interrupted"),
        row("cancelled-1", "loader", "1.20.1", "cancelled"),
    ]));
    let control = journal.load();
    let paused = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
    control.set_paused(&paused, true);
    let store = PartStore::new(journal.0.join("parts"));
    let result = control.clear_history(std::slice::from_ref(&store), true).unwrap();
    assert_eq!(result.tasks, 3, "completed, failed and cancelled rows are cleared");
    let listed = control.list();
    let remaining: Vec<&str> = listed.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(remaining, ["interrupted", paused.as_str()], "rows that can resume stay");
    let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
    assert_eq!(disk.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["interrupted", paused.as_str()]);
}

#[test]
fn clear_removes_only_failed_and_cancelled_tasks_and_the_parts_only_they_used() {
    let journal = Journal::new(serde_json::json!([
        row("completed", "install", "1.20.1", "completed"),
        row("failed-1", "install", "1.20.1", "failed"),
        row("interrupted", "install", "1.20.1", "interrupted"),
        row("cancelled-1", "loader", "1.20.1", "cancelled"),
        row("failed-2", "install", "1.20.1", "failed"),
    ]));
    let control = journal.load();
    let paused = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
    control.set_paused(&paused, true);
    assert_eq!(job(&control, &paused).status, "paused");

    let store = PartStore::new(journal.0.join("parts"));
    let failed = owned_part(&store, 1, 24, &["failed-1"]);
    let cancelled = owned_part(&store, 2, 16, &["cancelled-1"]);
    let interrupted = owned_part(&store, 3, 20, &["interrupted"]);
    let shared = owned_part(&store, 6, 8, &["failed-2", "interrupted"]);
    let unrecorded = kept_part(&store, 7, 4);
    let paused_owned = owned_part(&store, 8, 10, &[paused.as_str()]);
    let paused_part = {
        let key = PartKey::new(Algo::Sha1, &format!("{:040x}", 4), 12).unwrap();
        let mut part = store.open(&key, 12).unwrap().unwrap();
        part.append(&[0x5a; 12]).unwrap();
        (key, part)
    };
    fs::write(store.root().join("notes.part"), b"keep").unwrap();

    let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
    assert_eq!(result.tasks, 3);
    assert_eq!(result.bytes, 40, "only the parts no kept task can resume are freed and counted");
    let listed = control.list();
    let remaining: Vec<&str> = listed.iter().map(|job| job.id.as_str()).collect();
    assert_eq!(remaining, ["completed", "interrupted", paused.as_str()], "kept rows keep their order");
    assert_eq!(job(&control, &paused).status, "paused");

    for key in [&failed, &cancelled] {
        assert!(gone(&store, key), "a part only a removed task used is removed with its records");
    }
    assert!(interrupted.file(store.root(), "part").is_file(), "an interrupted task resumes its part");
    assert!(shared.file(store.root(), "part").is_file(), "a part a resumable task also used stays");
    assert!(unrecorded.file(store.root(), "part").is_file(), "a part without a record may be needed");
    assert!(paused_owned.file(store.root(), "part").is_file(), "a paused task resumes its part");
    let (paused_key, paused_part) = paused_part;
    assert!(paused_key.file(store.root(), "part").is_file(), "a part a paused task holds stays");
    assert_eq!(paused_part.done(), 12);
    assert!(store.root().join("notes.part").is_file(), "foreign files are never touched");
    drop(paused_part);

    // The journal on disk matches the published history.
    let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
    assert_eq!(disk.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["completed", "interrupted", paused.as_str()]);
    assert_eq!(disk.iter().map(|job| job.status.as_str()).collect::<Vec<_>>(), ["completed", "interrupted", "paused"]);

    // Clearing nothing leaves an unlocked part alone.
    let untouched = owned_part(&store, 5, 6, &["completed"]);
    let empty = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
    assert_eq!((empty.tasks, empty.bytes), (0, 0));
    assert!(untouched.file(store.root(), "part").is_file());
}

#[test]
fn clear_keeps_an_interrupted_tasks_verified_part_for_retry() {
    let journal = Journal::new(serde_json::json!([
        retry_row("failed", "install", "1.20.1", "failed", payload("install")),
        retry_row("interrupted", "install", "1.20.1", "interrupted", payload("install")),
    ]));
    let control = journal.load();
    let store = PartStore::new(journal.0.join("parts"));
    let interrupted = owned_part(&store, 11, 32, &["interrupted"]);
    let failed = owned_part(&store, 12, 16, &["failed"]);

    let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
    assert_eq!((result.tasks, result.bytes), (1, 16));
    assert_eq!(job(&control, "interrupted").status, "interrupted");
    assert!(gone(&store, &failed), "the failed task's part is freed");
    let reopened = store.open(&interrupted, 32).unwrap().expect("the interrupted part is still free");
    assert_eq!(reopened.done(), 32, "retry resumes the verified bytes");
}

#[test]
fn clear_frees_parts_when_no_kept_task_can_resume_them() {
    // An interrupted row whose retry already completed, and one with no
    // runner, can never resume: they must not keep anything.
    let mut retry_done = row("retry-done", "install", "1.20.1", "completed");
    retry_done["retriedFrom"] = serde_json::json!("retried");
    let journal = Journal::new(serde_json::json!([
        row("completed", "install", "1.20.1", "completed"),
        row("retried", "install", "1.20.1", "interrupted"),
        retry_done,
        row("backup", "world-backup", "Survival", "interrupted"),
        row("failed-1", "install", "1.20.1", "failed"),
        row("cancelled-1", "loader", "1.20.1", "cancelled"),
    ]));
    let control = journal.load();
    assert!(!job(&control, "retried").retryable && !job(&control, "backup").retryable);
    let store = PartStore::new(journal.0.join("parts"));
    let failed = owned_part(&store, 21, 24, &["failed-1"]);
    let cancelled = owned_part(&store, 22, 16, &["cancelled-1"]);
    let retried = owned_part(&store, 24, 10, &["retried", "retry-done"]);
    let unrecorded = kept_part(&store, 25, 6);
    let held = {
        let key = PartKey::new(Algo::Sha1, &format!("{:040x}", 23), 12).unwrap();
        let mut part = store.open(&key, 12).unwrap().unwrap();
        part.append(&[0x5a; 12]).unwrap();
        (key, part)
    };

    let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
    assert_eq!(result.tasks, 2);
    assert_eq!(result.bytes, 56, "only removed, unlocked part files are counted");
    assert_eq!(
        control.list().iter().map(|job| job.id.as_str()).collect::<Vec<_>>(),
        ["completed", "retried", "retry-done", "backup"]
    );
    for key in [&failed, &cancelled, &retried, &unrecorded] {
        assert!(gone(&store, key));
    }
    let (held_key, held_part) = held;
    assert!(held_key.file(store.root(), "part").is_file(), "a lock still protects its part");
    assert_eq!(held_part.done(), 12);
}

#[test]
fn clear_keeps_parts_recorded_by_the_attempt_a_paused_retry_came_from() {
    // Interrupted "first" was retried as "second", which paused before it
    // reached the second file: that file's part names only "first".
    let mut second = row("second", "install", "1.20.1", "paused");
    second["retriedFrom"] = serde_json::json!("first");
    let journal = Journal::new(serde_json::json!([
        row("first", "install", "1.20.1", "interrupted"),
        second,
        row("failed-1", "install", "1.20.1", "failed"),
    ]));
    let control = journal.load();
    let store = PartStore::new(journal.0.join("parts"));
    let earlier = owned_part(&store, 31, 9, &["first"]);
    let failed = owned_part(&store, 32, 7, &["failed-1"]);

    let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
    assert_eq!(result.tasks, 1);
    assert!(!gone(&store, &earlier), "the paused retry still resumes its earlier attempt's part");
    assert!(gone(&store, &failed));
}

#[test]
fn retry_ancestors_stop_at_a_cycle() {
    let mut a = row("a", "install", "1.20.1", "interrupted");
    a["retriedFrom"] = serde_json::json!("b");
    let mut b = row("b", "install", "1.20.1", "interrupted");
    b["retriedFrom"] = serde_json::json!("a");
    let journal = Journal::new(serde_json::json!([a, b]));
    let control = journal.load();
    let jobs = control.list();
    assert_eq!(super::retry_ancestors("a", &jobs), vec!["b".to_owned()]);
}

#[test]
fn clear_keeps_a_paused_tasks_parts_even_without_their_lock() {
    let journal = Journal::new(serde_json::json!([row("failed-1", "install", "1.20.1", "failed")]));
    let control = journal.load();
    let paused = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
    control.set_paused(&paused, true);
    let store = PartStore::new(journal.0.join("parts"));
    let paused_owned = owned_part(&store, 31, 20, &[paused.as_str()]);
    let unrecorded = kept_part(&store, 32, 8);
    let failed = owned_part(&store, 33, 12, &["failed-1"]);

    let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
    assert_eq!((result.tasks, result.bytes), (1, 12));
    assert!(gone(&store, &failed));
    assert!(paused_owned.file(store.root(), "part").is_file(), "the paused task resumes this part");
    assert!(unrecorded.file(store.root(), "part").is_file(), "a part without a record may be the paused task's");
    control.finish(&paused, Some(CANCELLED));
}

#[test]
fn aurora_checks_never_displace_download_history() {
    let rows: Vec<_> = (0..200).map(|i| row(&format!("aurora-{i}"), "install", "1.21", "failed")).collect();
    let journal = Journal::new(serde_json::json!(rows));
    let control = journal.load();
    for error in [None, Some("Aurora"), Some(CANCELLED)] {
        let id = control.begin("resource-check", "Aurora", "Aurora").unwrap();
        assert_eq!(control.list().len(), 201);
        if error == Some(CANCELLED) { control.cancel(&id); }
        control.finish(&id, error);
        assert_eq!(control.list().len(), 200);
        assert!(control.list().iter().all(|job| job.kind == "install"));
    }
    let queued = control.enqueue("resource-check", "Aurora", "Aurora").unwrap();
    control.cancel(&queued);
    assert!(control.list().iter().all(|job| job.kind == "install"));
}

#[test]
fn aurora_removes_old_and_interrupted_checks_on_load() {
    let journal = Journal::new(serde_json::json!([
        row("a", "resource-check", "Aurora", "failed"),
        row("b", "resource-check", "Aurora", "completed"),
        row("c", "resource-check", "Aurora", "running"),
        row("d", "install", "Aurora", "failed"),
    ]));
    assert_eq!(journal.load().list().len(), 1);
}

#[test]
fn a_retry_keeps_earlier_owners_when_history_reaches_its_limit() {
    let mut parent = retry_row("b", "install", "1.20.1", "cancelled", payload("install"));
    parent["retriedFrom"] = serde_json::json!("a");
    let mut rows = vec![parent];
    rows.extend((1..200).map(|i| row(&format!("failed-{i}"), "install", "1.20.1", "failed")));
    let journal = Journal::new(serde_json::json!(rows));
    let control = journal.load();
    let store = PartStore::new(journal.0.join("parts"));
    let first = owned_part(&store, 53, 9, &["a"]);
    control.queue_retry("b").unwrap();
    drop(control);
    let control = journal.load();
    assert_eq!(control.clear_unfinished(std::slice::from_ref(&store)).unwrap().tasks, 199);
    assert!(!gone(&store, &first));
}

#[test]
fn aurora_clear_keeps_the_part_of_every_attempt_an_interrupted_retry_came_from() {
    for (status, removed) in [("failed", 2), ("interrupted", 2)] {
        check_retry_parts_after_clear(status, removed);
    }
}

fn check_retry_parts_after_clear(first_status: &str, removed: usize) {
    // "a" stopped after writing bytes; its retry "b" was cancelled before
    // it opened the part; b's retry "c" was interrupted by a shutdown.
    let mut b = retry_row("b", "install", "1.20.1", "cancelled", payload("install"));
    b["retriedFrom"] = serde_json::json!("a");
    let mut c = retry_row("c", "install", "1.20.1", "interrupted", payload("install"));
    c["retriedFrom"] = serde_json::json!("b");
    let journal = Journal::new(serde_json::json!([retry_row("a", "install", "1.20.1", first_status, payload("install")), b, c]));
    let control = journal.load();
    let store = PartStore::new(journal.0.join("parts"));
    let first = owned_part(&store, 51, 9, &["a"]);
    assert_eq!(control.clear_history(std::slice::from_ref(&store), true).unwrap().tasks, removed);
    assert!(!gone(&store, &first), "c resumes the part a wrote");

    // After a restart a later clear still keeps it: c carries what it inherited.
    let path = journal.0.join("download-jobs.json");
    let mut rows: Vec<serde_json::Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    rows.push(row("failed-later", "install", "1.20.1", "failed"));
    fs::write(&path, serde_json::to_vec(&rows).unwrap()).unwrap();
    let control = journal.load();
    let later = owned_part(&store, 52, 7, &["failed-later"]);
    assert_eq!(control.clear_unfinished(std::slice::from_ref(&store)).unwrap().tasks, 1);
    assert!(gone(&store, &later));
    assert!(!gone(&store, &first), "c still resumes the part a wrote");
}

#[test]
fn a_history_clear_that_cannot_be_saved_changes_nothing() {
    let journal = Journal::new(serde_json::json!([
        row("failed-1", "install", "1.20.1", "failed"),
        row("completed", "install", "1.20.1", "completed"),
    ]));
    let control = journal.load();
    let store = PartStore::new(journal.0.join("parts"));
    let failed = owned_part(&store, 41, 24, &["failed-1"]);
    let published = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = published.clone();
    control.set_emitter(move |_| {
        seen.fetch_add(1, Ordering::SeqCst);
    });
    // A folder where the journal is written: saving it fails.
    let path = journal.0.join("download-jobs.json");
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();

    assert!(control.clear_unfinished(std::slice::from_ref(&store)).is_err());
    assert!(control.clear_history(std::slice::from_ref(&store), true).is_err());
    assert!(control.clear_all_history(std::slice::from_ref(&store)).is_err());
    let listed = control.list();
    assert_eq!(listed.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["failed-1", "completed"], "the history is unchanged");
    assert_eq!(published.load(Ordering::SeqCst), 0, "no snapshot without the rows removed");
    assert!(!gone(&store, &failed), "the parts stay with the rows that kept them");

    // Once the journal can be saved again, the same clear goes through.
    fs::remove_dir(&path).unwrap();
    assert_eq!(control.clear_unfinished(std::slice::from_ref(&store)).unwrap().tasks, 1);
    assert!(gone(&store, &failed));
    assert_eq!(journal.load().list().iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["completed"]);
}

#[test]
fn the_running_task_is_the_owner_its_transfers_record() {
    let control = DownloadControl::default();
    assert_eq!(control.connections().owner(), None);
    let queued = control.enqueue("install", "1.20.1", "Minecraft 1.20.1").unwrap();
    assert_eq!(control.connections().owner(), None, "a queued task transfers nothing yet");
    assert!(control.activate(&queued));
    assert_eq!(control.connections().owner().as_deref(), Some(queued.as_str()));
    control.finish(&queued, None);
    assert_eq!(control.connections().owner(), None);
    let begun = control.begin("install", "1.20.1", "Minecraft 1.20.1").unwrap();
    assert_eq!(control.connections().owner().as_deref(), Some(begun.as_str()));
    control.set_paused(&begun, true);
    assert_eq!(control.connections().owner().as_deref(), Some(begun.as_str()), "a paused task still owns its parts");
    control.finish(&begun, Some(CANCELLED));
    assert_eq!(control.connections().owner(), None);
}

#[test]
fn clear_refuses_while_a_download_is_running_or_queued() {
    let journal = Journal::new(serde_json::Value::Null);
    let control = journal.load();
    let running = control.begin("install", "1.20.1", "Minecraft 1.20.1").unwrap();
    assert_eq!(code(control.clear_unfinished(&[]).unwrap_err()), "download.busy");
    assert_eq!(control.list().len(), 1, "the refused clear changes nothing");
    control.finish(&running, None);
    let queued = control.enqueue("install", "1.20.1", "Minecraft 1.20.1").unwrap();
    assert_eq!(code(control.clear_unfinished(&[]).unwrap_err()), "download.busy");
    assert_eq!(control.list().len(), 2);
    control.cancel(&queued);
}

#[test]
fn u0256_a_retry_hands_each_payload_value_to_the_parameter_of_its_name() {
    fn list(source: &str, opening: &str) -> Vec<String> {
        let (_, rest) = source.split_once(opening).unwrap();
        let (items, _) = rest.split_once(')').unwrap();
        items.split(',').map(|item| item.split(':').next().unwrap().trim().to_owned()).filter(|item| !item.is_empty()).collect()
    }
    let downloads = include_str!("../download_commands.rs");
    let (_, spawn) = downloads.split_once("fn spawn_retry(").unwrap();
    let (spawn, _) = spawn.split_once("\n}").unwrap();
    for (call, source, signature) in [
        ("crate::loaders::run_queued_loader(", include_str!("../loaders.rs"), "pub(crate) async fn run_queued_loader("),
        ("crate::modpacks::run_queued_modpack(", include_str!("../modpacks.rs"), "pub(crate) async fn run_queued_modpack("),
        ("crate::modpacks::run_queued_curseforge_modpack(", include_str!("../modpacks.rs"), "pub(crate) async fn run_queued_curseforge_modpack("),
    ] {
        let (arguments, parameters) = (list(spawn, call), list(source, signature));
        assert_eq!(arguments[..3], ["app", "state", "id"], "{call}");
        assert_eq!(parameters[..3], ["app", "state", "task"], "{signature}");
        assert_eq!(arguments[3..], parameters[3..], "{call}");
    }
}

#[test]
fn u0256_a_replaced_payload_is_saved_at_once() {
    let journal = Journal::new(serde_json::Value::Null);
    let control = journal.load();
    let create = ResourceRequest {
        source: ResourceSource::Modrinth,
        project_id: "fixture-project".into(),
        resource_type: "mod".into(),
        target: ResourceTarget::Create {
            game_version: "1.21.1".into(), loader: "fabric".into(), loader_version: None,
            name: "Fixture".into(), file_id: None, resource_version_id: Some("newer".into()),
        },
    };
    let task = control.reserve_resource(create.clone()).unwrap();
    let existing = ResourceRequest {
        target: ResourceTarget::Existing {
            version_id: "fabric-test".into(), instance_id: Some("instance".into()), file_id: None, resource_version_id: Some("newer".into()),
        },
        ..create
    };
    control.bind_resource_destination(&task, "Aurora".into(), Some(existing.clone())).unwrap();
    // Read back as a restarted launcher would, while the task is still live.
    let reloaded = journal.load();
    let row = job(&reloaded, &task);
    assert_eq!(row.status, "interrupted");
    assert_eq!(row.retry_request(), Some(RetryRequest::Resource { request: existing }));
    assert!(row.retryable);
    control.cancel(&task);
}

#[test]
fn c12_a_curseforge_modpack_retry_round_trips_and_is_offered() {
    let journal = Journal::new(serde_json::Value::Null);
    let control = journal.load();
    let request = RetryRequest::CurseforgeModpack {
        project_id: "90210".into(),
        file_id: 42,
        name: Some("Pack".into()),
        include_optional: true,
    };
    let task = control
        .begin_recorded("modpack", "90210", "安装 CurseForge 整合包", Some("Pack"), request.clone())
        .unwrap();
    control.finish(&task, Some("synthetic failure"));
    let row = job(&control, &task);
    assert_eq!(row.retry_request(), Some(request.clone()));
    assert!(row.retryable);
    assert_eq!(retry_job(&request), ("modpack", "90210".into(), "安装 CurseForge 整合包".into(), Some("Pack".into())));
    let (_, planned) = control.queue_retry(&task).unwrap();
    assert_eq!(planned, request);
}

#[test]
fn u0256_payloads_hold_only_ids_and_names() {
    let requests = [
        RetryRequest::Install { version_id: "1.20.1".into() },
        RetryRequest::Loader { loader: "forge".into(), game_version: "1.20.1".into(), loader_version: "47.2.0".into() },
        RetryRequest::ModrinthModpack { project_id: "1KVo5zza".into(), modpack_version_id: "abc".into(), name: Some("Pack".into()), include_optional: true },
        RetryRequest::CurseforgeModpack { project_id: "90210".into(), file_id: 42, name: Some("Pack".into()), include_optional: true },
    ];
    for request in requests {
        let stored = request.stored().to_string();
        for forbidden in ["http", "\\\\", ":/", "key", "token", "password", "path"] {
            assert!(!stored.to_ascii_lowercase().contains(forbidden), "{stored}");
        }
        let round: RetryEnvelope = serde_json::from_str(&stored).unwrap();
        assert_eq!(round.request, request);
    }
}

#[test]
fn connections_limit_two_lets_a_third_wait_for_a_permit() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let connections = Connections::new(2);
        let first = connections.acquire().await;
        let second = connections.acquire().await;
        assert_eq!((connections.limit(), connections.in_use()), (2, 2));
        let third = connections.acquire();
        tokio::pin!(third);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut third).await.is_err(),
            "a third transfer must wait at the limit"
        );
        drop(first);
        let third = tokio::time::timeout(Duration::from_secs(1), &mut third)
            .await
            .expect("dropping a permit must let the waiter in");
        assert_eq!(connections.in_use(), 2);
        drop(third);
        drop(second);
        assert_eq!(connections.in_use(), 0);
    });
}

#[test]
fn spare_connections_yield_to_a_waiting_transfer() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let connections = Connections::new(1);
        let held = connections.acquire().await;
        assert!(connections.try_acquire_spare().is_none(), "none at the limit");
        let mut waiting = Box::pin(connections.acquire());
        assert!(
            waiting.as_mut().now_or_never().is_none(),
            "the acquire registers as waiting"
        );
        // The limit now has room, but the waiting transfer must go first.
        connections.set_limit(2);
        assert!(
            connections.try_acquire_spare().is_none(),
            "a waiting transfer goes first even below the limit"
        );
        drop(waiting);
        assert!(
            connections.try_acquire_spare().is_some(),
            "below the limit a spare is free"
        );
        assert_eq!(connections.in_use(), 1);
        drop(held);
        assert_eq!(connections.in_use(), 0);
    });
}

#[test]
fn lowering_the_limit_waits_until_use_drops_below_it() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let connections = Connections::new(3);
        let first = connections.acquire().await;
        let second = connections.acquire().await;
        let third = connections.acquire().await;
        connections.set_limit(1);
        assert_eq!((connections.limit(), connections.in_use()), (1, 3));
        let next = connections.acquire();
        tokio::pin!(next);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut next).await.is_err(),
            "three permits in use are above the lowered limit"
        );
        drop(first);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut next).await.is_err(),
            "two permits still fill the lowered limit"
        );
        drop(second);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut next).await.is_err(),
            "the last permit still fills the lowered limit"
        );
        drop(third);
        let next = tokio::time::timeout(Duration::from_secs(1), &mut next)
            .await
            .expect("in use below the lowered limit lets the waiter in");
        assert_eq!(connections.in_use(), 1);
        drop(next);
    });
}

#[test]
fn cancelling_a_wait_removes_it_from_the_waiting_count() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let connections = Connections::new(1);
        let held = connections.acquire().await;
        let mut cancelled = Box::pin(connections.acquire());
        assert!(cancelled.as_mut().now_or_never().is_none());
        connections.set_limit(2);
        assert!(
            connections.try_acquire_spare().is_none(),
            "the wait still reserves its turn"
        );
        drop(cancelled);
        assert!(
            connections.try_acquire_spare().is_some(),
            "a cancelled wait no longer blocks a spare"
        );
        drop(held);
        assert_eq!(connections.in_use(), 0);
    });
}

#[test]
fn peak_tracks_the_high_water_mark_and_limits_are_clamped() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let connections = Connections::new(0);
        assert_eq!(connections.limit(), 1, "a limit of zero clamps to one");
        connections.set_limit(99);
        assert_eq!(connections.limit(), 16, "a limit above sixteen clamps to sixteen");
        connections.set_limit(0);
        assert_eq!(connections.limit(), 1);
        connections.set_limit(16);
        connections.reset_peak();
        assert_eq!(connections.peak(), 0);

        let mut permits = Vec::new();
        for _ in 0..3 {
            permits.push(connections.acquire().await);
        }
        assert_eq!(connections.peak(), 3);
        drop(permits.pop());
        permits.push(connections.acquire().await);
        assert_eq!(connections.peak(), 3, "the peak stays the high-water mark");
        assert_eq!(connections.in_use(), 3);
        drop(permits);
        assert_eq!(connections.in_use(), 0);
    });
}

#[test]
fn connection_futures_and_permits_are_send() {
    fn assert_send<T: Send>(value: T) -> T {
        value
    }
    let connections = Connections::new(1);
    let _future = assert_send(connections.acquire());
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let permit = assert_send(connections.acquire().await);
        drop(permit);
    });
}

#[test]
fn connection_waits_are_cancelled_with_the_active_task() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = DownloadControl::default();
        assert_eq!(control.connections().limit(), 8, "the default concurrency");
        control.set_concurrency(1);
        let task = control.begin("install", "fixture", "Fixture").unwrap();
        let held = control.connections().acquire().await;
        let waiting = control.connection();
        tokio::pin!(waiting);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), &mut waiting).await.is_err(),
            "the connection waits while its only slot is held"
        );
        control.cancel(&task);
        match waiting.await {
            Err(error) => assert_eq!(error, CANCELLED),
            Ok(_) => panic!("a cancelled task must not get a connection"),
        }
        assert_eq!(control.connections().in_use(), 1);
        drop(held);
        assert_eq!(control.connections().in_use(), 0);
        control.finish(&task, Some(CANCELLED));
        assert_eq!(control.list()[0].status, "cancelled");
    });
}

#[test]
fn a_connection_freed_during_a_pause_waits_for_the_resume() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let control = DownloadControl::default();
        control.set_concurrency(1);
        let task = control.begin("install", "fixture", "Fixture").unwrap();
        let held = control.connections().acquire().await;
        let waiting = control.connection();
        tokio::pin!(waiting);
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut waiting).await.is_err());
        control.set_paused(&task, true);
        drop(held);
        assert!(
            tokio::time::timeout(Duration::from_millis(150), &mut waiting).await.is_err(),
            "a paused task sends nothing, even with a connection"
        );
        control.set_paused(&task, false);
        let permit = tokio::time::timeout(Duration::from_secs(1), &mut waiting)
            .await
            .expect("the resume lets it go on")
            .unwrap();
        drop(permit);
        control.finish(&task, None);
    });
}

#[test]
fn aurora_download_commands_leave_journal_waits_to_blocking_workers() {
    let source = crate::storage::executable_source(include_str!("../download_commands.rs"));
    for command in ["list_download_tasks", "set_download_paused", "cancel_download_task"] {
        let (_, rest) = source.split_once(&format!("pub async fn {command}(")).expect(command);
        let (body, _) = rest.split_once("\n}").unwrap();
        assert!(body.contains("spawn_blocking"), "{command}");
    }
}

#[test]
fn aurora_nested_installs_cannot_finish_loader_or_pack_progress() {
    for kind in ["loader", "modpack", "modpack-update", "launcher-import"] {
        let control = DownloadControl::default();
        let task = control.begin(kind, "Aurora", "Aurora").unwrap();
        let event = control.record_progress(ProgressEvent {
            task_id: String::new(), operation: String::new(), version_id: "1.21.1".into(),
            stage: "complete".into(), completed: 1, total: 1,
            bytes_completed: 1, bytes_total: 1, message: "Aurora".into(),
        });
        assert!(event.is_none(), "{kind}");
        assert_ne!(job(&control, &task).stage, "complete");
        control.finish(&task, None);
        assert_eq!(job(&control, &task).stage, "complete");
    }
}

#[test]
fn aurora_history_clears_unsupported_interruptions_but_keeps_resumable_tasks() {
    let journal = Journal::new(serde_json::json!([
        row("java", "java", "Aurora", "running"),
        row("local", "modpack", "Aurora", "paused"),
        row("install", "install", "1.21.1", "queued"),
    ]));
    let control = journal.load();
    assert_ne!(job(&control, "java").message, job(&control, "install").message);
    assert_eq!(job(&control, "local").interruption_action, Some(InterruptionAction::Restart));
    assert!(job(&control, "install").interruption_action.is_none());
    assert_eq!(control.clear_history(&[], true).unwrap().tasks, 2);
    assert!(job(&control, "install").retryable);
}

#[test]
fn aurora_expired_launch_cannot_be_claimed() {
    let control = DownloadControl::default();
    let id = control.reserve_launch("Aurora", None).unwrap();
    control.scheduler.lock().unwrap().live.get_mut(&id).unwrap().claim_deadline = Some(Instant::now());
    assert_eq!(control.claim_launch(&id, "Aurora", None).unwrap_err(), CANCELLED);
    assert!(control.is_idle());
}

#[test]
fn aurora_expiration_keeps_claimed_launches_and_unrelated_tasks() {
    let control = DownloadControl::default();
    let abandoned = control.reserve_launch("Aurora", None).unwrap();
    let claimed = control.reserve_launch("Aurora2", None).unwrap();
    control.claim_launch(&claimed, "Aurora2", None).unwrap();
    let other = control.enqueue("install", "1.21", "Aurora").unwrap();
    control.expire_unclaimed_reservations(Instant::now() + Duration::from_secs(180));
    assert_eq!(job(&control, &abandoned).status, "cancelled");
    assert_eq!(job(&control, &claimed).status, "queued");
    assert_eq!(job(&control, &other).status, "queued");
    control.cancel(&claimed);
    control.cancel(&other);
    assert!(control.is_idle());
}

fn discover_state(journal: &Journal) -> LauncherState {
    let game = journal.0.join("game");
    fs::create_dir(&game).unwrap();
    let mut data = crate::models::Persisted::default();
    data.config.game_directory = game.to_string_lossy().into_owned();
    data.config.game_folders.clear();
    let mut state = LauncherState::test_fixture(journal.0.clone(), data, crate::storage::test_client());
    state.control = journal.load();
    state.control.set_retry_folder(&game.to_string_lossy());
    state
}

fn discover_request(instance: &str) -> ResourceRequest {
    ResourceRequest {
        source: ResourceSource::Modrinth,
        project_id: "AANobbMI".into(),
        resource_type: "mod".into(),
        target: ResourceTarget::Existing {
            version_id: "1.21.1".into(),
            instance_id: Some(instance.into()),
            file_id: None,
            resource_version_id: None,
        },
    }
}

#[test]
fn discover_reservation_timeout_releases_the_update_gate_after_reload() {
    let journal = Journal::new(serde_json::Value::Null);
    let state = discover_state(&journal);
    let control = &state.control;
    let busy = || {
        let activity = crate::updates::activity(&state, &Default::default(), &Default::default()).unwrap();
        crate::updates::install::busy_reason(activity)
    };
    let id = control.reserve_resource(discover_request("Aurora")).unwrap();
    let now = Instant::now();
    control.expire_unclaimed_reservations(now + Duration::from_secs(90));
    assert_eq!(busy(), Some("update.tasksRunning"));
    assert_eq!(job(control, &id).status, "queued");

    control.expire_unclaimed_reservations(now + Duration::from_secs(180));
    assert_eq!(busy(), None, "the abandoned reservation still blocks launcher updates");
    assert_eq!(job(control, &id).status, "cancelled");
    assert_eq!(job(&journal.load(), &id).status, "cancelled");
}

#[test]
fn discover_reservation_timeout_rejects_a_late_claim_before_the_next_sweep() {
    let control = DownloadControl::default();
    let request = discover_request("Aurora");
    let old = control.reserve_resource(request.clone()).unwrap();
    control.scheduler.lock().unwrap().live.get_mut(&old).unwrap().claim_deadline = Some(Instant::now());
    let fresh = control.reserve_resource(request.clone()).unwrap();

    assert_eq!(control.claim_resource(&old, request.clone()).unwrap_err(), CANCELLED);
    assert!(!control.activate(&old));
    assert_eq!(job(&control, &old).status, "cancelled");
    control.claim_resource(&fresh, request).unwrap();
    assert!(control.activate(&fresh));
    control.finish(&fresh, None);
    assert!(control.is_idle());
}

#[test]
fn discover_reservation_timeout_keeps_other_instances_running_and_waiting() {
    tauri::async_runtime::block_on(async {
        let journal = Journal::new(serde_json::Value::Null);
        let state = discover_state(&journal);
        let control = &state.control;
        let guard = state.operation.lock().await;
        let active = control.reserve_resource(discover_request("Active")).unwrap();
        control.claim_resource(&active, discover_request("Active")).unwrap();
        assert!(control.activate(&active));
        let abandoned = control.reserve_resource(discover_request("Gone")).unwrap();
        let waiting = control.reserve_resource(discover_request("Waiting")).unwrap();
        let task = crate::resource_tasks::with_reserved_resource_task(
            &state, &waiting, discover_request("Waiting"), async { Ok(()) },
        );
        tokio::pin!(task);
        assert!(futures_util::poll!(&mut task).is_pending());

        control.expire_unclaimed_reservations(Instant::now() + Duration::from_secs(180));
        assert_eq!(job(control, &abandoned).status, "cancelled");
        assert_eq!(job(control, &active).status, "running");
        assert_eq!(job(control, &waiting).status, "queued");
        control.finish(&active, None);
        assert!(!control.is_idle());
        drop(guard);
        task.await.unwrap();
        assert_eq!(job(control, &waiting).status, "completed");
        assert!(control.is_idle());
    });
}
