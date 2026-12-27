use super::*;
use crate::assistant::llm::run_turn_tests::{
    block_on, fixture, openai_calls, openai_text, MockProvider,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::json;

fn jpeg(size: usize) -> String {
    // Pad a single component scan to exercise real request budgets.
    let mut bytes = vec![
        255, 216, 255, 192, 0, 11, 8, 0, 1, 0, 1, 1, 1, 17, 0, 255, 218, 0, 8, 1, 1, 0, 0, 63, 0,
    ];
    bytes.resize(size, 1);
    bytes.extend([255, 217]);
    format!("data:image/jpeg;base64,{}", STANDARD.encode(bytes))
}

fn start(id: &str, prompt: &str, images: Vec<String>) -> Start {
    serde_json::from_value(json!({"sessionId": id, "prompt": prompt, "images": images}))
        .expect("Aurora can attach images to a new prompt")
}

#[test]
fn aurora_images_use_native_blocks_and_leave_the_next_request_text_only() {
    for provider in ["openai", "anthropic"] {
        let mock = MockProvider::start_with(vec![], move |_| {
            if provider == "openai" {
                openai_text("Aurora")
            } else {
                json!({"content":[{"type":"text","text":"Aurora"}],"stop_reason":"end_turn"})
            }
        });
        let (_root, ctx) = fixture(provider, mock.port, "readOnly");
        let sessions = Sessions::default();
        let id = sessions
            .open("main", profiles::default_snapshot(&ctx.state).unwrap())
            .unwrap();
        let run = |text, images| {
            block_on(sessions.run("main", &ctx, Input::Start(start(&id, text, images)))).unwrap()
        };
        let image = jpeg(120);
        let reply = run("Aurora", vec![image.clone(), jpeg(160)]);
        assert!(!serde_json::to_string(&reply)
            .unwrap()
            .contains(&image[23..]));
        run("", vec![jpeg(200)]);
        run("next", vec![]);
        let sent = mock.requests();
        let content = &sent[0]["messages"].as_array().unwrap().last().unwrap()["content"];
        assert_eq!(content.as_array().unwrap().len(), 3);
        if provider == "openai" {
            assert_eq!(
                content[0],
                json!({"type":"image_url","image_url":{"url":image}})
            );
        } else {
            assert_eq!(
                content[0],
                json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":&image[23..]}})
            );
        }
        assert_eq!(content[2], json!({"type":"text","text":"Aurora"}));
        assert_eq!(
            sent[1]["messages"].as_array().unwrap().last().unwrap()["content"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(!sent[1].to_string().contains(&image[23..]));
        assert!(!sent[2].to_string().contains(&jpeg(200)[23..]));
        assert!(sent[2].to_string().contains("Aurora"));
    }
}

#[test]
fn aurora_images_refused_or_too_large_never_retry_silently() {
    for provider in ["openai", "anthropic"] {
        for (status, code) in [
            (400, "assistant.imageRefused"),
            (413, "assistant.imageTooLarge"),
        ] {
            let mock = MockProvider::openai(vec![json!({
                "_mock_status":status, "error":{"message":"Model does not support image input. private-sentinel"}
            })]);
            let (_root, ctx) = fixture(provider, mock.port, "fullAccess");
            let sessions = Sessions::default();
            let id = sessions
                .open("main", profiles::default_snapshot(&ctx.state).unwrap())
                .unwrap();
            let run = |images| {
                block_on(sessions.run("main", &ctx, Input::Start(start(&id, "Aurora", images))))
            };
            let err = run(vec![jpeg(300)]).err().unwrap();
            assert_eq!(err, code);
            assert_eq!(crate::errors::expected(err).code, code);
            assert_eq!(
                run(vec![jpeg(512 * 1024)]).err().unwrap(),
                "assistant.imageTooLarge"
            );
            for invalid in [
                vec![jpeg(100); 5],
                vec!["https://example.invalid/remote.jpg".into()],
                vec!["data:image/jpeg;base64,AAAA".into()],
            ] {
                assert!(run(invalid).is_err());
            }
            assert_eq!(mock.requests().len(), 1);
        }
    }
}

#[test]
fn aurora_images_survive_approval_and_answer_retry_without_repeating_the_write() {
    let call = openai_calls(&[(
        "edit",
        "update_instance_notes",
        json!({"instanceId":"inst-1","notes":"Aurora"}),
    )]);
    let mock = MockProvider::openai(vec![
        call,
        json!({"_mock_status":503,"error":"later"}),
        openai_text("done"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "controlled");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |input| block_on(sessions.run("main", &ctx, input)).unwrap();
    let image = jpeg(200_000);
    let pending = run(Input::Start(start(&id, "Aurora", vec![image.clone()])));
    let failed = run(Input::Resume(Resume {
        session_id: id.clone(),
        handle: pending.handle.unwrap(),
        approved: vec![pending.pending_approvals[0].id.clone()],
        denied: vec![],
    }));
    assert_eq!(failed.traces[0].status, "approved");
    let done = run(Input::Retry(Retry {
        session_id: id,
        handle: failed.handle.unwrap(),
    }));
    assert!(done.traces.is_empty());
    let sent = mock.requests();
    assert_eq!(sent.len(), 3);
    assert!(sent
        .iter()
        .all(|request| request.to_string().contains(&image)));
    assert!(sent[2].get("tools").is_none());
}

#[test]
fn aurora_images_keep_the_recap_with_the_prompt_after_compaction() {
    let mock = MockProvider::openai(vec![
        openai_text("old"),
        json!({"_mock_status":400, "error":{"code":"context_length_exceeded"}}),
        openai_text("done"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let sessions = Sessions::default();
    let id = sessions
        .open("main", profiles::default_snapshot(&ctx.state).unwrap())
        .unwrap();
    let run = |text: &str, images| {
        block_on(sessions.run("main", &ctx, Input::Start(start(&id, text, images)))).unwrap()
    };
    run(&"old".repeat(300), vec![]);
    run("Aurora", vec![jpeg(150_000)]);
    let sent = mock.requests();
    let content = &sent[2]["messages"][1]["content"];
    assert_eq!(content[0]["type"], "image_url");
    let text = content[1]["text"].as_str().unwrap();
    assert!(text.contains("earlier steps omitted") && text.ends_with("Aurora"));
}

#[test]
fn aurora_images_stay_out_of_wakes_and_delegated_requests() {
    let versions = "list_installed_versions";
    let task = json!({"task":"Check versions","profile":"current","allowed_tools":[versions]});
    let mock = MockProvider::openai(vec![
        openai_calls(&[("job", "delegate_task", task)]),
        openai_calls(&[("inspect", versions, json!({}))]),
        openai_text(
            &json!({
                "status":"completed", "summary":"No versions found.",
                "facts":[{"source":versions,"value":"0 versions"}],"unknowns":[]
            })
            .to_string(),
        ),
        openai_text("Aurora done"),
    ]);
    let (_root, ctx) = fixture("openai", mock.port, "fullAccess");
    let sessions = Sessions::default();
    let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
    let wake = sessions
        .open_with("main", snapshot.clone(), true, false)
        .unwrap();
    let id = sessions.open("main", snapshot).unwrap();
    let run = |input| block_on(sessions.run("main", &ctx, input));
    let image = jpeg(400);
    assert!(run(Input::Wake(start(&wake, "Aurora", vec![image.clone()]))).is_err());
    let reply = run(Input::Start(start(&id, "Aurora", vec![image.clone()]))).unwrap();
    assert_eq!(reply.reply, "Aurora done");
    let sent = mock.requests();
    assert_eq!(sent.len(), 4);
    assert!(sent[0].to_string().contains(&image));
    assert!(!sent[1].to_string().contains(&image[23..]));
    assert!(!sent[2].to_string().contains(&image[23..]));
    assert!(sent[3].to_string().contains(&image));
}

#[test]
fn aurora_images_rejected_in_a_success_envelope_still_allow_a_text_turn() {
    for provider in ["openai", "anthropic"] {
        let done = if provider == "openai" {
            openai_text("ok")
        } else {
            json!({"content":[{"type":"text","text":"ok"}],"stop_reason":"end_turn"})
        };
        let mock = MockProvider::openai(vec![json!({"error":{"code":"unsupported_image"}}), done]);
        let (_root, ctx) = fixture(provider, mock.port, "readOnly");
        let sessions = Sessions::default();
        let id = sessions
            .open("main", profiles::default_snapshot(&ctx.state).unwrap())
            .unwrap();
        let run = |images| {
            block_on(sessions.run("main", &ctx, Input::Start(start(&id, "Aurora", images))))
        };
        assert_eq!(
            run(vec![jpeg(100)]).err().unwrap(),
            "assistant.imageRefused"
        );
        assert_eq!(run(vec![]).unwrap().reply, "ok");
        assert!(!mock.requests()[1].to_string().contains(&jpeg(100)[23..]));
    }
}
