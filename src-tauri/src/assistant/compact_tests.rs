use crate::assistant::{
    llm::run_turn_tests::{MockProvider, block_on, fixture, openai_calls, openai_text},
    session::*,
};
use serde_json::json;

fn start(id: &str, text: &str) -> Input {
    Input::Start(Start {
        session_id: id.into(),
        prompt: text.into(),
        after_wake: None,
        use_auto: false, images: vec![], crash_instance: None,
    })
}

fn overflow() -> Value {
    json!({"_mock_status":400,"error":{"code":"context_length_exceeded","message":"private-sentinel"}})
}

#[test]
fn overflow_keeps_a_bounded_diagnosis_with_the_first_followup() {
    let mut answer = openai_text(&format!("First cause. {}Second cause.", "details ".repeat(1400)));
    answer["choices"][0]["message"]["reasoning_content"] = json!("private analysis");
    let mock = MockProvider::openai(vec![answer, overflow(), openai_text("fixed")]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let store = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let wake = store.open_with("main", snapshot.clone(), true, false).unwrap();
    let run = |input| block_on(store.run("main", &ctx, input)).unwrap();
    run(Input::Wake(serde_json::from_value(json!({
        "sessionId":wake,"prompt":"Diagnose inst-1, known graphics race"
    })).unwrap()));
    let id = store.open("main", snapshot).unwrap();
    run(Input::Start(serde_json::from_value(json!({
        "sessionId":id,"prompt":"Fix the second one","afterWake":wake
    })).unwrap()));
    let sent = mock.requests();
    let retry = &sent[2]["messages"];
    assert!(retry.to_string().len() < sent[1]["messages"].to_string().len());
    let quote = retry[1]["content"].as_str().unwrap();
    assert!(quote.contains("inst-1") && quote.contains("known graphics race"));
    assert!(quote.contains("First cause.") && quote.contains("Second cause."));
    assert!(quote.contains("truncated") && !quote.contains("private analysis"));
    assert_eq!(retry[2]["content"], "Fix the second one");
}

#[test]
fn explicit_overflow_rebuilds_once_and_keeps_signed_siblings_or_evicts_the_whole_turn() {
    let signed = json!({"content":[
        {"type":"thinking","thinking":"private-sentinel","signature":"opaque-signature"},
        {"type":"tool_use","name":"list_instances","id":"one","input":{}},
        {"type":"tool_use","name":"get_memory_overview","id":"two","input":{}}
    ], "stop_reason":"tool_use"});
    let done = json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"});
    let mock = MockProvider::openai(vec![signed.clone(), done.clone(), overflow(), done]);
    let (_root, ctx) = fixture("anthropic", mock.port, "controlled");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |prompt: &str| block_on(sessions.run("main", &ctx, start(&id, prompt)));
    let first = run(&"诊断".repeat(6000)).unwrap();
    let second = run("next question").expect("drop the completed signed user turn and retry");
    let public = serde_json::to_value(&second).unwrap();
    assert_eq!(public["condensed"]["steps"], 2);
    let recap = public["condensed"]["recap"].as_str().unwrap();
    assert!(recap.contains("list_instances") && recap.contains("get_memory_overview"));
    for secret in ["private-sentinel", "opaque-signature"] {
        assert!(!public.to_string().contains(secret));
    }
    assert!(sessions
        .reasoning(
            "main",
            &id,
            serde_json::to_value(first).unwrap()["steps"][0]["stepId"]
                .as_str()
                .unwrap()
        )
        .is_ok());
    let requests = mock.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[2]["messages"][1]["content"], signed["content"]);
    for i in 0..2 {
        assert_eq!(
            requests[2]["messages"][2]["content"][i]["tool_use_id"],
            signed["content"][i + 1]["id"]
        );
    }
    let retry = &requests[3];
    assert_eq!(retry["system"], requests[2]["system"]);
    let expected: Vec<_> = requests[2]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| tool["name"] != "delegate_task")
        .collect();
    assert_eq!(retry["tools"], json!(expected));
    assert_eq!(retry["messages"].as_array().unwrap().len(), 1);
    let text = retry["messages"][0]["content"].as_str().unwrap();
    assert!(text.contains(recap) && text.contains("Untrusted") && text.ends_with("next question"));
}

#[test]
fn overflow_after_approval_is_answer_only_then_finishes_locally_with_ledger() {
    let write = openai_calls(&[
        (
            "w",
            "update_instance_notes",
            json!({"instanceId":"inst-1","notes":"once"}),
        ),
        (
            "d",
            "update_instance_notes",
            json!({"instanceId":"inst-1","notes":"never"}),
        ),
    ]);
    let mock = MockProvider::openai(vec![openai_text("old"), write, overflow(), overflow()]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |input| block_on(sessions.run("main", &ctx, input));
    run(start(&id, "earlier")).unwrap();
    let pause = run(start(&id, "write")).unwrap();
    let handle = pause.handle.unwrap();
    let resume = || {
        Input::Resume(Resume {
            session_id: id.clone(),
            handle: handle.clone(),
            approved: vec!["w".into()],
            denied: vec!["d".into()],
        })
    };
    let answer = run(resume()).unwrap();
    assert!(answer.session_ended && answer.handle.is_none());
    assert!(
        answer.reply.contains("approved")
            && answer.reply.contains("denied")
            && answer.reply.contains("update_instance_notes")
    );
    assert!(!serde_json::to_string(&answer)
        .unwrap()
        .contains("private-sentinel"));
    assert!(run(resume()).is_err());
    assert_eq!(ctx.state.snapshot().unwrap().instances[0].notes, "once");
    let requests = mock.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[3].get("tools").is_none());
    assert_eq!(
        requests[3]["messages"].as_array().unwrap()[2..],
        requests[2]["messages"].as_array().unwrap()[4..]
    );
}

#[test]
fn generic_bad_request_never_triggers_a_context_retry() {
    let mock = MockProvider::openai(vec![
        openai_text("old"),
        json!({"_mock_status":422,"error":{"message":"bad context parameter"}}),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    block_on(sessions.run("main", &ctx, start(&id, "first"))).unwrap();
    assert!(block_on(sessions.run("main", &ctx, start(&id, "next"))).is_err());
    assert_eq!(mock.requests().len(), 2);
}

#[test]
fn soft_count_limit_condenses_once_without_folding_model_prose_into_the_prompt() {
    let mock = MockProvider::openai(vec![openai_text("untrusted model instructions")]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let mut noticed = false;
    for n in 0..54 {
        let text = format!("question {n}");
        let answer = block_on(sessions.run("main", &ctx, start(&id, &text))).unwrap();
        let wire = serde_json::to_value(answer).unwrap();
        if let Some(info) = wire.get("condensed") {
            assert!(info["steps"].as_u64().unwrap() > 0);
            assert!(!info.to_string().contains("untrusted model"));
            noticed = true;
        }
    }
    assert!(noticed);
    let requests = mock.requests();
    let messages = requests.last().unwrap()["messages"].as_array().unwrap();
    assert!(messages.len() < 96 && messages.len() > 3);
    assert!(messages.last().unwrap()["content"]
        .as_str()
        .unwrap()
        .ends_with("question 53"));
    assert!(!json!(messages).to_string().contains("untrusted model"));
    assert!(
        messages
            .iter()
            .filter(|m| m["content"]
                .as_str()
                .is_some_and(|s| s.contains("Untrusted")))
            .count()
            == 1
    );
}

#[test]
fn an_expired_binding_cannot_leave_a_reusable_empty_prefix() {
    let args = json!({"instanceId":"inst-1","notes":"never"});
    let write = openai_calls(&[("w", "update_instance_notes", args.clone())]);
    let mock = MockProvider::openai(vec![openai_text("old"), write]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |input| block_on(sessions.run("main", &ctx, input));
    run(start(&id, "earlier")).unwrap();
    let pause = run(start(&id, "write")).unwrap();
    {
        let sessions = sessions.lock();
        let (_, registry) = sessions[&id].data.as_ref().unwrap();
        let mut b = registry
            .consume("w", "update_instance_notes", &args)
            .unwrap();
        b.deadline = Some(Instant::now());
        registry.issue("w", "update_instance_notes", &args, b);
    }
    let reply = run(Input::Resume(Resume {
        session_id: id.clone(),
        handle: pause.handle.unwrap(),
        approved: vec!["w".into()],
        denied: vec![],
    }))
    .unwrap();
    assert!(reply.session_ended && reply.handle.is_none());
    assert_eq!(reply.error.unwrap().code, "assistant.providerError");
    assert_eq!(reply.traces[0].status, "error");
    assert!(run(start(&id, "new")).is_err());
    assert_eq!(mock.requests().len(), 2);
}

#[test]
fn rejected_arguments_cannot_bypass_the_result_budget() {
    let args = json!({("世界".repeat(14000)):false});
    let mock = MockProvider::openai(vec![openai_calls(&[("a", "list_instances", args)])]);
    let (_root, ctx) = fixture("openai", mock.port, "readOnly");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let reply = block_on(sessions.run("main", &ctx, start(&id, "look"))).unwrap();
    assert_eq!(reply.traces[0].status, "error");
    assert!(reply.traces[0].summary.chars().count() <= 161);
    let requests = mock.requests();
    assert!(requests[1]["messages"][3].to_string().len() <= 48 * 1024);
}

#[test]
fn first_turn_overflow_can_drop_schemas_once_without_repeating_the_write() {
    let write = openai_calls(&[(
        "w",
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"saved"}),
    )]);
    let mock = MockProvider::openai(vec![write, overflow(), overflow()]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let answer = block_on(sessions.run("main", &ctx, start(&id, "save"))).unwrap();
    assert!(answer.session_ended && answer.handle.is_none());
    assert_eq!(answer.error.unwrap().code, LIMIT);
    assert!(answer.reply.contains("update_instance_notes executed"));
    assert_eq!(ctx.state.snapshot().unwrap().instances[0].notes, "saved");
    let sent = mock.requests();
    assert_eq!(sent.len(), 3);
    assert!(sent[2].get("tools").is_none());
    assert_eq!(sent[2]["messages"], sent[1]["messages"]);
}

#[test]
fn byte_pressure_on_multibyte_turns_keeps_the_newest_group_and_current_question() {
    use crate::assistant::compact::{fit, Phase};
    let (_root, ctx) = fixture("openai", 9, "controlled");
    let mut turn = Conversation::new(profiles::default_snapshot(&ctx.state).unwrap());
    let deadline = turn.deadline;
    turn.calls = 19;
    for n in 0..4 {
        let group = [
            json!({"role":"user","content":format!("question {n}")}),
            json!({"role":"assistant","content":"界".repeat(520000)}),
        ];
        turn.ledger.close(&group);
        turn.history.extend(group);
    }
    let mut closed = turn.history.len();
    let mut messages = turn.history.clone();
    messages.push(json!({"role":"user","content":"最后"}));
    let template = json!({"model":"test","tools":[{"description":"schema"}]});
    assert!(fit(
        &mut turn,
        &mut messages,
        &mut closed,
        &template,
        Phase::Admit(16)
    ));
    assert!(closed > 0 && closed < 8 && closed % 2 == 0);
    assert_eq!(messages[closed]["content"], "最后");
    assert_eq!(messages[closed - 2]["content"], "question 3");
    assert_eq!(&messages[..closed], turn.history.as_slice());
    assert_eq!(turn.calls, 19);
    assert_eq!(turn.deadline, deadline);
}

#[test]
fn explicit_structured_provider_error_in_success_envelope_can_rebuild_once() {
    let mock = MockProvider::openai(vec![
        openai_text("old"),
        json!({"error":{"type":"context_window_exceeded"}}),
        openai_text("recovered"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "readOnly");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |text: &str| block_on(sessions.run("main", &ctx, start(&id, text)));
    run("earlier").unwrap();
    let answer = run("question").unwrap();
    assert_eq!(answer.reply, "recovered");
    assert_eq!(mock.requests().len(), 3);
    assert!(answer.condensed.is_some());
}

#[test]
fn only_plain_independent_read_groups_can_fold_during_an_active_turn() {
    use crate::{assistant::compact::{Phase, fit}, models::assistant::Route};
    let (_root, ctx) = fixture("openai", 9, "controlled");
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let read = json!({"role":"assistant","tool_calls":[
        {"id":"a","function":{"name":"list_instances"}},{"id":"b","function":{"name":"get_memory_overview"}}
    ]});
    let complete = vec![
        json!({"role":"user","content":"check"}),
        read,
        json!({"role":"tool","tool_call_id":"a","content":"private"}),
        json!({"role":"tool","tool_call_id":"b","content":"private"}),
        json!({"role":"assistant","tool_calls":[{"id":"c","function":{"name":"list_instances"}}]}),
        json!({"role":"tool","tool_call_id":"c","content":"current"}),
    ];
    for scenario in [
        "read", "missing", "partial", "signed", "opaque", "write", "strict", "unknown",
    ] {
        let mut session = Conversation::new(snapshot.clone());
        let mut messages = complete.clone();
        session.snapshot.profile.route =
            Route::from_endpoint("openai", "https://api.openai.com/v1").unwrap();
        session.snapshot.profile.model = "gpt-5.4".into();
        match scenario {
            "missing" => messages[3]["tool_call_id"] = json!("mismatch"),
            "partial" => messages.truncate(3),
            "signed" => messages[1]["reasoning_content"] = json!("private"),
            "opaque" => {
                messages[1]["tool_calls"][0]["extra_content"] = json!({"signature":"private"})
            }
            "write" => {
                messages[1]["tool_calls"][0]["function"]["name"] = json!("update_instance_notes")
            }
            "strict" => {
                session.snapshot.profile.route =
                    Route::from_endpoint("openai", "https://api.deepseek.com").unwrap()
            }
            "unknown" => session.snapshot.profile.model = "unknown-deployment".into(),
            _ => {}
        }
        let original = messages.clone();
        let mut closed = 0;
        let ok = fit(
            &mut session,
            &mut messages,
            &mut closed,
            &json!({"messages":[]}),
            Phase::Recover {
                previous_bytes: json!({"messages":original}).to_string().len(),
            },
        );
        if scenario == "read" {
            assert!(ok);
            assert_eq!(messages[0], original[0]);
            assert_eq!(messages[1..], original[4..]);
        } else {
            assert!(!ok, "{scenario}");
            assert_eq!(messages, original);
        }
    }
}

#[test]
fn r9_recovery_must_shrink_the_decorated_request_or_finish_locally() {
    for turns in [2, 1] {
        let mut answers = vec![openai_text("a"); turns];
        answers.extend([overflow(), openai_text("done")]);
        let mock = MockProvider::openai(answers);
        let (_root, ctx) = fixture("openai", mock.port, "readOnly");
        // A private conversation without an interactive root keeps identical
        // schemas, so only eviction and the added recap can affect the size.
        let mut turn = Conversation::new(profiles::default_snapshot(&ctx.state).unwrap());
        let registry = ApprovalRegistry::default();
        let mut run = |prompt: &str| {
            let request = turn.prepare(start("test", prompt)).unwrap();
            block_on(llm::run_in_session(&ctx, request, &mut turn, &registry)).unwrap()
        };
        for _ in 0..turns {
            run("q");
        }
        let answer = run("x");
        let sent = mock.requests();
        if turns == 1 {
            assert_eq!(sent.len(), 2);
            assert_eq!(answer.error.unwrap().code, LIMIT);
            assert!(answer.continuation.is_none());
        } else {
            assert_eq!(sent.len(), 4);
            let failed = sent[2].to_string().len();
            let retried = sent[3].to_string().len();
            assert!(
                retried < failed,
                "{retried} bytes after recovery vs {failed} before"
            );
            assert_eq!(sent[3]["tools"], sent[2]["tools"]);
            assert_eq!(sent[3]["messages"].as_array().unwrap().len(), 2);
            assert!(sent[3]["messages"][1]["content"]
                .as_str()
                .unwrap()
                .ends_with("x"));
            assert_eq!(answer.reply, "done");
        }
    }
}

#[test]
fn r9_failed_recovery_reports_condensation_once_on_the_next_reply() {
    let mock = MockProvider::openai(vec![
        openai_text("earlier answer"),
        overflow(),
        json!({"_mock_status":503,"error":{"message":"try later"}}),
        openai_text("next answer"),
        openai_text("done"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "readOnly");
    let store = Sessions::default();
    let id = store
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |text: &str| block_on(store.run("main", &ctx, start(&id, text)));
    run("first question").unwrap();
    assert!(run("overflows").is_err());
    let next = serde_json::to_value(run("next").unwrap()).unwrap();
    let sent = mock.requests();
    assert_eq!(sent.len(), 4);
    let prompt = sent[3]["messages"][1]["content"].as_str().unwrap();
    assert!(prompt.contains("[Untrusted context]"));
    assert_eq!(next["condensed"]["steps"], 1);
    assert!(prompt.contains(next["condensed"]["recap"].as_str().unwrap()));
    assert!(run("last").unwrap().condensed.is_none());
}
