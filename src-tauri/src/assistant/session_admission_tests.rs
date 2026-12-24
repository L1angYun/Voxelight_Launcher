use crate::assistant::{
    llm::run_turn_tests::{block_on, fixture},
    session::Signal,
    tools::{self, Admission, PermissionTier, ToolExecError},
};
use serde_json::json;
use std::{sync::Arc, time::Duration};

const ADMITTED: Admission = Admission {
    permission: PermissionTier::FullAccess,
    explicitly_approved: true,
};

#[test]
fn cancelling_lumen_releases_a_waiting_write_without_the_operation_lock() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        ctx.turn = Some(turn.clone());
        let _held = ctx.state.operation.lock().await;
        let args = json!({"instanceId":"inst-1","notes":"after cancellation"});
        let mut write = tools::execute_tool(
            &ctx,
            "update_instance_notes",
            &args,
            PermissionTier::FullAccess,
            true,
        );
        assert!(futures_util::poll!(&mut write).is_pending());
        turn.stop();
        let outcome = tokio::time::timeout(Duration::from_secs(1), write).await;
        assert!(matches!(
            outcome,
            Ok(Err(ToolExecError::PermissionDenied(_)))
        ));
        assert_eq!(
            ctx.state.snapshot().unwrap().instances[0].notes,
            "Initial note"
        );
    });
}

#[test]
fn a_clear_queued_past_the_deadline_leaves_download_history_intact() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
            let control = &ctx.state.control;
            let id = control.enqueue("install", "1.20.1", "Minecraft").unwrap();
            control.finish(&id, Some("failed"));
            let (release, held) = std::sync::mpsc::channel::<()>();
            let blocker = tokio::task::spawn_blocking(move || held.recv_timeout(Duration::from_secs(5)));
            let turn = Arc::new(Signal::default());
            turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
            ctx.turn = Some(turn);
            let args = json!({});
            let mut clear = tools::execute_tool(
                &ctx, "clear_unfinished_downloads", &args, PermissionTier::FullAccess, true,
            );
            assert!(futures_util::poll!(&mut clear).is_pending());
            let result = tokio::time::timeout(Duration::from_secs(1), &mut clear).await;
            release.send(()).unwrap();
            blocker.await.unwrap().unwrap();
            // Drain the queue before checking that a late worker did not clear the row.
            tokio::task::spawn_blocking(|| ()).await.unwrap();
            assert_eq!(control.list().len(), 1, "an expired clear removed history");
            assert!(matches!(result, Ok(Err(ToolExecError::PermissionDenied(ref reason)))
                if reason == crate::assistant::llm::TURN_EXPIRED), "{result:?}");
        });
}

#[test]
fn stopping_mcp_before_clear_admission_preserves_history() {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap()
        .block_on(async {
            let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
            let generation = Arc::new(AtomicU64::new(1));
            ctx.mcp_session = Some(tools::McpSession::new(1, generation.clone(), Arc::new(AtomicBool::new(false))));
            let control = &ctx.state.control;
            let id = control.enqueue("install", "1.20.1", "Minecraft").unwrap();
            control.finish(&id, Some("failed"));
            let (release, held) = std::sync::mpsc::channel::<()>();
            let blocker = tokio::task::spawn_blocking(move || held.recv_timeout(Duration::from_secs(5)));
            let args = json!({});
            let mut clear = tools::execute_tool(
                &ctx, "clear_unfinished_downloads", &args, PermissionTier::FullAccess, true,
            );
            assert!(futures_util::poll!(&mut clear).is_pending());
            generation.fetch_add(1, Ordering::SeqCst);
            release.send(()).unwrap();
            blocker.await.unwrap().unwrap();
            let result = clear.await;
            assert_eq!(control.list().len(), 1, "an obsolete MCP session cleared history");
            assert!(matches!(result, Err(ToolExecError::PermissionDenied(_))), "{result:?}");
        });
}

#[test]
fn a_started_clear_finishes_after_the_turn_deadline() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let control = &ctx.state.control;
        let id = control.enqueue("install", "1.20.1", "Minecraft").unwrap();
        control.finish(&id, Some("failed"));
        control.set_emitter(|_| std::thread::sleep(Duration::from_millis(400)));
        let turn = Arc::new(Signal::default());
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        ctx.turn = Some(turn.clone());
        let result = tools::execute_tool(
            &ctx, "clear_unfinished_downloads", &json!({}), PermissionTier::FullAccess, true,
        ).await.unwrap();
        assert!(turn.expired());
        assert_eq!(result["tasks"], 1);
        assert!(control.list().is_empty());
    });
}

#[test]
fn stopping_a_server_times_out_while_waiting_for_stdin() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        ctx.servers.fixture_alive("fixture");
        let turn = Arc::new(Signal::default());
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        ctx.turn = Some(turn);
        let args = json!({"serverId": "fixture"});
        let stop = tools::execute_tool(&ctx, "stop_managed_server", &args, PermissionTier::FullAccess, true);
        let result = ctx.servers.with_locked_stdin("fixture", tokio::time::timeout(Duration::from_secs(1), stop)).await;
        assert!(matches!(result, Ok(Err(ToolExecError::PermissionDenied(ref reason)))
            if reason == crate::assistant::llm::TURN_EXPIRED), "{result:?}");
    });
}

#[test]
fn a_cancelled_stop_cannot_use_stdin_on_a_late_handoff() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        ctx.servers.fixture_alive("fixture");
        let turn = Arc::new(Signal::default());
        ctx.turn = Some(turn.clone());
        let args = json!({"serverId": "fixture"});
        let mut stop = tools::execute_tool(&ctx, "stop_managed_server", &args, PermissionTier::FullAccess, true);
        ctx.servers.with_locked_stdin("fixture", async {
            assert!(futures_util::poll!(&mut stop).is_pending());
            turn.stop();
        }).await;
        // A closed-console error means the cancelled tool reached the pipe.
        let result = stop.await;
        assert!(matches!(result, Err(ToolExecError::PermissionDenied(_))), "{result:?}");
    });
}

#[test]
fn an_expired_stop_cannot_use_stdin_on_a_late_handoff() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        ctx.servers.fixture_alive("fixture");
        let turn = Arc::new(Signal::default());
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        ctx.turn = Some(turn);
        let args = json!({"serverId": "fixture"});
        let mut stop = tools::execute_tool(&ctx, "stop_managed_server", &args, PermissionTier::FullAccess, true);
        ctx.servers.with_locked_stdin("fixture", async {
            assert!(futures_util::poll!(&mut stop).is_pending());
            tokio::time::sleep(Duration::from_millis(300)).await;
        }).await;
        // The fixture has no pipe. Reaching it would return a closed-console error.
        let result = stop.await;
        assert!(matches!(result, Err(ToolExecError::PermissionDenied(ref reason))
            if reason == crate::assistant::llm::TURN_EXPIRED), "{result:?}");
    });
}

#[test]
fn a_write_still_waiting_for_the_operation_lock_at_the_turn_deadline_never_runs() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        ctx.turn = Some(turn.clone());
        let held = ctx.state.operation.lock().await;
        let args = json!({"instanceId":"inst-1","notes":"after the deadline"});
        let write = tools::execute_tool(
            &ctx,
            "update_instance_notes",
            &args,
            PermissionTier::FullAccess,
            true,
        );
        // The lock is released only after the deadline, as when a paused install resumes.
        let release = async {
            tokio::time::sleep(Duration::from_millis(400)).await;
            drop(held);
        };
        let (outcome, ()) = futures_util::future::join(
            tokio::time::timeout(Duration::from_secs(2), write),
            release,
        )
        .await;
        assert!(
            matches!(outcome, Ok(Err(ToolExecError::PermissionDenied(_)))),
            "{outcome:?}"
        );
        assert_eq!(
            ctx.state.snapshot().unwrap().instances[0].notes,
            "Initial note"
        );
    });
}

#[test]
fn the_turn_deadline_cancels_a_waiting_reservation_but_not_a_started_task() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        ctx.turn = Some(turn.clone());
        let control = &ctx.state.control;
        let held = ctx.state.operation.lock().await;
        let launch = tools::run_queued_write(&ctx, "launch_instance", ADMITTED, async {
            let task = control
                .reserve_launch("1.21.1", Some("inst-1".into()))
                .unwrap();
            control
                .claim_launch(&task, "1.21.1", Some("inst-1"))
                .unwrap();
            control
                .wait_for_turn(&ctx.state.operation, &task)
                .await
                .map(drop)
                .map_err(ToolExecError::Failed)
        });
        // The reservation is still queued at the deadline: it ends at once, unrun.
        let outcome = tokio::time::timeout(Duration::from_secs(1), launch).await;
        assert!(
            matches!(outcome, Ok(Err(ToolExecError::PermissionDenied(_)))),
            "{outcome:?}"
        );
        assert_eq!(control.list()[0].status, "cancelled");
        drop(held);
        assert!(control.is_idle());

        // A task that started before the deadline runs to its end.
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        let result = tools::run_queued_write(&ctx, "launch_instance", ADMITTED, async {
            let task = control
                .reserve_launch("1.21.1", Some("inst-1".into()))
                .unwrap();
            control
                .claim_launch(&task, "1.21.1", Some("inst-1"))
                .unwrap();
            let _held = control
                .wait_for_turn(&ctx.state.operation, &task)
                .await
                .unwrap();
            assert!(control.activate(&task));
            tokio::time::sleep(Duration::from_millis(400)).await;
            control.checkpoint().await.unwrap();
            control.finish(&task, None);
            Ok(1)
        })
        .await;
        assert_eq!(result.unwrap(), 1);
        assert_eq!(control.list().last().unwrap().status, "completed");
    });
}

#[test]
fn an_expired_loader_switch_cannot_publish_a_running_job() {
    block_on(async {
        let (_root, ctx) = fixture("openai", 9, "fullAccess");
        let control = &ctx.state.control;
        let owner = (Arc::new(|| true) as crate::downloads::AdmissionCheck,
            Some(std::time::Instant::now()), Box::new(|_: &crate::downloads::DownloadControl, _: &str| {}) as _);
        let result = crate::downloads::RESERVATION_OWNER.scope(owner, async {
            control.begin_with_display("loader", "1.21.4", "fixture", "loader")
        }).await;
        assert!(control.list().is_empty(), "the expired switch published a job");
        assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
    });
}

#[test]
fn an_expired_server_start_cannot_insert_a_running_task() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        ctx.turn = Some(turn);
        let control = &ctx.state.control;
        let result = tools::run_queued_write(&ctx, "start_managed_server", ADMITTED, async {
            // Configuration and port checks finish after the turn expires.
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _held = ctx.state.operation.try_lock().unwrap();
            control.begin_with_display("server-start", "1.21.4", "fixture", "server")
                .map_err(ToolExecError::Failed)
        }).await;
        assert!(control.is_idle(), "the expired start claimed the active slot");
        assert!(control.list().is_empty(), "the expired start published a job");
        assert!(matches!(result, Err(ToolExecError::PermissionDenied(ref reason))
            if reason == crate::assistant::llm::TURN_EXPIRED), "{result:?}");
    });
}

#[test]
fn a_ready_operation_lock_cannot_admit_an_expired_launch() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        ctx.turn = Some(turn);
        let control = &ctx.state.control;
        let held = ctx.state.operation.lock().await;
        let mut launch = std::pin::pin!(tools::run_queued_write(
            &ctx,
            "launch_instance",
            ADMITTED,
            async {
                let task = control.reserve_launch("1.21.1", Some("inst-1".into())).unwrap();
                control.claim_launch(&task, "1.21.1", Some("inst-1")).unwrap();
                control
                    .run_queued(&ctx.state.operation, &task, || async { Ok(()) })
                    .await
                    .unwrap_or_else(|| Err(crate::downloads::CANCELLED.into()))
                    .map_err(ToolExecError::Failed)
            }
        ));
        assert!(futures_util::poll!(&mut launch).is_pending());
        // The next poll sees both a ready lock and an elapsed timer.
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(held);
        assert!(matches!(launch.await, Err(ToolExecError::PermissionDenied(_))));
        assert_eq!(control.list()[0].status, "cancelled");
        assert!(control.is_idle());
    });
}

#[test]
fn an_approved_retry_retains_its_issuing_turn_deadline() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        ctx.turn = Some(turn.clone());
        let control = &ctx.state.control;
        let failed = control.enqueue("install", "1.20.1", "Minecraft").unwrap();
        control.finish(&failed, Some("failed"));
        let _held = ctx.state.operation.lock().await;
        turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
        let check = tools::queued_admission(&ctx, "retry_failed_downloads", ADMITTED);
        let (mut queued, _) = control.queue_approved_retries(control.failed_retry_snapshot().1, check);
        let (id, _) = queued.pop().unwrap();
        turn.reservations.track(control, &id, turn.deadline());
        // The retry runs separately and a new turn can start while it is queued.
        turn.set_deadline(std::time::Instant::now() + Duration::from_secs(60));
        let run = control.run_queued(&ctx.state.operation, &id, || async { Ok(()) });
        let result = tokio::time::timeout(Duration::from_secs(2), run).await;
        assert!(matches!(result, Ok(None)), "{result:?}");
        assert_eq!(control.list().last().unwrap().status, "cancelled");
        assert!(control.is_idle());
    });
}

#[test]
fn cancelling_an_active_install_after_expiry_preserves_the_download_error() {
    use crate::{downloads::CANCELLED, resource_request::{ResourceRequest, ResourceSource, ResourceTarget}};

    block_on(async {
        for revoke in [false, true] {
            let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
            let turn = Arc::new(Signal::default());
            turn.set_deadline(std::time::Instant::now() + Duration::from_millis(200));
            ctx.turn = Some(turn);
            let control = &ctx.state.control;
            let result = tools::run_queued_write(&ctx, "install_modrinth_resource", ADMITTED, async {
                let request = ResourceRequest {
                    source: ResourceSource::Modrinth,
                    project_id: "AANobbMI".into(),
                    resource_type: "mod".into(),
                    target: ResourceTarget::Existing {
                        version_id: "1.21.1".into(),
                        instance_id: Some("inst-1".into()),
                        file_id: None,
                        resource_version_id: None,
                    },
                };
                let id = control.reserve_resource(request.clone()).unwrap();
                crate::resources::with_reserved_resource_task(&ctx.state, &id, request, async {
                    assert_eq!(control.list()[0].status, "running");
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    if revoke {
                        ctx.state.update(|state| {
                            state.config.assistant_permission = "readOnly".into();
                            Ok(())
                        }).unwrap();
                    }
                    control.cancel(&id);
                    control.checkpoint().await?;
                    Ok(())
                }).await.map_err(|error| ToolExecError::Failed(error.detail.unwrap_or(error.code)))
            }).await;
            assert_eq!(control.list()[0].status, "cancelled");
            assert!(control.is_idle());
            if revoke {
                assert!(matches!(&result, Err(ToolExecError::PermissionDenied(msg))
                    if msg.contains("readOnly")), "{result:?}");
            } else {
                assert!(matches!(&result, Err(ToolExecError::Failed(msg)) if msg == CANCELLED), "{result:?}");
            }
        }
    });
}

#[test]
fn cancelling_lumen_releases_only_its_own_queued_launch() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        ctx.turn = Some(turn.clone());
        let control = &ctx.state.control;
        let _held = ctx.state.operation.lock().await;
        let ui = control
            .reserve_launch("1.21.1", Some("inst-1".into()))
            .unwrap();
        let mut launch = std::pin::pin!(tools::run_queued_write(
            &ctx,
            "launch_instance",
            ADMITTED,
            async {
                let task = control
                    .reserve_launch("1.21.1", Some("inst-1".into()))
                    .unwrap();
                control
                    .claim_launch(&task, "1.21.1", Some("inst-1"))
                    .unwrap();
                control
                    .wait_for_turn(&ctx.state.operation, &task)
                    .await
                    .map(drop)
                    .map_err(ToolExecError::Failed)
            }
        ));
        assert!(futures_util::poll!(&mut launch).is_pending());
        turn.stop();
        let outcome = tokio::time::timeout(Duration::from_secs(1), launch).await;
        assert!(matches!(
            outcome,
            Ok(Err(ToolExecError::PermissionDenied(_)))
        ));
        let jobs = control.list();
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs.iter().find(|j| j.id == ui).unwrap().status, "queued");
        assert_eq!(
            jobs.iter().find(|j| j.id != ui).unwrap().status,
            "cancelled"
        );
    });
}

#[test]
fn lumen_cancellation_interrupts_launch_preparation_and_prevents_spawn() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        ctx.turn = Some(turn.clone());
        let control = &ctx.state.control;
        let mut started = false;
        let result = tools::run_queued_write(&ctx, "launch_instance", ADMITTED, async {
            let task = control
                .reserve_launch("1.21.1", Some("inst-1".into()))
                .unwrap();
            control
                .claim_launch(&task, "1.21.1", Some("inst-1"))
                .unwrap();
            let _held = control
                .wait_for_turn(&ctx.state.operation, &task)
                .await
                .unwrap();
            assert!(control.activate(&task));
            turn.stop();
            let checkpoint = control.checkpoint().await;
            let spawn = control
                .start_game(&task, || {
                    started = true;
                    Ok(())
                })
                .await;
            control.finish(&task, spawn.as_ref().err().map(String::as_str));
            assert!(checkpoint.is_err());
            spawn.map_err(ToolExecError::Failed)
        })
        .await;
        assert!(result.is_err());
        assert!(!started);
        assert!(control.is_idle());
    });
}

#[test]
fn lumen_launch_rechecks_permission_at_process_start() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        ctx.turn = Some(Arc::new(Signal::default()));
        let control = &ctx.state.control;
        let mut started = false;
        let result = tools::run_queued_write(&ctx, "launch_instance", ADMITTED, async {
            let task = control
                .reserve_launch("1.21.1", Some("inst-1".into()))
                .unwrap();
            control
                .claim_launch(&task, "1.21.1", Some("inst-1"))
                .unwrap();
            let _held = control
                .wait_for_turn(&ctx.state.operation, &task)
                .await
                .unwrap();
            assert!(control.activate(&task));
            ctx.state
                .update(|s| {
                    s.config.assistant_permission = "readOnly".into();
                    Ok(())
                })
                .unwrap();
            let spawn = control
                .start_game(&task, || {
                    started = true;
                    Ok(())
                })
                .await;
            control.finish(&task, spawn.as_ref().err().map(String::as_str));
            spawn.map_err(ToolExecError::Failed)
        })
        .await;
        assert!(!started);
        assert!(result.is_err());
    });
}

#[test]
fn cancelled_before_reservation_never_waits_for_an_install() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        ctx.turn = Some(turn.clone());
        let control = &ctx.state.control;
        let _held = ctx.state.operation.lock().await;
        let launch = tools::run_queued_write(&ctx, "launch_instance", ADMITTED, async {
            turn.stop();
            let id = control
                .reserve_launch("1.21.1", Some("inst-1".into()))
                .unwrap();
            control.claim_launch(&id, "1.21.1", Some("inst-1")).unwrap();
            control
                .wait_for_turn(&ctx.state.operation, &id)
                .await
                .map(drop)
                .map_err(ToolExecError::Failed)
        });
        let outcome = tokio::time::timeout(Duration::from_secs(1), launch).await;
        assert!(matches!(
            outcome,
            Ok(Err(ToolExecError::PermissionDenied(_)))
        ));
        assert!(control.is_idle());
    });
}

#[test]
fn cancellation_after_the_game_starts_does_not_stop_it() {
    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let turn = Arc::new(Signal::default());
        ctx.turn = Some(turn.clone());
        let control = &ctx.state.control;
        let result = tools::run_queued_write(&ctx, "launch_instance", ADMITTED, async {
            let id = control
                .reserve_launch("1.21.1", Some("inst-1".into()))
                .unwrap();
            control.claim_launch(&id, "1.21.1", Some("inst-1")).unwrap();
            let _held = control
                .wait_for_turn(&ctx.state.operation, &id)
                .await
                .unwrap();
            assert!(control.activate(&id));
            let started = control.start_game(&id, || Ok(1)).await.unwrap();
            turn.stop();
            control.checkpoint().await.unwrap();
            control.finish(&id, None);
            Ok(started)
        })
        .await;
        assert_eq!(result.unwrap(), 1);
        assert_eq!(control.list()[0].status, "completed");
    });
}

#[test]
fn cancelled_version_scans_keep_their_permits_until_blocking_work_finishes() {
    use super::{Sessions, SLOTS};
    let (_root, ctx) = fixture("openai", 9, "fullAccess");
    let store = Sessions::default();
    let snapshot = crate::assistant::profiles::default_snapshot(&ctx.state).unwrap();
    block_on(async {
        let mut release = Vec::new();
        for _ in 0..SLOTS {
            let id = store.open("main", snapshot.clone()).unwrap();
            let mut ctx = ctx.clone();
            ctx.turn = Some(store.lock()[&id].signal.clone());
            let (begun, started) = std::sync::mpsc::channel();
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let mut scan = Box::pin(tools::run_blocking_scan(&ctx, move || {
                begun.send(()).unwrap();
                let _ = wait.recv_timeout(Duration::from_secs(10));
                true
            }));
            assert!(futures_util::poll!(&mut scan).is_pending());
            started.recv_timeout(Duration::from_secs(3)).unwrap();
            store.cancel("main", &id).unwrap();
            assert!(scan.await.is_err());
            release.push(done);
        }
        assert!(
            store.open("main", snapshot.clone()).is_err(),
            "detached scans released their permits"
        );
        drop(release);
    });
    // Dropping this test runtime joins the scans.
    for _ in 0..SLOTS {
        store.open("main", snapshot.clone()).unwrap();
    }
}
