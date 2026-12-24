use crate::{assistant::replay::*, models::assistant::{Effort, Route}};

fn profile(preset: &str, model: &str) -> ModelProfile {
    ModelProfile {
        id: "p".into(),
        revision: 1,
        name: "Test".into(),
        route: Route::Preset {
            preset_id: preset.into(),
            plan: false,
            style: if preset == "anthropic" {
                "anthropic"
            } else {
                "openai"
            }
            .into(),
            base_url: "https://example.invalid".into(),
        },
        model: model.into(),
        thinking: Effort::Auto,
    }
}

fn chat(message: Value) -> Value {
    json!({"id":"discard","choices":[{"message":message,"finish_reason":"stop"}]})
}

fn call(id: &str) -> Value {
    json!({
        "id":id, "type":"function",
        "function":{"name":"list_instances","arguments":" {\n \"k\" : 2 } "}
    })
}

#[test]
fn deepseek_retains_every_assistant_message_including_the_final_answer() {
    let profile = profile("deepseek", "deepseek-flash");
    let mut messages = vec![json!({"role":"user","content":"A"})];
    for i in 1..=3 {
        let mut input = json!({
            "role":"assistant","content":null,"reasoning_content":format!("private {i}"),
            "metadata":"discard"
        });
        if i != 3 {
            input["tool_calls"] = json!([call(&i.to_string())]);
        } else {
            input["content"] = json!("answer A");
        }
        let envelope = capture(&profile, &chat(input.clone()), None).unwrap();
        assert_eq!(envelope.body()["choices"][0]["finish_reason"], "stop");
        let (message, step) = envelope.into_parts();
        input.as_object_mut().unwrap().remove("metadata");
        assert_eq!(message, input);
        assert_eq!(step.text(), Some(format!("private {i}").as_str()));
        let view = json!(step.view());
        assert_eq!(view["kind"], "full");
        assert_eq!(view["stepId"], step.step_id());
        assert_eq!(view["hasText"], true);
        assert!(step.signal());
        assert!(!view.to_string().contains("private"));
        messages.push(message);
        if i != 3 {
            messages.push(json!({"role":"tool","tool_call_id":i.to_string(),"content":"result"}));
        }
    }
    let before = messages.clone();
    close_turn(&profile, &mut messages);
    assert_eq!(messages, before);
    messages.push(json!({"role":"user","content":"B"}));
    assert_eq!(
        messages
            .iter()
            .filter(|m| m["reasoning_content"].is_string())
            .count(),
        3
    );

    for value in [json!(null), json!("")] {
        let body = chat(json!({"content":"OK","reasoning_content":value}));
        let (msg, record) = capture(&profile, &body, None).unwrap().into_parts();
        assert_eq!(msg.get("reasoning_content"), Some(&value));
        assert!(!record.signal());
    }
    let (msg, _) = capture(&profile, &chat(json!({"content":"OK"})), None)
        .unwrap()
        .into_parts();
    assert!(msg.get("reasoning_content").is_none());
}

#[test]
fn signed_messages_stay_in_order_and_only_old_claude_models_drop_closed_thinking() {
    let input = json!({"role":"assistant","content":[
        {"type":"thinking","thinking":"summary","signature":"signed"},
        {"type":"text","text":"Checking"},
        {"type":"redacted_thinking","data":"opaque"},
        {"type":"tool_use","id":"id1","name":"list_instances","input":{}},
        {"type":"thinking","thinking":"","signature":"also signed"},
        {"type":"tool_use","id":"id2","name":"list_instances","input":{}}
    ]});
    for (model, keep) in [
        ("claude-opus-4-5", true),
        ("claude-sonnet-4-6", true),
        ("claude-haiku-5-5", true),
        ("claude-sonnet-4-5-20250929", false),
        ("claude-opus-4-1", false),
        ("claude-haiku-4-5", false),
    ] {
        let profile = profile("anthropic", model);
        let (message, step) = capture(&profile, &input, None).unwrap().into_parts();
        assert_eq!(message, input);
        assert_eq!(json!(step.view())["kind"], "summary");
        assert_eq!(step.text(), Some("summary"));
        let mut closed = vec![message];
        close_turn(&profile, &mut closed);
        if keep {
            assert_eq!(closed[0], input);
        } else {
            assert_eq!(
                closed[0]["content"],
                json!([
                    input["content"][1],
                    input["content"][3],
                    input["content"][5]
                ])
            );
        }
    }
    let p = profile("anthropic", "claude-opus-5");
    let (_, step) = capture(
        &p,
        &json!({"content":[{"type":"redacted_thinking","data":"hidden"}]}),
        None,
    )
    .unwrap()
    .into_parts();
    assert_eq!(step.text(), None);
    assert_eq!(json!(step.view())["kind"], "none");
    let mut missing_signature = input;
    missing_signature["content"][0]
        .as_object_mut()
        .unwrap()
        .remove("signature");
    assert!(capture(&p, &missing_signature, None).is_err());
}

#[test]
fn encrypted_details_and_parallel_call_signatures_never_become_display_text() {
    let details = json!([
        {"type":"reasoning.text","text":"full","index":0,"signature":"signature"},
        {"type":"reasoning.encrypted","data":"cipher","id":null,"index":1},
        {"type":"reasoning.summary","summary":"summary","format":"example","index":2}
    ]);
    let p = profile("openrouter", "vendor/model");
    let body = chat(json!({"content":"OK","reasoning_details":details,"reasoning":"full"}));
    let (message, step) = capture(&p, &body, None).unwrap().into_parts();
    assert_eq!(message["reasoning_details"], details);
    assert_eq!(step.text(), Some("summary"));
    assert_eq!(json!(step.view())["kind"], "summary");
    let mut a = call("a");
    a["extra_content"] = json!({"google":{"thought_signature":"signature"}});
    let b = call("b");
    let p = profile("gemini", "gemini-3-pro");
    let body = chat(json!({"role":"assistant","content":null,"tool_calls":[a,b]}));
    let (message, step) = capture(&p, &body, None).unwrap().into_parts();
    assert_eq!(message, body["choices"][0]["message"]);
    assert_eq!(step.text(), None);
    assert_eq!(json!(step.view())["kind"], "none");
}

#[test]
fn older_chat_defaults_drop_only_previous_plain_reasoning_never_ciphertext() {
    for (preset, model, keep) in [
        ("moonshot", "kimi-k2.6", false),
        ("moonshot", "kimi-k2.7-code", true),
        ("moonshot", "kimi-k3", true),
        ("dashscope", "qwen3.6-flash", false),
        ("dashscope", "qwen3.8-max", true),
        ("zhipu", "glm-5.3", false),
        ("zhipu", "glm-5.4", true),
        ("stepfun", "step-5", true),
        ("mimo", "mimo-v2.6-pro", true),
        ("minimax", "MiniMax-M4", true),
    ] {
        let p = profile(preset, model);
        let body =
            chat(json!({"reasoning_content":"keep","content":null,"tool_calls":[call("a")]}));
        let (message, _) = capture(&p, &body, None).unwrap().into_parts();
        assert_eq!(message["reasoning_content"], "keep");
        let mut closed = vec![message];
        close_turn(&p, &mut closed);
        assert_eq!(
            closed[0].get("reasoning_content").is_some(),
            keep,
            "{model}"
        );
        assert_eq!(closed[0]["tool_calls"][0], call("a"));
    }
    let mut plan = profile("zhipu", "glm-5.2");
    if let Route::Preset { plan, .. } = &mut plan.route {
        *plan = true;
    }
    let mut closed =
        vec![json!({"role":"assistant","content":"answer","reasoning_content":"keep"})];
    close_turn(&plan, &mut closed);
    assert_eq!(closed[0]["reasoning_content"], "keep");
    for preset in ["dashscope", "volcengine"] {
        let p = profile(preset, "qwen4-max");
        let msg = json!({"role":"assistant","reasoning_content":"summary","encrypted_content":"cipher","content":"answer"});
        let (message, step) = capture(&p, &chat(msg.clone()), None).unwrap().into_parts();
        assert_eq!(json!(step.view())["kind"], "summary");
        assert_eq!(step.text(), Some("summary"));
        let mut closed = vec![message];
        close_turn(&p, &mut closed);
        assert_eq!(closed[0], msg);
    }
}

#[test]
fn only_reported_reasoning_usage_and_intervals_are_projected() {
    let p = profile("openai", "gpt-5");
    let mut body = chat(json!({"content":"OK"}));
    body["usage"] = json!({"completion_tokens_details":{"reasoning_tokens":0},"total_tokens":42});
    body["duration_ms"] = json!(100);
    let (_, step) = capture(&p, &body, None).unwrap().into_parts();
    assert!(!step.signal());
    let view = json!(step.view());
    assert_eq!(view["tokens"], 0);
    assert!(view["durationMs"].is_null());
    assert_eq!(view["kind"], "none");
    assert_eq!(view["hasText"], false);
    body["usage"] =
        json!({"completion_tokens_details":{"reasoning_tokens":17},"reasoning_duration_ms":1200});
    let (_, step) = capture(&p, &body, None).unwrap().into_parts();
    assert!(step.signal());
    assert_eq!(json!(step.view())["tokens"], 17);
    assert_eq!(json!(step.view())["durationMs"], 1200);
}

#[test]
fn invalid_ids_fail_and_only_excessive_batches_fail_as_whole_exchanges() {
    let p = profile("deepseek", "deepseek-flash");
    let mut missing = call("a");
    missing.as_object_mut().unwrap().remove("id");
    let seventeen: Vec<_> = (0..17).map(|i| call(&i.to_string())).collect();
    assert!(capture(
        &p,
        &chat(json!({"content":null,"tool_calls":seventeen})),
        None
    )
    .is_ok());
    let largest: Vec<_> = (0..MAX_CALLS).map(|i| call(&i.to_string())).collect();
    assert!(capture(
        &p,
        &chat(json!({"content":null,"tool_calls":largest})),
        None
    )
    .is_ok());
    for calls in [
        vec![call("a"), call("a")],
        vec![missing],
        vec![call("")],
        vec![call("a\n")],
        vec![call(&"x".repeat(257))],
    ] {
        let body = chat(json!({"content":null,"tool_calls":calls}));
        assert_eq!(
            capture(&p, &body, None).err().as_deref(),
            Some("assistant.invalidReplay")
        );
    }
    let oversized: Vec<_> = (0..=MAX_CALLS).map(|i| call(&i.to_string())).collect();
    let body = chat(json!({"content":null,"tool_calls":oversized}));
    assert_eq!(
        capture(&p, &body, None).err().as_deref(),
        Some("assistant.invalidReplay")
    );
    let p = profile("anthropic", "claude-sonnet-4-6");
    let call = json!({"type":"tool_use","id":"a","name":"test","input":{}});
    assert!(capture(&p, &json!({"content":[call,call]}), None).is_err());
    assert!(capture(
        &p,
        &json!({"content":[{"type":"tool_use","name":"test","input":{}}]}),
        None
    )
    .is_err());
}

#[test]
fn echo_in_private_material_aborts_before_parsing_and_plain_text_is_masked() {
    let p = profile("deepseek", "deepseek-flash");
    let key = Some("example-key");
    let body = chat(json!({"content":"example-key OK"}));
    let envelope = capture(&p, &body, key).unwrap();
    assert_eq!(
        envelope.body()["choices"][0]["message"]["content"],
        "[redacted] OK"
    );
    assert_eq!(envelope.into_parts().0["content"], "[redacted] OK");
    let mut tool = call("id");
    tool["function"]["arguments"] = json!(r#"{"x":"example-\u006bey"}"#);
    for message in [
        json!({"content":"OK","reasoning_content":"echo example-key"}),
        json!({"content":null,"tool_calls":[tool]}),
        json!({"content":"OK","reasoning_details":[{"type":"reasoning.text","text":"safe","signature":"example-key"}]}),
    ] {
        assert_eq!(
            capture(&p, &chat(message), key).err().as_deref(),
            Some("assistant.invalidReplay")
        );
    }
    let p = profile("anthropic", "claude-opus-4-5");
    let body =
        json!({"content":[{"type":"thinking","thinking":"private","signature":"example-key"}]});
    assert!(capture(&p, &body, key).is_err());
}

#[test]
fn expansion_is_bounded_plain_text_with_sensitive_values_and_controls_removed() {
    let p = profile("stepfun", "step-5");
    let sample = format!(
        "safe\u{202e}\u{0}\nBearer test-token\n{}",
        "中".repeat(40000)
    );
    let body = chat(json!({"reasoning":sample,"reasoning_content":sample,"content":"OK"}));
    let (message, step) = capture(&p, &body, None).unwrap().into_parts();
    assert_eq!(message["reasoning"], sample);
    let text = step.text().unwrap();
    assert!(text.starts_with("safe\n"));
    assert!(!text.contains("test-token"));
    assert!(text.len() <= MAX_DISPLAY_BYTES);
    assert_eq!(text.matches("safe").count(), 1);
    assert!(step.bytes() >= text.len());
    assert!(!json!(step.view()).to_string().contains("safe"));
}

#[test]
fn inline_tags_are_local_leading_complete_and_secondary_to_structured_text() {
    let literal = "Here is an example: <think>literal</think>.";
    let fenced = "~~~text\n<think>literal</think>\n~~~";
    let local = profile("lmstudio", "deepseek-r1");
    for input in [literal, fenced] {
        let (message, step) = capture(&local, &chat(json!({"content":input})), None)
            .unwrap()
            .into_parts();
        assert_eq!(message["content"], input);
        assert_eq!(step.text(), None);
    }
    let tagged = " \n<think>first</think>\n<think>second</think>\nAnswer.";
    let body = chat(json!({"content":tagged}));
    let envelope = capture(&local, &body, None).unwrap();
    assert_eq!(
        envelope.body()["choices"][0]["message"]["content"],
        "Answer."
    );
    let (message, step) = envelope.into_parts();
    assert_eq!(message["content"], "Answer.");
    assert_eq!(step.text(), Some("first\nsecond"));
    let (_, step) = capture(
        &local,
        &chat(json!({"content":tagged,"reasoning":"structured"})),
        None,
    )
    .unwrap()
    .into_parts();
    assert_eq!(step.text(), Some("structured"));
    let nested = "<think>first\n~~~\n</think>\n~~~\nsecond</think>Answer.";
    let envelope = capture(&local, &chat(json!({"content":nested})), None).unwrap();
    assert_eq!(
        envelope.body()["choices"][0]["message"]["content"],
        "Answer."
    );
    let incomplete = chat(json!({"content":"<think>partial","tool_calls":[call("id")]}));
    assert!(capture(&local, &incomplete, None).is_err());
    let (message, step) = capture(&profile("deepseek", "deepseek-flash"), &body, None)
        .unwrap()
        .into_parts();
    assert_eq!(message["content"], tagged);
    assert_eq!(step.text(), None);
    let mm = profile("minimax", "MiniMax-M2.5");
    let env = capture(&mm, &body, None).unwrap();
    assert_eq!(env.body()["choices"][0]["message"]["content"], "Answer.");
    assert_eq!(env.into_parts().0["content"], tagged);
}

#[test]
fn opaque_custom_routes_do_not_infer_display_kind_from_a_field_name() {
    let mut p = profile("deepseek", "deepseek-flash");
    p.route = Route::Custom {
        style: "openai".into(),
        base_url: "https://example.invalid".into(),
    };
    let body = chat(json!({"content":"OK","reasoning_content":"unknown"}));
    let (message, step) = capture(&p, &body, None).unwrap().into_parts();
    assert_eq!(message["reasoning_content"], "unknown");
    assert_eq!(step.text(), None);
    assert_eq!(json!(step.view())["kind"], "none");
    assert!(step.signal());
}

#[test]
fn signature_validation_and_display_follow_the_returned_protocol() {
    let gemini = profile("gemini", "gemini-4-neon");
    let mut misplaced = call("b");
    misplaced["extra_content"] = json!({"google":{"thought_signature":"signed"}});
    let body = chat(json!({"content":null,"tool_calls":[call("a"),misplaced]}));
    assert!(capture(&gemini, &body, None).is_err());
    let older = profile("gemini", "gemini-2.5-flash");
    assert!(capture(&older, &body, None).is_ok());

    let router = profile("openrouter", "anthropic/claude-sonnet-4.6");
    let details = json!([{"type":"reasoning.text","text":"visible","signature":"hidden"}]);
    let body = chat(json!({"content":"ok","reasoning_details":details,"reasoning":"visible"}));
    let (_, record) = capture(&router, &body, None).unwrap().into_parts();
    assert_eq!(record.text(), Some("visible"));
    assert_eq!(json!(record.view())["kind"], "summary");

    let details = json!([{"type":"reasoning.encrypted","data":"hidden"}]);
    let body = chat(json!({"content":"ok","reasoning_details":details,"reasoning":"hidden"}));
    let (message, record) = capture(&router, &body, None).unwrap().into_parts();
    assert_eq!(message["reasoning_details"], details);
    assert_eq!(record.text(), None);
    assert!(record.signal());
    assert_eq!(json!(record.view())["kind"], "none");
}

#[test]
fn upstream_changes_cannot_transfer_an_exchange() {
    let p = profile("openrouter", "anthropic/claude");
    assert!(upstream(&p, &json!({}), None, None).is_err());
    assert!(upstream(&p, &json!({"provider":"other"}), Some("first"), None).is_err());
    assert!(upstream(&p, &json!({"provider":"first"}), None, Some("first")).is_err());
    assert_eq!(
        upstream(&p, &json!({"provider":"first"}), Some("first"), None)
            .unwrap()
            .as_deref(),
        Some("first")
    );
}
