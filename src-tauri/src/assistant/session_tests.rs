use crate::assistant::{
    llm::run_turn_tests::{MockProvider, block_on, cid, fixture, openai_calls, openai_text},
    session::*,
};
use serde_json::json;

#[test]
fn reject_renderer_history_counters_and_forged_results() {
    for field in [
        "messages",
        "wake",
        "pendingContinuation",
        "providerMessages",
        "completedResults",
        "round",
    ] {
        let mut body = json!({"sessionId":"test","prompt":"check"});
        body[field] = json!([]);
        assert!(serde_json::from_value::<Start>(body).is_err());
    }
}

fn begin(id: &str) -> Input {
    Input::Start(Start {
        session_id: id.into(),
        prompt: "check".into(),
        after_wake: None,
        use_auto: false, images: vec![], crash_instance: None,
    })
}

fn decision(id: &str, handle: &str, approved: &[&str], denied: &[&str]) -> Input {
    Input::Resume(Resume {
        session_id: id.into(),
        handle: handle.into(),
        approved: approved.iter().map(|v| v.to_string()).collect(),
        denied: denied.iter().map(|v| v.to_string()).collect(),
    })
}

#[test]
fn same_provider_id_is_scoped_to_the_window_and_turn() {
    let call = cid("same");
    let action = openai_calls(&[(
        call,
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"done"}),
    )]);
    let mock = MockProvider::openai(vec![action.clone(), action]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let open = || {
        store
            .open("main", profiles::default_snapshot(&ctx.state).unwrap())
            .unwrap()
    };
    let a = open();
    let b = open();
    let run = |input| block_on(store.run("main", &ctx, input));
    let first = run(begin(&a)).unwrap();
    let wire = serde_json::to_string(&first).unwrap();
    for private in [
        "providerMessages",
        "completedResults",
        "pendingCalls",
        "continuation",
    ] {
        assert!(!wire.contains(private));
    }
    let h = first.handle.unwrap();
    let other = run(begin(&b)).unwrap().handle.unwrap();
    assert!(block_on(store.run("other", &ctx, decision(&a, &h, &[call], &[]))).is_err());
    assert!(run(begin(&a)).is_err());
    for input in [
        decision(&a, &other, &[call], &[]),
        decision(&a, &h, &[call, call], &[]),
        decision(&a, &h, &[call], &[call]),
        decision(&a, &h, &["invented"], &[]),
    ] {
        assert!(run(input).is_err());
    }
    assert_eq!(
        run(decision(&b, &other, &[], &[])).unwrap().traces[0].status,
        "denied"
    );
    let answer = run(decision(&a, &h, &[call], &[])).unwrap();
    assert_eq!(answer.turn_id, first.turn_id);
    assert_eq!(answer.traces[0].status, "approved");
    assert!(run(decision(&a, &h, &[call], &[])).is_err());
    assert_eq!(mock.requests().len(), 4);
}

#[test]
fn invalid_arguments_then_provider_failure_retry_only_the_answer() {
    let mock = MockProvider::openai(vec![
        openai_calls(&[("bad", "list_instances", json!({"limit":1}))]),
        json!({"_mock_status":503,"error":{"message":"unavailable"}}),
        openai_text("No list"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let id = store.open("main", profiles::default_snapshot(&ctx.state).unwrap()).unwrap();
    let run = |input| block_on(store.run("main", &ctx, input));
    let first = run(begin(&id)).expect("keep the resolved argument error");
    assert_eq!(first.traces[0].status, "error");
    assert_eq!(first.error.unwrap().code, "assistant.providerError");
    let retry = run(Input::Retry(Retry { session_id: id, handle: first.handle.unwrap() })).unwrap();
    assert!(retry.traces.is_empty());
    assert_eq!(retry.reply, "No list");
    let sent = mock.requests();
    assert!(sent[2].get("tools").is_none());
    assert_eq!(sent[2]["messages"], sent[1]["messages"]);
}

#[test]
fn wake_retries_fresh_after_invalid_arguments_and_a_pre_tool_failure() {
    let mock = MockProvider::openai(vec![
        openai_calls(&[("bad", "list_instances", json!({"limit":1}))]),
        json!({"_mock_status":503,"error":{"message":"unavailable"}}),
        openai_text("diagnosis"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let wake = || {
        let session_id = store.open_with("main", snapshot.clone(), true, false).unwrap();
        let input = Input::Wake(Start {
            session_id,
            prompt: "diagnose".into(),
            after_wake: None,
            use_auto: false, images: vec![], crash_instance: None,
        });
        block_on(store.run("main", &ctx, input))
    };
    let error = wake().err().expect("return a pre-tool error so the dialog can retry the wake");
    assert_eq!(crate::errors::expected(error).code, "assistant.providerError");
    assert_eq!(wake().unwrap().reply, "diagnosis");
    let sent = mock.requests();
    assert_eq!(sent[2]["messages"].as_array().unwrap().len(), 2);
    assert!(!sent[2]["tools"].to_string().contains("update_instance_notes"));
}

#[test]
fn answer_recovery_never_reexecutes_actions_and_a_switch_is_empty() {
    let action = openai_calls(&[(
        "write",
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"once"}),
    )]);
    let mock = MockProvider::openai(vec![action, json!({}), openai_text("written")]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let store = Sessions::default();
    let open = || {
        store
            .open("main", profiles::default_snapshot(&ctx.state).unwrap())
            .unwrap()
    };
    let id = open();
    let run = |input| block_on(store.run("main", &ctx, input));
    let response = run(begin(&id)).unwrap();
    assert_eq!(response.traces.len(), 1);
    let handle = response.handle.unwrap();
    let retry = || {
        Input::Retry(Retry {
            session_id: id.clone(),
            handle: handle.clone(),
        })
    };
    assert!(run(decision(&id, &handle, &[], &[])).is_err());
    assert!(run(retry()).unwrap().traces.is_empty());
    assert!(run(retry()).is_err());
    run(begin(&id)).unwrap();
    store.cancel("main", &id).unwrap();
    assert!(run(begin(&id)).is_err());
    run(begin(&open())).unwrap();
    let requests = mock.requests();
    assert!(requests[2].get("tools").is_none());
    assert_eq!(requests[3]["messages"][4]["content"], "written");
    assert_eq!(requests[4]["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn cleanup_keeps_an_admitted_server_start_until_it_reports_or_is_cancelled() {
    use crate::assistant::tools::{run_queued_write, Admission};

    block_on(async {
        let (_root, mut ctx) = fixture("openai", 9, "fullAccess");
        let store = Sessions::default();
        let id = store.open("main", profiles::default_snapshot(&ctx.state).unwrap()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        let (_permit, _data) = {
            let mut slots = store.lock();
            let slot = slots.get_mut(&id).unwrap();
            slot.signal.set_deadline(deadline);
            ctx.turn = Some(slot.signal.clone());
            slot.expires = deadline;
            (slot.permit.clone(), slot.data.take().unwrap())
        };
        let control = &ctx.state.control;
        let admitted = Admission { permission: PermissionTier::FullAccess, explicitly_approved: true };
        run_queued_write(&ctx, "start_managed_server", admitted, async {
            let job = control.begin_with_display("server-start", "1.21.4", "fixture", "server").unwrap();
            store.expire(deadline);
            assert!(control.checkpoint().await.is_ok(), "cleanup cancelled an admitted start");
            assert!(store.lock().contains_key(&id));
            store.cancel("main", &id).unwrap();
            assert!(control.checkpoint().await.is_err());
            control.finish(&job, Some(crate::downloads::CANCELLED));
            Ok(())
        }).await.unwrap();
    });
}

#[test]
fn profile_change_and_expiry_revoke_pending_work() {
    let mock = MockProvider::openai(vec![openai_calls(&[(
        "a",
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"bad"}),
    )])]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let id = store.open("main", snapshot.clone()).unwrap();
    let handle = block_on(store.run("main", &ctx, begin(&id)))
        .unwrap()
        .handle
        .unwrap();
    let mut config = ctx.state.snapshot().unwrap().config.assistant.unwrap();
    config.profiles[0].revision += 1;
    store.invalidate(Some(&config));
    assert!(block_on(store.run("main", &ctx, decision(&id, &handle, &["a"], &[]))).is_err());
    assert_eq!(
        ctx.state.snapshot().unwrap().instances[0].notes,
        "Initial note"
    );
    let next = store.open("main", snapshot).unwrap();
    store.expire(Instant::now() + IDLE);
    assert!(block_on(store.run("main", &ctx, begin(&next))).is_err());
}

#[test]
fn a_waiting_approval_stays_resumable_after_six_or_twenty_eight_minutes() {
    for minutes in [6, 28] {
        let call = cid("wait-approval");
        let mock = MockProvider::openai(vec![
            openai_calls(&[(
                call,
                "update_instance_notes",
                json!({"instanceId":"inst-1","notes":format!("after {minutes} minutes")}),
            )]),
            openai_text("Updated after waiting."),
        ]);
        let (_root, ctx) = fixture("openai", mock.port, "controlled");
        let store = Sessions::default();
        let start = Instant::now();
        store.set_now(Some(start));
        let id = store
            .open("main", profiles::default_snapshot(&ctx.state).unwrap())
            .unwrap();
        let run = |input| block_on(store.run("main", &ctx, input));
        let paused = run(begin(&id)).unwrap();
        let handle = paused.handle.unwrap();
        store.set_now(Some(start + Duration::from_secs(minutes * 60)));
        let resumed = run(decision(&id, &handle, &[call], &[])).unwrap();
        assert_eq!(resumed.reply, "Updated after waiting.");
        assert_eq!(
            ctx.state.snapshot().unwrap().instances[0].notes,
            format!("after {minutes} minutes")
        );
        assert_eq!(mock.requests().len(), 2);
    }
}

#[test]
fn a_waiting_approval_is_rejected_after_the_limit() {
    let call = cid("wait-limit");
    let mock = MockProvider::openai(vec![
        openai_calls(&[(
            call,
            "update_instance_notes",
            json!({"instanceId":"inst-1","notes":"too late"}),
        )]),
        openai_text("Never reached."),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let start = Instant::now();
    store.set_now(Some(start));
    let id = store
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |input| block_on(store.run("main", &ctx, input));
    let paused = run(begin(&id)).unwrap();
    let handle = paused.handle.unwrap();
    let after = start + WAITING + Duration::from_secs(1);
    {
        let mut slots = store.lock();
        let turn = &mut slots.get_mut(&id).unwrap().data.as_mut().unwrap().0;
        assert_eq!(
            turn.prepare_at(after, decision(&id, &handle, &[call], &[])).unwrap_err(),
            HANDLE
        );
    }
    store.set_now(Some(after));
    assert!(run(decision(&id, &handle, &[call], &[])).is_err());
    assert_eq!(ctx.state.snapshot().unwrap().instances[0].notes, "Initial note");
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn a_waiting_retry_handle_stays_resumable_after_twenty_eight_minutes() {
    let mock = MockProvider::openai(vec![
        openai_calls(&[("bad", "list_instances", json!({"limit":1}))]),
        json!({"_mock_status":503,"error":{"message":"unavailable"}}),
        openai_text("No list"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let start = Instant::now();
    store.set_now(Some(start));
    let id = store
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |input| block_on(store.run("main", &ctx, input));
    let first = run(begin(&id)).unwrap();
    let handle = first.handle.unwrap();
    store.set_now(Some(start + Duration::from_secs(28 * 60)));
    let retry = run(Input::Retry(Retry { session_id: id, handle })).unwrap();
    assert_eq!(retry.reply, "No list");
    assert_eq!(mock.requests().len(), 3);
}

#[test]
fn a_cancelled_request_cannot_publish_a_late_reply_or_write() {
    let (_root, ctx) = fixture("openai", 9, "fullAccess");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let id = store.open("main", snapshot.clone()).unwrap();
    let signal = store.lock()[&id].signal.clone();
    assert!(store.cancel("other", &id).is_err());
    store.cancel("main", &id).unwrap();
    store.cancel("main", &id).unwrap();
    assert!(signal.stopped());
    assert!(block_on(signal.until_cancelled(async { 1 })).is_err());
    let mut ctx = ctx.clone();
    ctx.turn = Some(signal);
    let result = block_on(crate::assistant::tools::execute_tool(
        &ctx,
        "update_instance_notes",
        &json!({"instanceId":"inst-1","notes":"late"}),
        PermissionTier::FullAccess,
        true,
    ));
    assert!(result.is_err());
    assert_eq!(
        ctx.state.snapshot().unwrap().instances[0].notes,
        "Initial note"
    );
    for _ in 0..SLOTS {
        store.open("main", snapshot.clone()).unwrap();
    }
    assert_eq!(store.open("main", snapshot).unwrap_err(), LIMIT);
    store.close_window("main");
    assert!(store.lock().is_empty());
}

#[test]
fn replay_includes_both_tool_steps_and_the_final_answer_after_a_denial() {
    let mut first = openai_calls(&[("read", "list_instances", json!({}))]);
    let mut second = openai_calls(&[(
        "change",
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"no"}),
    )]);
    let mut final_answer = openai_text("not changed");
    for (body, secret) in [
        (&mut first, "private-one"),
        (&mut second, "private-two"),
        (&mut final_answer, "private-three"),
    ] {
        body["choices"][0]["message"]["reasoning_content"] = json!(secret);
        body["choices"][0]["message"]["reasoning"] = json!(secret);
        body["usage"] = json!({"completion_tokens_details":{"reasoning_tokens":12}});
    }
    let expected =
        [&first, &second, &final_answer].map(|body| body["choices"][0]["message"].clone());
    let mock = MockProvider::openai(vec![first, second, final_answer]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let id = store
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |input| block_on(store.run("main", &ctx, input)).unwrap();
    let pause = run(begin(&id));
    assert_eq!(pause.steps.len(), 2);
    let wire = serde_json::to_value(&pause).unwrap();
    assert!(!wire.to_string().contains("private-"));
    let step = wire["steps"][0]["stepId"].as_str().unwrap();
    assert_eq!(wire["steps"][0]["tokens"], 12);
    assert!(store.reasoning("other", &id, step).is_err());
    assert_eq!(
        store.reasoning("main", &id, step).unwrap().as_deref(),
        Some("private-one")
    );
    // The worker takes the conversation while resuming. Previously published
    // steps must remain readable throughout the follow-up.
    let work = store.lock().get_mut(&id).unwrap().data.take();
    assert_eq!(
        store.reasoning("main", &id, step).unwrap().as_deref(),
        Some("private-one")
    );
    store.lock().get_mut(&id).unwrap().data = work;
    let done = run(decision(&id, &pause.handle.unwrap(), &[], &["change"]));
    assert_eq!(done.steps.len(), 1);
    assert!(!serde_json::to_string(&done).unwrap().contains("private-"));
    run(begin(&id));
    let sent = mock.requests();
    assert_eq!(sent.len(), 4);
    assert!(sent[3]["tools"].is_array());
    for (i, message) in expected.iter().enumerate() {
        assert_eq!(sent[3]["messages"][2 + 2 * i], *message);
    }
    assert_eq!(sent[3]["messages"][5]["tool_call_id"], "change");
    assert!(!serde_json::to_string(&ctx.state.snapshot().unwrap())
        .unwrap()
        .contains("private-"));
    store.cancel("main", &id).unwrap();
    assert!(store.reasoning("main", &id, step).is_err());
}

#[test]
fn aurora_diagnosis_offers_only_an_actionable_unambiguous_wake_followup() {
    for (permission, report, confirmed, eligible) in [
        ("fullAccess", "ModResolutionException: Aurora", true, true),
        ("controlled", "UnsupportedClassVersionError", true, true),
        ("readOnly", "ModResolutionException", true, false),
        ("fullAccess", "Failed\n-- System Details --\nOpenGL", true, false),
        ("fullAccess", "ModResolutionException: Aurora", false, false),
    ] {
        let mut answer = openai_text("Aurora");
        if confirmed {
            answer["choices"][0]["finish_reason"] = json!("stop");
        }
        let mock = MockProvider::openai(vec![
            openai_calls(&[(cid("report"), "diagnose_instance", json!({"instanceId":"inst-1"}))]),
            answer,
        ]);
        let (root, ctx) = fixture("openai", mock.port, permission);
        let dir = root.path().join("game/instances/inst-1/crash-reports");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("crash.txt"), report).unwrap();
        let store = Sessions::default();
        let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
        let session_id = store.open_with("main", snapshot, true, false).unwrap();
        let wake = Input::Wake(Start { session_id, prompt: "diagnose".into(), after_wake: None, use_auto: false, images: vec![], crash_instance: None });
        let reply = block_on(store.run("main", &ctx, wake)).unwrap();
        assert!(reply.wake_context_available);
        assert_eq!(reply.reply, "Aurora");
        assert!(reply.error.is_none());
        let serialized = serde_json::to_value(reply).unwrap();
        assert_eq!(serialized.get("repairInstanceId").and_then(Value::as_str), eligible.then_some("inst-1"));
    }
}

#[test]
fn aurora_automatic_crash_check_sees_one_instance_and_eight_read_tools() {
    use crate::assistant::tools::CRASH_SCOPE;
    for (crash, all) in [(Some("inst-1"), false), (None, true), (Some("deleted"), false)] {
        let mock = MockProvider::openai(vec![openai_calls(&[
            (cid("list"), "list_instances", json!({})),
            (cid("own"), "read_instance_log", json!({ "instanceId": "inst-1" })),
            (cid("other"), "read_instance_log", json!({ "instanceId": "inst-2" })),
            (cid("mods"), "list_instance_resources", json!({ "instanceId": "inst-2", "resourceType": "mod" })),
            (cid("accounts"), "list_accounts", json!({})),
        ]), openai_text("Aurora")]);
        let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
        ctx.state.update(|data| {
            data.instances[0].notes = "Aurora private journal".into();
            data.instances[0].name = "Aurora private name".into();
            let mut other = data.instances[0].clone();
            other.id = "inst-2".into();
            data.instances.push(other);
            Ok(())
        }).unwrap();
        let store = Sessions::default();
        let session_id = store.open_with("main", profiles::default_snapshot(&ctx.state).unwrap(), true, false).unwrap();
        let wake = Input::Wake(Start { session_id, prompt: "diagnose".into(), after_wake: None, use_auto: false, images: vec![], crash_instance: crash.map(Into::into) });
        block_on(store.run("main", &ctx, wake)).unwrap();
        let requests = mock.requests();
        let offered = requests[0]["tools"].as_array().unwrap().len();
        let messages = requests[1]["messages"].as_array().unwrap();
        let answers: Vec<&str> = messages[messages.len() - 5..].iter().map(|message| message["content"].as_str().unwrap()).collect();
        let own = crash != Some("deleted");
        assert_eq!((offered == 8, answers[0].contains("inst-1"), answers[0].contains("inst-2")), (!all, own, all), "{crash:?} {offered} {answers:?}");
        assert_eq!(answers[0].contains("Aurora private journal"), all);
        assert_eq!(answers[0].contains("Aurora private name"), all);
        for key in ["totalPlayTimeSeconds", "category", "lastPlayed", "createdAt", "notes"] {
            assert_eq!(answers[0].contains(key), all, "{key}");
        }
        // Naming another instance or a tool that was not offered does not get past the lists.
        assert_eq!(answers[1..].iter().map(|text| text.contains(CRASH_SCOPE) || text.contains("not offered")).collect::<Vec<_>>(), [!own, !all, !all, !all], "{crash:?} {answers:?}");
    }
    assert!(crate::assistant::tools::catalog_for_crash().iter().all(|spec| spec.tier == crate::assistant::tools::ToolTier::ReadOnly));
}

#[test]
fn an_ambiguous_diagnosis_has_no_repair_target() {
    let signal = Signal { diagnoses: Mutex::new(Some(HashMap::new())), ..Signal::default() };
    signal.record_diagnosis("first".into(), true);
    signal.record_diagnosis("second".into(), false);
    assert!(signal.repair_target().is_none());
}

#[test]
fn wake_sessions_are_cancellable_isolated_and_publish_one_read_only_turn() {
    let mut body = openai_text("diagnosis");
    body["choices"][0]["message"]["reasoning"] = json!("detail");
    let mock = MockProvider::openai(vec![body]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let wake = |id: &str| {
        Input::Wake(Start {
            session_id: id.to_owned(),
            prompt: "diagnose".into(),
            after_wake: None,
            use_auto: false, images: vec![], crash_instance: None,
        })
    };
    let run = |input| block_on(store.run("main", &ctx, input));
    let id = store
        .open_with("main", snapshot.clone(), true, false)
        .unwrap();
    store.cancel("main", &id).unwrap();
    assert!(run(wake(&id)).is_err());
    let id = store
        .open_with("main", snapshot.clone(), true, false)
        .unwrap();
    let chat = store.open("main", snapshot).unwrap();
    assert!(run(wake(&chat)).is_err());
    assert!(run(begin(&id)).is_err());
    let response = run(wake(&id)).unwrap();
    let step = serde_json::to_value(response).unwrap()["steps"][0]["stepId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        store.reasoning("main", &id, &step).unwrap().as_deref(),
        Some("detail")
    );
    assert!(run(wake(&id)).is_err());
    assert!(run(begin(&id)).is_err());
    assert_eq!(mock.requests().len(), 1);
    assert!(!mock.requests()[0]["tools"]
        .to_string()
        .contains("update_instance_notes"));
    store.cancel("main", &id).unwrap();
    assert!(store.reasoning("main", &id, &step).is_err());
}

#[test]
fn a_fresh_session_can_use_auto_without_changing_the_saved_setting() {
    let (_root, ctx) = fixture("openai", 9, "fullAccess");
    let store = Sessions::default();
    let mut snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    snapshot.profile.thinking = crate::models::assistant::Effort::High;
    let id = store
        .open_with("main", snapshot.clone(), false, true)
        .unwrap();
    assert_eq!(
        store.lock()[&id]
            .data
            .as_ref()
            .unwrap()
            .0
            .snapshot
            .profile
            .thinking,
        crate::models::assistant::Effort::Auto
    );
    assert_eq!(snapshot.profile.thinking, crate::models::assistant::Effort::High);
}

#[test]
fn an_exchange_without_room_for_results_stops_before_a_write() {
    let action = openai_calls(&[(
        "write",
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"bad"}),
    )]);
    let mock = MockProvider::openai(vec![action, json!({})]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let store = Sessions::default();
    let id = store
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    store
        .lock()
        .get_mut(&id)
        .unwrap()
        .data
        .as_mut()
        .unwrap()
        .0
        .history = (0..118)
        .map(|i| json!({"role":if i%2==0 {"user"} else {"assistant"},"content":"test"}))
        .collect();
    let finish = block_on(store.run("main", &ctx, begin(&id))).unwrap();
    assert!(finish.session_ended && finish.handle.is_none());
    assert_eq!(finish.error.unwrap().code, LIMIT);
    assert!(finish.reply.contains("new conversation"));
    assert_eq!(mock.requests().len(), 1);
    assert_eq!(
        ctx.state.snapshot().unwrap().instances[0].notes,
        "Initial note"
    );
}

#[test]
fn a_cancelled_worker_still_holds_its_permit_until_it_exits() {
    let mock = MockProvider::openai(vec![openai_text("finished")]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let id = store.open("main", snapshot.clone()).unwrap();
    block_on(async {
        let mut running = Box::pin(store.run("main", &ctx, begin(&id)));
        assert!(futures_util::poll!(&mut running).is_pending());
        store.cancel("main", &id).unwrap();
        for _ in 1..SLOTS {
            store.open("main", snapshot.clone()).unwrap();
        }
        assert_eq!(store.open("main", snapshot.clone()).unwrap_err(), LIMIT);
        assert!(running.await.is_err());
        store.open("main", snapshot).unwrap();
    });
}

#[test]
fn aurora_two_followups_leave_room_for_another_diagnosis_and_chat() {
    let mock = MockProvider::openai((0..4).map(|_| openai_text("Aurora")).collect());
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    for _ in 0..2 {
        let wake = store.open_with("main", snapshot.clone(), true, false).unwrap();
        block_on(store.run("main", &ctx, Input::Wake(serde_json::from_value(json!({
            "sessionId":wake,"prompt":"Diagnose Aurora"
        })).unwrap()))).unwrap();
        let id = store.open("main", snapshot.clone()).unwrap();
        block_on(store.run("main", &ctx, Input::Start(serde_json::from_value(json!({
            "sessionId":id,"afterWake":wake,"prompt":"Explain"
        })).unwrap()))).unwrap();
    }
    store.open_with("main", snapshot.clone(), true, false).unwrap();
    store.open("main", snapshot).unwrap();
}

#[test]
fn auto_retry_keeps_the_diagnosis_in_the_destination_session() {
    let mock = MockProvider::openai(vec![openai_text("Missing dependency"), openai_text("Install it")]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let mut snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let wake = store.open_with("main", snapshot.clone(), true, false).unwrap();
    let run = |input| block_on(store.run("main", &ctx, input));
    run(Input::Wake(serde_json::from_value(json!({"sessionId":wake,"prompt":"Diagnose inst-1"})).unwrap())).unwrap();
    // The loopback route accepts Auto only.
    snapshot.profile.thinking = crate::models::assistant::Effort::High;
    let id = store.open("main", snapshot).unwrap();
    let refused = run(Input::Start(serde_json::from_value(json!({
        "sessionId":id,"afterWake":wake,"prompt":"How do I fix that?"
    })).unwrap()));
    assert_eq!(refused.err().as_deref(), Some("assistant.unsupportedEffort"));
    run(Input::Start(serde_json::from_value(json!({
        "sessionId":id,"useAuto":true,"prompt":"How do I fix that?"
    })).unwrap())).unwrap();
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    let quote = requests[1]["messages"][1]["content"].as_str().unwrap();
    assert!(quote.contains("inst-1") && quote.contains("Missing dependency"));
    assert_eq!(requests[1]["messages"][2]["content"], "How do I fix that?");
}

#[test]
fn diagnosis_followup_carries_only_the_plain_prompt_and_final_answer_once() {
    let mut answer = openai_text("First cause. Second cause.");
    answer["choices"][0]["message"]["reasoning"] = json!("private analysis");
    let mock = MockProvider::openai(vec![
        openai_calls(&[("read", "list_instances", json!({}))]),
        answer,
        openai_text("fix"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let wake = store
        .open_with("main", snapshot.clone(), true, false)
        .unwrap();
    let wake_start = serde_json::from_value(json!({"sessionId":wake,"prompt":"Diagnose"})).unwrap();
    let reply = block_on(store.run("main", &ctx, Input::Wake(wake_start))).unwrap();
    assert_eq!(
        serde_json::to_value(reply).unwrap()["wakeContextAvailable"],
        true
    );
    let id = store.open("main", snapshot.clone()).unwrap();
    let follow = |session: &str| {
        Input::Start(
            serde_json::from_value(json!({
                "sessionId":session,"prompt":"Fix the second one","afterWake":wake
            }))
            .unwrap(),
        )
    };
    let foreign = store.open("second", snapshot.clone()).unwrap();
    assert!(block_on(store.run("second", &ctx, follow(&foreign))).is_err());
    store.cancel("second", &foreign).unwrap();
    let mut changed = snapshot.clone();
    changed.profile.revision += 1;
    let stale = store.open("main", changed).unwrap();
    assert!(block_on(store.run("main", &ctx, follow(&stale))).is_err());
    store.cancel("main", &stale).unwrap();
    block_on(store.run("main", &ctx, follow(&id))).unwrap();
    assert!(!store.lock().contains_key(&wake));
    let step = store.lock()[&id].published.iter()
        .find(|record| record.text() == Some("private analysis")).unwrap().step_id().to_owned();
    assert_eq!(store.reasoning("main", &id, &step).unwrap().as_deref(), Some("private analysis"));
    assert!(store.reasoning("second", &id, &step).is_err());
    let requests = mock.requests();
    let messages = requests[2]["messages"].as_array().unwrap();
    // Quote the exchange as data. A synthetic assistant message without
    // its reasoning is invalid on some tool-enabled routes.
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["role"], "user");
    let context = messages[1]["content"]
        .as_str()
        .unwrap()
        .split_once('\n')
        .unwrap()
        .1;
    assert_eq!(
        serde_json::from_str::<Value>(context).unwrap(),
        json!({
            "prompt":"Diagnose", "answer":"First cause. Second cause.",
        })
    );
    assert_eq!(
        messages[2],
        json!({"role":"user","content":"Fix the second one"})
    );
    let second = store.open("main", snapshot).unwrap();
    assert!(block_on(store.run("main", &ctx, follow(&second))).is_err());
}

#[test]
fn a_terminal_limit_after_approval_closes_the_session_but_returns_write_traces() {
    let call = cid("limit");
    let write = openai_calls(&[(
        call,
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"committed"}),
    )]);
    let next = openai_calls(&[("read", "list_instances", json!({}))]);
    let mock = MockProvider::openai(vec![write, next]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let id = store.open("main", snapshot.clone()).unwrap();
    // The write and its result fit, but a subsequent tool round would exceed
    // the session's 120-message cap.
    let earlier = (0..116)
        .map(|i| json!({"role":if i%2==0 {"user"} else {"assistant"},"content":"earlier"}))
        .collect();
    store
        .lock()
        .get_mut(&id)
        .unwrap()
        .data
        .as_mut()
        .unwrap()
        .0
        .history = earlier;
    let run = |input| block_on(store.run("main", &ctx, input));
    let pause = run(begin(&id)).unwrap();
    let approve = || decision(&id, pause.handle.as_deref().unwrap(), &[call], &[]);
    let terminal = run(approve()).unwrap();
    assert_eq!(terminal.error.as_ref().unwrap().code, LIMIT);
    assert_eq!(terminal.traces[0].status, "approved");
    assert_eq!(
        ctx.state.snapshot().unwrap().instances[0].notes,
        "committed"
    );
    assert!(terminal.handle.is_none());
    assert!(matches!(run(begin(&id)), Err(e) if e == INVALID));
    assert!(matches!(run(approve()), Err(e) if e == INVALID));
    assert_eq!(
        serde_json::to_value(terminal).unwrap()["sessionEnded"],
        true
    );
    let fresh = store.open("main", snapshot).unwrap();
    run(begin(&fresh)).unwrap();
    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2]["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn a_visible_truncated_diagnosis_transfers_once_with_a_cutoff_marker() {
    let mut answer = openai_text("First cause. Second");
    answer["choices"][0]["finish_reason"] = json!("length");
    answer["choices"][0]["message"]["reasoning_content"] = json!("private reasoning");
    let mock = MockProvider::openai(vec![answer, openai_text("follow-up")]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let wake = store
        .open_with("main", snapshot.clone(), true, false)
        .unwrap();
    let run = |input| block_on(store.run("main", &ctx, input));
    let reply = run(Input::Wake(Start {
        session_id: wake.clone(),
        prompt: "Diagnose".into(),
        after_wake: None,
        use_auto: false, images: vec![], crash_instance: None,
    }))
    .unwrap();
    assert_eq!(
        reply.error.as_ref().unwrap().code,
        "assistant.replyTruncated"
    );
    assert_eq!(reply.reply, "First cause. Second");
    let follow = || {
        Input::Start(Start {
            session_id: store.open("main", snapshot.clone()).unwrap(),
            prompt: "What was the second cause?".into(),
            after_wake: Some(wake.clone()),
            use_auto: false, images: vec![], crash_instance: None,
        })
    };
    run(follow()).unwrap();
    assert!(run(follow()).is_err());
    assert_eq!(
        serde_json::to_value(reply).unwrap()["wakeContextAvailable"],
        true
    );
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    let messages = requests[1]["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["role"], "user");
    let (_, quote) = messages[1]["content"]
        .as_str()
        .unwrap()
        .split_once('\n')
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(quote).unwrap(),
        json!({
            "prompt": "Diagnose", "answer": "First cause. Second", "truncated": true,
        })
    );
}

#[test]
fn r9_only_a_committed_truncation_keeps_the_session_after_approval() {
    for text in ["", "visible opening"] {
        let args = json!({"instanceId":"inst-1","notes":"saved"});
        let write = openai_calls(&[("w", "update_instance_notes", args.clone())]);
        let mut truncated = openai_text(text);
        truncated["choices"][0]["finish_reason"] = json!("length");
        let mock = MockProvider::openai(vec![openai_text("earlier"), write, truncated]);
        let (_root, ctx) = fixture("openai", mock.port, "controlled");
        let store = Sessions::default();
        let id = store
            .open("main", profiles::default_snapshot(&ctx.state).unwrap())
            .unwrap();
        let run = |input| block_on(store.run("main", &ctx, input));
        run(begin(&id)).unwrap();
        let handle = run(begin(&id)).unwrap().handle.unwrap();
        // Exhaust retry eligibility deterministically via the restored round
        // budget. Deadline expiry reaches the same no-continuation branch.
        {
            let slots = store.lock();
            let (turn, registry) = slots[&id].data.as_ref().unwrap();
            assert!(turn.history.is_empty());
            let mut binding = registry
                .consume("w", "update_instance_notes", &args)
                .unwrap();
            binding.round = 5;
            registry.issue("w", "update_instance_notes", &args, binding);
        }
        let answer = run(decision(&id, &handle, &["w"], &[])).unwrap();
        assert_eq!(
            answer.error.unwrap().code,
            crate::errors::assistant::ASSISTANT_REPLY_TRUNCATED
        );
        assert_eq!(answer.traces[0].status, "approved");
        assert!(answer.handle.is_none());
        assert_eq!(answer.session_ended, text.is_empty());
        if text.is_empty() {
            assert!(matches!(run(begin(&id)), Err(e) if e==INVALID));
            assert_eq!(mock.requests().len(), 3);
        } else {
            assert_eq!(answer.reply, text);
            run(begin(&id)).unwrap();
            let sent = mock.requests();
            let history = sent[3]["messages"].as_array().unwrap();
            assert_eq!(history[2]["content"], "earlier");
            assert_eq!(history[4]["tool_calls"][0]["id"], "w");
            assert_eq!(history[5]["tool_call_id"], "w");
            assert_eq!(history[6]["content"], text);
        }
    }
}
