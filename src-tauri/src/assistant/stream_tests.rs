use crate::{
    assistant::llm::{parse_chat_response, run_turn_tests::block_on, stream::*},
    models::assistant::{Effort, ModelProfile, Route},
};
use std::sync::Mutex;

type Events = Arc<Mutex<Vec<Value>>>;

fn recorder() -> (Answer, Events) {
    let events = Events::default();
    let log = events.clone();
    let answer = Answer {
        session_id: "session".into(),
        stream_id: "stream".into(),
        signal: Arc::default(),
        current: Box::new(|| true),
        emit: Box::new(move |event| {
            log.lock()
                .unwrap()
                .push(serde_json::to_value(event).unwrap());
        }),
        seq: 0,
        last: String::new(),
    };
    (answer, events)
}

fn response(body: impl Into<reqwest::Body>) -> reqwest::Response {
    tauri::http::Response::builder()
        .header("content-type", "text/event-stream")
        .body(body.into())
        .unwrap()
        .into()
}

fn profile(preset: &str) -> ModelProfile {
    ModelProfile {
        id: "p".into(),
        revision: 1,
        name: "Aurora".into(),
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
        model: "Aurora".into(),
        thinking: Effort::Auto,
    }
}

fn data(value: Value) -> String {
    format!("data: {value}\n\n")
}

fn delta(value: Value) -> String {
    data(json!({"choices":[{"index":0,"delta":value}]}))
}

fn end(reason: &str) -> String {
    data(json!({"choices":[{"delta":{},"finish_reason":reason}]})) + "data: [DONE]\n\n"
}

fn decode(provider: &str, input: &str) -> ResultFrame<Value> {
    let (mut answer, _) = recorder();
    let mut decoder = Decoder::new(RequestKind::Text, provider, 200, None, &mut answer);
    for byte in input.as_bytes().chunks(1) {
        decoder.push(byte)?;
    }
    decoder.finish()
}

// The source cannot yield the tail until the renderer receives the first
// public text. A client buffering the whole body would time out here.
#[test]
fn answer_precedes_the_last_transport_chunk() {
    block_on(async {
        let (mut answer, events) = recorder();
        let gate = Arc::new(tokio::sync::Notify::new());
        let release = gate.clone();
        let emit = answer.emit;
        answer.emit = Box::new(move |event| {
            emit(event);
            release.notify_one();
        });
        let head = "\u{feff}: keepalive\r\n\r\ndata: {\"choices\":[\r\ndata: {\"delta\":{\"reasoning_content\":\"hidden\",\"content\":\"极光\"}}]}\r\n\r\n";
        let parts = futures_util::stream::unfold(0, move |i| {
            let gate = gate.clone();
            async move {
                let bytes = match i {
                    i if i < head.len() => vec![head.as_bytes()[i]],
                    i if i == head.len() => {
                        gate.notified().await;
                        (delta(json!({"content":" Aurora"})) + &end("stop")).into_bytes()
                    }
                    _ => return None,
                };
                Some((Ok::<_, std::io::Error>(bytes), i + 1))
            }
        });
        let read = read_response(
            RequestKind::Text,
            response(reqwest::Body::wrap_stream(parts)),
            "openai",
            None,
            Some(&mut answer),
        );
        let result = tokio::time::timeout(Duration::from_secs(5), read)
            .await
            .unwrap()
            .unwrap();
        let Body::Events(body) = result else {
            panic!("expected events")
        };
        let envelope = replay::capture(&profile("deepseek"), &body, None).unwrap();
        let turn = parse_chat_response("openai", envelope.body()).unwrap();
        answer.publish(&turn.text);
        let events = events.lock().unwrap();
        assert_eq!(
            events[0],
            json!({"sessionId":"session","streamId":"stream","seq":1,"text":"极光"})
        );
        assert_eq!(events.last().unwrap()["text"], "极光 Aurora");
        assert_eq!(envelope.into_parts().1.text(), Some("hidden"));
    });
}

#[test]
fn private_tags_and_split_echoes_are_never_published() {
    for marker in [
        "<｜｜DSML｜｜ calls>",
        "<||DSML|| invoke ",
        "<｜DSML｜tool_calls>",
        "<|DSML|",
    ] {
        let raw = format!("Aurora\n{marker}hidden");
        for (end, _) in raw.char_indices().skip(7) {
            assert_eq!(visible(&raw[..end], None, false), Ok("Aurora\n"));
        }
        assert_eq!(visible(&raw, None, true), Err(ASSISTANT_TEXT_TOOL_CALL));
    }
    let hidden = "<think>private\n~~~\n</think>\n~~~\nmore</think>";
    for (end, _) in hidden.char_indices() {
        assert!(visible(&hidden[..end], None, false)
            .unwrap_or_default()
            .is_empty());
    }
    assert_eq!(
        visible(&format!("{hidden} Aurora"), None, false),
        Ok("Aurora")
    );
    let key = Some("AuroraExample");
    assert_eq!(visible("OK Auro", key, false), Ok("OK "));
    assert!(visible("OK AuroraExample<", key, false).is_err());
}

#[test]
fn indexed_parallel_calls_wait_for_a_complete_batch_and_keep_private_replay() {
    let first = delta(json!({"reasoning_content":"one","tool_calls":[
        {"index":0,"id":"a","type":"function","function":{"name":"list_","arguments":"{\"page\":"}},
        {"index":1,"id":"b","type":"function","function":{"name":"second","arguments":"{"}}
    ]}));
    let second = delta(json!({"reasoning_content":"two","tool_calls":[
        {"index":1,"function":{"arguments":"}"}},
        {"index":0,"function":{"name":"items","arguments":"2}"}}
    ]}));
    let prefix = first + &second;
    assert!(decode("openai", &prefix).is_err());
    assert!(decode("openai", &(prefix.clone() + &end("length"))).is_err());
    assert!(decode("openai", &(prefix.clone() + &end("stop"))).is_err());
    assert!(decode(
        "openai",
        &(prefix.clone() + end("tool_calls").trim_end_matches("data: [DONE]\n\n"))
    )
    .is_err());
    let body = decode("openai", &(prefix + &end("tool_calls"))).unwrap();
    let envelope = replay::capture(&profile("deepseek"), &body, None).unwrap();
    let turn = parse_chat_response("openai", envelope.body()).unwrap();
    assert_eq!(turn.tool_calls.len(), 2);
    assert_eq!(turn.tool_calls[0].name, "list_items");
    assert_eq!(turn.tool_calls[0].arguments, json!({"page":2}));
    let (message, record) = envelope.into_parts();
    assert_eq!(message["reasoning_content"], "onetwo");
    assert_eq!(record.text(), Some("onetwo"));
    assert!(message["tool_calls"][0].get("index").is_none());
}

fn messages(frames: &[Value]) -> String {
    frames
        .iter()
        .map(|v| {
            format!(
                "event: {}\r\n{}",
                v["type"].as_str().unwrap(),
                data(v.clone())
            )
        })
        .collect()
}

#[test]
fn signed_thinking_and_input_fragments_are_private_and_replayable() {
    let frames = [
        json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":10}}}),
        json!({"type":"ping"}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hidden"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"nature"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"opaque"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"Aurora"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"content_block_start","index":3,"content_block":{"type":"tool_use","id":"a","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":3,"delta":{"type":"input_json_delta","partial_json":"{\"arg\":"}}),
        json!({"type":"content_block_delta","index":3,"delta":{"type":"input_json_delta","partial_json":"\"private\"}"}}),
        json!({"type":"content_block_stop","index":3}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":22}}),
        json!({"type":"message_stop"}),
    ];
    let (mut answer, events) = recorder();
    let mut reader = Decoder::new(RequestKind::Text, "anthropic", 200, None, &mut answer);
    for frame in frames.chunks(1) {
        reader.push(messages(frame).as_bytes()).unwrap();
    }
    let body = reader.finish().unwrap();
    assert_eq!(body["usage"], json!({"input_tokens":10,"output_tokens":22}));
    let envelope = replay::capture(&profile("anthropic"), &body, None).unwrap();
    let turn = parse_chat_response("anthropic", envelope.body()).unwrap();
    assert_eq!(turn.tool_calls[0].arguments, json!({"arg":"private"}));
    let (message, record) = envelope.into_parts();
    assert_eq!(message["content"][0]["signature"], "signature");
    assert_eq!(record.text(), Some("hidden"));
    answer.publish("");
    answer.publish("Final");
    let events = events.lock().unwrap();
    assert_eq!(events.len(), 3);
    for (i, expected) in ["Aurora", "", "Final"].iter().enumerate() {
        assert_eq!(events[i]["seq"], i + 1);
        assert_eq!(events[i]["text"], *expected);
    }

    for missing in [0, 11, 13, 15, 16, 17] {
        let mut broken = frames.to_vec();
        broken.remove(missing);
        assert!(decode("anthropic", &messages(&broken)).is_err());
    }
}

#[test]
fn cancellation_while_waiting_for_data_stops_publication() {
    block_on(async {
        let (mut answer, events) = recorder();
        let signal = answer.signal.clone();
        let emitted = Arc::new(tokio::sync::Notify::new());
        let gate = emitted.clone();
        let emit = answer.emit;
        answer.emit = Box::new(move |event| {
            emit(event);
            gate.notify_one();
        });
        use futures_util::StreamExt;
        let input = futures_util::stream::once(async {
            Ok::<_, std::io::Error>(delta(json!({"content":"Aurora"})).into_bytes())
        })
        .chain(futures_util::stream::pending());
        let read = read_response(
            RequestKind::Text,
            response(reqwest::Body::wrap_stream(input)),
            "openai",
            None,
            Some(&mut answer),
        );
        let cancel = async {
            emitted.notified().await;
            signal.stop();
        };
        let request = signal.until_cancelled(read);
        let (result, _) = tokio::time::timeout(
            Duration::from_secs(5),
            futures_util::future::join(request, cancel),
        )
        .await
        .unwrap();
        assert!(matches!(result,Err(e) if e == crate::turn_signal::INVALID));
        answer.publish("late");
        assert_eq!(events.lock().unwrap().len(), 1);
    });
}

#[test]
fn ordinary_json_fallback_and_unrequested_streams_stay_buffered() {
    block_on(async {
        let (mut answer, events) = recorder();
        let json = json!({"choices":[{"message":{"content":"Aurora"}}]});
        let Body::Buffered(bytes) = read_response(
            RequestKind::Text,
            response(format!(" \n {json}")),
            "openai",
            None,
            Some(&mut answer),
        )
        .await
        .unwrap() else {
            panic!("expected a JSON response");
        };
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), json);
        let sse = delta(json!({"content":"Aurora"})) + &end("stop");
        let Body::Buffered(bytes) = read_response(RequestKind::Text, response(sse.clone()), "openai", None, None)
            .await
            .unwrap()
        else {
            panic!("unexpected stream");
        };
        assert_eq!(bytes, sse.as_bytes());
        assert!(events.lock().unwrap().is_empty());
    });
}

#[test]
fn aurora_done_without_a_reason_keeps_text_but_does_not_confirm_a_diagnosis() {
    let profile = profile("deepseek");
    for (tail, confirmed) in [("data: [DONE]\n\n".to_owned(), false), (end("stop"), true)] {
        let input = delta(json!({"content":"Aurora"})) + &tail;
        let body = decode("openai", &input).unwrap();
        let (turn, _, _) = super::super::parse_provider_turn(
            &profile, &body, 200, None, None, true, true,
        ).unwrap();
        assert_eq!(turn.text, "Aurora");
        assert!(!turn.truncated);
        assert_eq!(turn.confirmed_end, confirmed);
    }
    let call = delta(json!({"tool_calls":[{"index":0,"id":"a","function":{
        "name":"list_instances","arguments":"{}"
    }}]}));
    assert!(decode("openai", &(call + "data: [DONE]\n\n")).is_err());
}

#[test]
fn malformed_frames_provider_errors_and_missing_end_never_admit_calls() {
    let prefix = delta(
        json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"lookup","arguments":"{}"}}]}),
    );
    for broken in [
        "data: {invalid}\n\n",
        "event: error\ndata: {\"message\":\"private\"}\n\n",
        "data: {\"error\":{\"message\":\"private\"}}\n\n",
        "data: {\"base_resp\":{\"status_code\":12}}\n\n",
        "data: {\"choices\":[{\"finish_reason\":\"error\"}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":99}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\"}}]}}]}\n\n",
    ] {
        let failure = decode("openai",&(prefix.clone()+broken+&end("tool_calls"))).unwrap_err();
        assert!(!failure.chat_error().contains("private"));
    }
    let body = decode(
        "openai",
        &(delta(json!({"content":"cut"})) + &end("length")),
    )
    .unwrap();
    assert!(parse_chat_response("openai", &body).unwrap().truncated);
    let invalid = decode(
        "openai",
        "data: {\"error\":{\"code\":\"context_length_exceeded\"}}\r\r",
    )
    .unwrap_err();
    assert_eq!(invalid.kind, super::super::CONTEXT_OVERFLOW);
}

#[test]
fn response_limit_counts_all_stream_bytes_including_comments() {
    block_on(async {
        let (mut answer, _) = recorder();
        let padding = vec![b':'; MAX_RESPONSE_BYTES];
        let chunks =
            futures_util::stream::iter([padding, b"\n\n".to_vec()].map(Ok::<_, std::io::Error>));
        let result = read_response(
            RequestKind::Text,
            response(reqwest::Body::wrap_stream(chunks)),
            "openai",
            None,
            Some(&mut answer),
        )
        .await;
        assert!(matches!(result, Err(f) if f.status == Some(200)));
    });
}

#[test]
fn tool_batches_require_clean_termination_and_replay_admission() {
    let tool = delta(json!({"tool_calls":[
        {"index":0,"id":"a","type":"function","function":{"name":"lookup","arguments":"{}"}}
    ]}));
    let payload = tool + &end("tool_calls");
    for bad in [
        payload.replace("data: [DONE]", "event: error\ndata: [DONE]"),
        payload.replace(
            "data: [DONE]",
            "data: {\"error\":\"unavailable\"}\n\ndata: [DONE]",
        ),
        payload.clone() + &delta(json!({"content":"late"})),
        payload.clone() + "data: {\n",
    ] {
        assert!(decode("openai", &bad).is_err());
    }
    let profile = profile("deepseek");
    let parse = |body: &Value, tools| {
        super::super::parse_provider_turn(&profile, body, 200, None, None, tools, true)
    };
    let mut body = decode("openai", &payload).unwrap();
    assert!(parse(&body, true).is_ok());
    assert!(parse(&body, false).is_err());
    let calls = body["choices"][0]["message"]["tool_calls"]
        .as_array_mut()
        .unwrap();
    calls.push(calls[0].clone());
    assert!(parse(&body, true).is_err());
}

#[test]
fn no_private_text_in_snapshots_or_final_answer() {
    let (mut answer, events) = recorder();
    let profile = profile("deepseek");
    let key = Some("AuroraExample");
    let mut decoder = Decoder::new(RequestKind::Text, "openai", 200, key, &mut answer);
    let pieces = [
        "<th",
        "ink>hidden",
        "</think>",
        "Visible ",
        "Auro",
        "raExample",
    ];
    for piece in pieces {
        decoder
            .push(delta(json!({"content":piece})).as_bytes())
            .unwrap();
        decoder.flush();
    }
    decoder.push(end("stop").as_bytes()).unwrap();
    let body = decoder.finish().unwrap();
    let (turn, _, _) =
        super::super::parse_provider_turn(&profile, &body, 200, key, None, true, true).unwrap();
    assert_eq!(turn.text, "Visible [redacted]");
    answer.publish(&turn.text);
    let log = events.lock().unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(log[0]["text"], "Visible ");
    assert_eq!(log[1]["text"], "Visible [redacted]");
    drop(log);

    let mut decoder = Decoder::new(RequestKind::Text, "openai", 200, None, &mut answer);
    for piece in ["Public<", "｜｜DS", "ML｜｜ calls>", "private"] {
        decoder
            .push(delta(json!({"content":piece})).as_bytes())
            .unwrap();
        decoder.flush();
    }
    decoder.push(end("stop").as_bytes()).unwrap();
    let body = decoder.finish().unwrap();
    assert!(
        matches!(super::super::parse_provider_turn(&profile,&body,200,None,None,true,true),
        Err(e) if e == ASSISTANT_TEXT_TOOL_CALL)
    );
    let log = events.lock().unwrap();
    assert_eq!(log.len(), 3);
    assert_eq!(log[2]["text"], "Public");
}

#[test]
fn usage_details_and_pin_follow_the_original_route() {
    let stream = data(json!({"provider":"Aurora","choices":[{"delta":{
        "reasoning_details":[{"index":0,"type":"reasoning.text","text":"first"}]
    }}]}))
        + &delta(
            json!({"reasoning_details":[{"index":0,"type":"reasoning.text","text":"second"}],"content":"OK"}),
        )
        + &data(json!({"choices":[{"delta":{},"finish_reason":"stop"}]}))
        + &data(json!({"usage":{"reasoning_tokens":17}}))
        + "data: [DONE]\n\n";
    let body = decode("openai", &stream).unwrap();
    let profile = profile("openrouter");
    let (turn, record, pin) =
        super::super::parse_provider_turn(&profile, &body, 200, None, None, true, true).unwrap();
    assert_eq!(turn.text, "OK");
    assert_eq!(record.text(), Some("firstsecond"));
    assert_eq!(serde_json::to_value(record.view()).unwrap()["tokens"], 17);
    assert_eq!(pin.as_deref(), Some("Aurora"));
    assert!(super::super::parse_provider_turn(
        &profile,
        &body,
        200,
        None,
        Some("other"),
        true,
        true
    )
    .is_err());
}

#[test]
fn transport_failure_and_invalid_utf8_never_become_partial_success() {
    block_on(async {
        let (mut answer, _) = recorder();
        let chunks = futures_util::stream::iter([
            Ok((delta(json!({"content":"Aurora"})) + &end("stop")).into_bytes()),
            Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)),
        ]);
        let result = read_response(
            RequestKind::Text,
            response(reqwest::Body::wrap_stream(chunks)),
            "openai",
            None,
            Some(&mut answer),
        )
        .await;
        assert!(result.is_err());
        let bytes = b"data: \xff\n\ndata: [DONE]\n\n".to_vec();
        assert!(
            read_response(RequestKind::Text, response(bytes), "openai", None, Some(&mut answer))
                .await
                .is_err()
        );
    });
}

#[test]
fn http_errors_and_oversized_headers_never_preview_the_body() {
    block_on(async {
        let (mut answer, events) = recorder();
        let source = delta(json!({"content":"private"})) + &end("stop");
        for status in [400, 401, 503] {
            let failed = tauri::http::Response::builder()
                .status(status)
                .body(source.clone())
                .unwrap();
            assert!(matches!(
                read_response(RequestKind::Text, failed.into(), "openai", None, Some(&mut answer)).await,
                Ok(Body::Buffered(_))
            ));
        }
        let body = response(vec![b' '; MAX_RESPONSE_BYTES + 1]);
        assert!(read_response(RequestKind::Text, body, "openai", None, Some(&mut answer))
            .await
            .is_err());
        assert!(events.lock().unwrap().is_empty());
    });
}

// Exercise the root turn, including payload preparation, real HTTP framing
// and the same admission path that owns conversation history.
#[test]
fn root_turn_requests_streaming_on_both_routes() {
    use crate::assistant::{approval, llm::run_turn_tests as fixtures, profiles};
    use std::{io::Write, net::TcpListener};

    for provider in ["openai", "anthropic"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (_root, ctx) = fixtures::fixture(provider, listener.local_addr().unwrap().port(), "readOnly");
        let snapshot = profiles::default_snapshot(&ctx.state).unwrap();
        let mut turn = session::Conversation::new(snapshot);
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let (_, body) = fixtures::read_http_with_headers(&mut socket).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["stream"], true);
            let events = if provider == "openai" {
                delta(json!({"role":"assistant","content":"Aurora"}))
                    + &delta(json!({"content":" ready"})) + &end("stop")
            } else {
                messages(&[
                    json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
                    json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
                    json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Aurora"}}),
                    json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":" ready"}}),
                    json!({"type":"content_block_stop","index":0}),
                    json!({"type":"message_delta","delta":{"stop_reason":"end_turn"}}),
                    json!({"type":"message_stop"}),
                ])
            };
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").unwrap();
            for piece in events.as_bytes().chunks(13) {
                write!(socket, "{:x}\r\n", piece.len()).unwrap();
                socket.write_all(piece).unwrap();
                socket.write_all(b"\r\n").unwrap();
            }
            socket.write_all(b"0\r\n\r\n").unwrap();
        });
        let response = block_on(super::super::run_with_stream(
            &ctx,
            fixtures::user_turn("Aurora"),
            &mut turn,
            approval::issued(),
            Some("stream".into()),
            vec![],
        )).unwrap();
        server.join().unwrap();
        assert_eq!(response.reply, "Aurora ready");
        assert!(response.traces.is_empty());
    }
}
