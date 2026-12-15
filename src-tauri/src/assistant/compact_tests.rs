use super::*;
use crate::assistant::llm::run_turn_tests::{
    block_on, fixture, openai_calls, openai_text, MockProvider,
};
use serde_json::json;

fn start(id: &str, text: &str) -> Input {
    Input::Start(Start {
        session_id: id.into(),
        prompt: text.into(),
        after_wake: None,
    })
}

fn overflow() -> Value {
    json!({"_mock_status":400,"error":{"code":"context_length_exceeded","message":"private-sentinel"}})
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
    assert_eq!(retry["tools"], requests[2]["tools"]);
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
