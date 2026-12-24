//! On-screen settings against loopback providers.

use Reply::{Json, Raw};
use crate::{
    assistant::{ASSISTANT_SECRET_KEY, connection, llm::{*, run_turn_tests::{block_on, fixture, read_http_with_headers, user_turn, write_json}}, profiles, save_key},
    errors::{AppResult, assistant::classify_failure},
    state::LauncherState,
};
use std::{io::Write, net::{TcpListener, TcpStream}, sync::mpsc};

fn target(state: &LauncherState, provider: &str, base: &str, model: &str) -> Result<profiles::Snapshot, String> {
    let snapshot = profiles::default_snapshot(state)?;
    let route = crate::models::assistant::Route::from_endpoint(provider, base)?;
    profiles::draft(state, &snapshot.profile.id, snapshot.profile.revision, route, model.into())
}

async fn list_models(state: &LauncherState, provider: &str, base: &str) -> AppResult<crate::assistant::AssistantModelList> {
    connection::list_models(state, &target(state, provider, base, "")?).await
}

async fn test_connection(state: &LauncherState, provider: &str, base: &str, model: &str) -> AppResult<crate::assistant::AssistantConnectionReport> {
    connection::test_connection(state, &target(state, provider, base, model)?).await
}
const KEY: &str = "Lumen-fixture-Check42";

#[test]
fn models_urls_preserve_the_provider_base_path() {
    for (provider, base, expected) in [
        ("openai", "", "https://api.openai.com/v1/models"),
        ("openai", "https://api.deepseek.com/v1", "https://api.deepseek.com/v1/models"),
        ("openai", "https://api.deepseek.com/chat/completions/", "https://api.deepseek.com/models"),
        (
            "openai",
            "https://generativelanguage.googleapis.com/v1beta/openai/",
            "https://generativelanguage.googleapis.com/v1beta/openai/models",
        ),
        ("openai", "http://127.0.0.1:11434/v1", "http://127.0.0.1:11434/v1/models"),
        ("openai", "https://relay.test/path/v1/chat/completions", "https://relay.test/path/v1/models"),
        ("anthropic", "", "https://api.anthropic.com/v1/models?limit=1000"),
        ("anthropic", "https://api.deepseek.com/anthropic", "https://api.deepseek.com/anthropic/v1/models?limit=1000"),
        ("anthropic", "https://relay.test/v1/", "https://relay.test/v1/models?limit=1000"),
        ("anthropic", "https://relay.test/api/v1/messages/", "https://relay.test/api/v1/models?limit=1000"),
    ] {
        let url = resolve_models_url(provider, &effective_base_url(provider, base)).unwrap();
        assert_eq!(url.as_str(), expected, "{base}");
    }
    for invalid in ["http://remote.test", "https://relay.test/?x=1", "https://user@relay.test"] {
        assert!(resolve_models_url("openai", invalid).is_err());
    }
}

#[test]
fn provider_failure_classification_covers_common_services() {
    for (status, body, kind) in [
        (
            400,
            r#"{"error":{"message":"The supported API model names are deepseek-flash, deepseek-v4-pro, but you passed deepseek-no-such-model. (request_id: …)","type":"invalid_request_error"}}"#,
            "model",
        ),
        (404, r#"{"error":{"message":"Not Found (request_id: …)"}}"#, "address"),
        (401, r#"{"error":{"message":"Incorrect API key provided"}}"#, "unauthorized"),
        (403, r#"{"type":"error","error":{"type":"permission_error","message":"Permission denied"}}"#, "forbidden"),
        (402, "Insufficient Balance", "balance"),
        (429, "You exceeded your current quota, please check your plan and billing details.", "balance"),
        (400, "Your credit balance is too low to access the Anthropic API.", "balance"),
        (402, "This request requires more credits, or fewer max_tokens.", "balance"),
        (429, "余额不足", "balance"),
        (403, "账号欠费", "balance"),
        (429, "Too many requests", "rateLimited"),
        (404, "model_not_found", "model"),
        (404, "The model `gpt-example` does not exist or you do not have access to it.", "model"),
        (400, "Model Not Exist", "model"),
        (400, "The supported API model names are a, b, but you passed my-tool-model.", "model"),
        (400, "Tools only support valid JSON schemas.", "badRequest"),
        (422, "Invalid model ID", "model"),
        (404, "model: claude-unknown", "model"),
        (404, "No endpoints found for vendor/model-name.", "model"),
        (404, r#"{"error":"model 'llama3' not found, try pulling it first"}"#, "model"),
        (400, "不支持此模型", "model"),
        (400, "This model does not support tools", "tools"),
        (400, "Function calling is not supported", "tools"),
        (400, "Unsupported parameter: 'tool_choice'", "tools"),
        (405, "Method not allowed", "address"),
        (302, "", "address"),
        (200, "<!DOCTYPE html><html>Login</html>", "address"),
        (503, "Service Unavailable", "server"),
        (400, "Invalid request body", "badRequest"),
        (200, "Missing content array in Anthropic response", "invalidResponse"),
        (200, "{}", "invalidResponse"),
    ] {
        assert_eq!(classify_failure(Some(status), &provider_message(body, None)), kind, "{body}");
    }
    for (message, kind) in [
        ("operation timed out", "timeout"),
        ("Timeout", "timeout"),
        ("dns error", "network"),
        ("Connection refused", "network"),
        ("connection reset by peer", "network"),
        ("TLS certificate invalid", "network"),
        ("proxy connect failed", "network"),
        ("API Key 格式无效", "unauthorized"),
    ] {
        assert_eq!(classify_failure(None, message), kind, "{message}");
    }
}

#[test]
fn provider_messages_use_the_first_available_field_and_redact_before_truncation() {
    for (body, message) in [
        (r#"{"error":{"message":"nested"},"message":"top","detail":"last"}"#, "nested"),
        (r#"{"error":"simple","message":"top","detail":"last"}"#, "top"),
        (r#"{"error":"simple","detail":"last"}"#, "simple"),
        (r#"{"error":{"message":""},"detail":"last"}"#, "last"),
        (r#"{"reason":"unknown"}"#, r#"{"reason":"unknown"}"#),
        (" Bad Gateway ", "Bad Gateway"),
    ] {
        assert_eq!(provider_message(body, None), message);
    }
    let body = json!({"error": {"message": format!("{}abc42{}", "文".repeat(237), "文".repeat(100))}});
    let message = provider_message(&body.to_string(), Some("abc42"));
    assert_eq!(message.chars().count(), 240);
    assert!(message.ends_with('…') && !message.contains("ab"));
}

enum Reply {
    Json(u16, Value),
    Raw(String),
}

struct Provider {
    port: u16,
    origin: String,
    requests: mpsc::Receiver<(String, Value)>,
}

impl Provider {
    fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (record, requests) = mpsc::channel();
        std::thread::spawn(move || {
            let mut replies = replies.into_iter();
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let Some((head, body)) = read_http_with_headers(&mut stream) else { break };
                let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
                if record.send((head, body)).is_err() {
                    break;
                }
                match replies.next() {
                    Some(Json(status, body)) => write_json(&mut stream, status, &body),
                    Some(Raw(response)) => {
                        let _ = stream.write_all(response.as_bytes());
                    }
                    None => write_json(&mut stream, 500, &json!({})),
                }
            }
        });
        Self { port: address.port(), origin: format!("http://{address}"), requests }
    }

    fn request(&self, method_path: &str, provider: &str) -> Value {
        let (head, body) = self.requests.try_recv().expect("missing request");
        assert_eq!(head.lines().next().unwrap(), format!("{method_path} HTTP/1.1"));
        let header = |name: &str| {
            head.lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
        };
        if provider == "anthropic" {
            assert!(header("x-api-key").is_none());
            assert_eq!(header("anthropic-version"), Some(ANTHROPIC_VERSION));
            assert!(header("authorization").is_none());
        } else {
            assert!(header("authorization").is_none());
            assert!(header("x-api-key").is_none());
            assert!(header("anthropic-version").is_none());
        }
        assert_hidden(&body);
        body
    }

    fn keyless_request(&self, method_path: &str) {
        let (head, _) = self.requests.try_recv().expect("missing request");
        assert_eq!(head.lines().next().unwrap(), format!("{method_path} HTTP/1.1"));
        let lower = head.to_ascii_lowercase();
        assert!(!lower.contains("authorization:") && !lower.contains("x-api-key:") && !head.contains(KEY));
    }

    fn assert_no_requests(&self) {
        assert!(matches!(self.requests.try_recv(), Err(mpsc::TryRecvError::Empty)));
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        // An empty connection ends the accept loop.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn assert_hidden(value: &impl Serialize) {
    assert!(!serde_json::to_string(value).unwrap().contains(KEY));
}

#[test]
fn local_model_lists_ignore_even_matching_keys_and_clean_ids() {
    for (provider, path, expected) in [
        ("openai", "/v1/chat/completions/", "GET /v1/models"),
        ("anthropic", "/anthropic/v1/messages", "GET /anthropic/v1/models?limit=1000"),
    ] {
        let server = Provider::start(vec![Json(
            200,
            json!({"data": [
                {"id": "Beta"}, {"id": " models/alpha ", "display_name": "Alpha", "owned_by": "team"},
                {"id": "alpha"}, {"id": "models/"}, {"id": " "}, {"id": "bad\nid"},
                {"id": "x".repeat(201)}, {"id": null}
            ]}),
        )]);
        let (_root, ctx) = fixture("openai", 9, "readOnly");
        save_key(&ctx.state.data_dir, "openai", &server.origin, KEY).unwrap();
        let base = format!("{}{path}", server.origin);
        let list = block_on(list_models(&ctx.state, provider, &base)).unwrap();
        assert_hidden(&list);
        assert_eq!(
            serde_json::to_value(list).unwrap(),
            json!({
                "endpoint": server.origin,
                "models": [
                    {"id": "alpha", "name": "Alpha", "ownedBy": "team"},
                    {"id": "Beta", "name": null, "ownedBy": null}
                ]
            })
        );
        assert!(server.request(expected, provider).is_null());
        server.assert_no_requests();
    }
}

#[test]
fn model_lists_accept_alternate_shapes_and_cap_results() {
    let many: Vec<_> = (0..1001).rev().map(|n| json!({"id": format!("id-{n:04}")})).collect();
    let server = Provider::start(vec![
        Json(200, json!({"models": [{"id": "one"}, {"name": "models/two"}]})),
        Json(200, Value::Array(many)),
    ]);
    let (_root, ctx) = fixture("openai", 9, "readOnly");
    let list = block_on(list_models(&ctx.state, "openai", &server.origin)).unwrap();
    assert_eq!(list.models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["one", "two"]);
    let list = block_on(list_models(&ctx.state, "openai", &server.origin)).unwrap();
    assert_eq!(list.models.len(), 1000);
    assert_eq!(list.models[0].id, "id-0000");
    assert_eq!(list.models[999].id, "id-0999");
}

#[test]
fn connection_validation_and_changed_origin_send_nothing() {
    let saved = Provider::start(vec![]);
    let other = Provider::start(vec![]);
    let (_root, ctx) = fixture("openai", saved.port, "readOnly");
    let state = &ctx.state;
    let early_stop = |base: &str, model: &str, endpoint: &str, kind: &str| {
        let report = block_on(test_connection(state, "openai", base, model)).unwrap();
        assert_hidden(&report);
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({
                "ok": false, "endpoint": endpoint, "model": model.trim(), "answeredModel": null,
                "latencyMs": null, "listed": null, "tools": false,
                "reachable":null,"fieldAccepted":null,"signalObserved":false,"toolResultSubmitted":false,"toolExchangeVerified":false,"baselineAccepted":null,
                "failure": {"kind": kind, "status": null, "message": ""}
            })
        );
    };
    let invalid = format!("{}?query=bad", saved.origin);
    assert!(block_on(test_connection(state, "openai", &invalid, "demo")).is_err());
    early_stop(&saved.origin, "  ", &saved.origin, "modelMissing");
    assert!(block_on(test_connection(state, "openai", "https://example.invalid/v1", "demo")).is_err());
    assert!(block_on(list_models(state, "unknown", &saved.origin)).is_err());
    assert!(block_on(test_connection(state, "unknown", &saved.origin, "demo")).is_err());
    save_key(&state.data_dir, "openai", &saved.origin, KEY).unwrap();
    assert!(block_on(test_connection(state, "openai", "https://example.invalid/v1", "demo")).is_err());
    // A service on this computer at another port is asked without the saved key,
    // as a chat turn would be.
    let error = block_on(list_models(state, "openai", &other.origin)).unwrap_err();
    assert_hidden(&error);
    assert_eq!(error.params["kind"], "server");
    other.keyless_request("GET /models");
    let report = block_on(test_connection(state, "openai", &other.origin, "demo")).unwrap();
    assert_hidden(&report);
    assert_eq!(report.failure.unwrap().kind, "server");
    other.keyless_request("GET /models");
    other.keyless_request("POST /chat/completions");
    crate::secrets::save_service_secret(&state.data_dir, ASSISTANT_SECRET_KEY, KEY).unwrap();
    let error = block_on(list_models(state, "openai", &saved.origin)).unwrap_err();
    assert_hidden(&error);
    assert_eq!(error.params["kind"], "server");
    saved.keyless_request("GET /models");
    saved.assert_no_requests();
    other.assert_no_requests();
}

#[test]
fn list_denials_stop_before_chat_and_hide_the_key() {
    for (status, kind) in [(401, "unauthorized"), (403, "forbidden"), (402, "balance")] {
        let body = json!({"error": {"message": "Refused fixture"}});
        let server = Provider::start(vec![Json(status, body.clone()), Json(status, body)]);
        let (_root, ctx) = fixture("openai", 9, "readOnly");
        save_key(&ctx.state.data_dir, "openai", &server.origin, KEY).unwrap();
        let error = block_on(list_models(&ctx.state, "openai", &server.origin)).unwrap_err();
        assert_hidden(&error);
        assert_eq!(error.code, "assistant.providerError");
        assert_eq!(error.params["kind"], kind);
        assert_eq!(error.params["status"], status);
        assert!(error.detail.is_none());
        let report = block_on(test_connection(&ctx.state, "openai", &server.origin, "demo")).unwrap();
        assert_hidden(&report);
        assert!(!report.ok && !report.tools && report.listed.is_none() && report.latency_ms.is_none());
        let failure = report.failure.unwrap();
        assert_eq!(failure.kind, kind);
        assert_eq!(failure.status, Some(status));
        server.request("GET /models", "openai");
        server.request("GET /models", "openai");
        server.assert_no_requests();
    }
}

#[test]
fn connection_checks_send_one_tool_and_report_the_answering_model() {
    for (provider, listed, get, post, reply) in [
        (
            "openai",
            true,
            "GET /v1/models",
            "POST /v1/chat/completions",
            json!({"choices": [{"message": {"content": "OK"}}], "model": "answered"}),
        ),
        (
            "anthropic",
            false,
            "GET /v1/models?limit=1000",
            "POST /v1/messages",
            json!({"content": [{"type": "tool_use", "name": "connection_check", "id": "check", "input": {}}], "model": "answered"}),
        ),
    ] {
        let id = if listed { "models/demo" } else { "other" };
        let mut responses=vec![Json(200,json!({"data":[{"id":id}]})),Json(200,reply)];
        if provider=="anthropic" {responses.push(Json(200,json!({"content":[{"type":"text","text":"OK"}]})));}
        let server=Provider::start(responses);
        let (_root, ctx) = fixture("openai", 9, "readOnly");
        save_key(&ctx.state.data_dir, provider, &server.origin, KEY).unwrap();
        let base = format!("{}/v1", server.origin);
        let report = block_on(test_connection(&ctx.state, provider, &base, " demo ")).unwrap();
        assert_hidden(&report);
        let elapsed = report.latency_ms.unwrap();
        assert_eq!(
            serde_json::to_value(report).unwrap(),
            json!({
                "ok": true, "endpoint": server.origin, "model": "demo", "answeredModel": "answered",
                "latencyMs": elapsed, "listed": listed, "tools": true, "failure": null,
                "reachable":true,"fieldAccepted":null,"signalObserved":false,"toolResultSubmitted":provider=="anthropic","toolExchangeVerified":provider=="anthropic","baselineAccepted":null
            })
        );
        server.request(get, provider);
        let body = server.request(post, provider);
        if provider=="anthropic" {
            let follow=server.request(post,provider);
            assert_eq!(follow["messages"][2]["content"][0]["tool_use_id"],"check");
            assert_eq!(follow["tools"],body["tools"]);
        }
        server.assert_no_requests();
        assert_eq!(body["model"], "demo");
        let messages = body["messages"].as_array().unwrap();
        let users: Vec<_> = messages.iter().filter(|m| m["role"] == "user").collect();
        assert_eq!(users.len(), 1);
        assert!(users[0]["content"].as_str().unwrap().contains("connection_check"));
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        let tool = &body["tools"][0];
        let (spec, schema) = if provider == "anthropic" {
            (tool, &tool["input_schema"])
        } else {
            (&tool["function"], &tool["function"]["parameters"])
        };
        assert_eq!(spec["name"], "connection_check");
        assert_eq!(spec["description"].as_str().unwrap().lines().count(), 1);
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"], json!({}));
    }
}

#[test]
fn connection_checks_allow_missing_lists_and_truncated_replies_with_text() {
    let server = Provider::start(vec![
        Json(404, json!({"error": "Not Found"})),
        Json(200, json!({"choices": [{"message": {"content":"partial"}, "finish_reason": "length"}]})),
        Json(200, json!({"data": [{"id": KEY}, {"id": "safe", "display_name": KEY, "owned_by": KEY}]})),
    ]);
    let (_root, ctx) = fixture("openai", 9, "readOnly");
    save_key(&ctx.state.data_dir, "openai", &server.origin, KEY).unwrap();
    let report = block_on(test_connection(&ctx.state, "openai", &server.origin, "demo")).unwrap();
    assert_hidden(&report);
    assert!(report.ok && report.tools && report.listed.is_none() && report.failure.is_none());
    let list = crate::assistant::connection::parse_models(&json!({"data":[{"id":KEY},{"id":"safe","display_name":KEY}]}), Some(KEY)).unwrap();
    assert_hidden(&list);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "safe");
}

#[test]
fn connection_checks_classify_chat_failures_and_hide_the_key() {
    for (status, kind, reply) in [
        (400, "model", Json(400, json!({"error": {"message": "Model Not Exist"}}))),
        (402, "balance", Json(402, json!({"error": "Insufficient Balance"}))),
        (
            400,
            "tools",
            Json(400, json!({"message": format!("This model does not support tools fixture {}", "很".repeat(300))})),
        ),
        (200, "invalidResponse", Json(200, json!({}))),
        (
            200,
            "address",
            Raw(format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<html>{KEY}</html>")),
        ),
    ] {
        let server = Provider::start(vec![Json(200, json!([])), reply]);
        let (_root, ctx) = fixture("openai", 9, "readOnly");
        save_key(&ctx.state.data_dir, "openai", &server.origin, KEY).unwrap();
        let report = block_on(test_connection(&ctx.state, "openai", &server.origin, "demo")).unwrap();
        assert_hidden(&report);
        assert!(!report.ok && !report.tools && report.latency_ms.is_some());
        assert_eq!(report.listed, Some(false));
        let failure = report.failure.unwrap();
        assert_eq!(failure.kind, kind);
        assert_eq!(failure.status, Some(status));
        assert!(failure.message.chars().count() <= 240);
        if kind == "model" {
            assert!(failure.message.is_empty());
        }
    }
}

#[test]
fn chunked_model_lists_and_chat_share_the_four_mib_cap() {
    // A chunk of trailing spaces takes valid JSON over the cap.
    let oversized = |json: &str| {
        Raw(format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
         {:x}\r\n{json}\r\n400000\r\n{}\r\n0\r\n\r\n",
            json.len(),
            " ".repeat(4 * 1024 * 1024)
        ))
    };
    let server = Provider::start(vec![
        oversized("[]"),
        Json(200, json!([])),
        oversized(r#"{"choices":[{"message":{"content":"OK"}}]}"#),
    ]);
    let (_root, ctx) = fixture("openai", 9, "readOnly");
    let error = block_on(list_models(&ctx.state, "openai", &server.origin)).unwrap_err();
    assert_eq!(error.code, "assistant.providerError");
    let report = block_on(test_connection(&ctx.state, "openai", &server.origin, "demo")).unwrap();
    assert_eq!(report.listed, Some(false));
    assert!(!report.ok && report.failure.is_some());
}

#[test]
fn provider_redirects_are_never_followed() {
    let other = Provider::start(vec![]);
    let redirect = format!(
        "HTTP/1.1 302 Found\r\nLocation: {}/elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        other.origin
    );
    let server = Provider::start(vec![Raw(redirect.clone()), Raw(redirect)]);
    let (_root, ctx) = fixture("openai", 9, "readOnly");
    save_key(&ctx.state.data_dir, "anthropic", &server.origin, KEY).unwrap();
    let report = block_on(test_connection(&ctx.state, "anthropic", &server.origin, "demo")).unwrap();
    assert_hidden(&report);
    assert!(!report.ok && report.listed.is_none());
    assert_eq!(report.failure.unwrap().status, Some(302));
    server.request("GET /v1/models?limit=1000", "anthropic");
    server.request("POST /v1/messages", "anthropic");
    server.assert_no_requests();
    other.assert_no_requests();
}

#[test]
fn chat_errors_extract_the_provider_message_and_mask_the_key() {
    let server = Provider::start(vec![Json(
        400,
        json!({
            "error": {"message": format!("Model Not Exist (request_id: fixture)"), "type": "invalid_request_error"}
        }),
    )]);
    let (_root, ctx) = fixture("openai", server.port, "readOnly");
    save_key(&ctx.state.data_dir, "openai", &server.origin, KEY).unwrap();
    let error = block_on(run_turn(&ctx, user_turn("Hello"))).unwrap_err();
    assert_hidden(&error);
    assert!(!error.contains("request_id"));
    assert!(!error.contains("invalid_request_error"));
    let mapped = crate::errors::expected(error);
    assert_hidden(&mapped);
    assert_eq!(mapped.params["kind"], "model");
    assert_eq!(mapped.params["status"], 400);
    assert!(mapped.detail.is_none());
}

#[test]
fn successful_chat_masks_an_echoed_key_without_shortening_the_reply() {
    let text = "Hello ".repeat(80);
    let body = json!({"choices":[{"message":{"content":format!("{text}{KEY}")}}]});
    let (_root,ctx)=fixture("openai",9,"readOnly");
    let snapshot=crate::assistant::profiles::default_snapshot(&ctx.state).unwrap();
    let envelope=crate::assistant::replay::capture(&snapshot.profile,&body,Some(KEY)).unwrap();
    let body=envelope.body();
    assert_hidden(&body);
    assert!(parse_openai_response(&body).unwrap().text.starts_with(&text));
}

#[test]
fn a_plain_answer_to_the_probe_never_dispatches_a_launcher_action() {
    let server = Provider::start(vec![
        Json(200, json!({"data":[]})),
        Json(200, json!({"choices":[{"message":{"content":"OK"}}]})),
    ]);
    let (_root, ctx) = fixture("openai", server.port, "fullAccess");
    let report = block_on(test_connection(&ctx.state, "openai", &server.origin, "demo")).unwrap();
    assert!(report.ok && report.tools);
    server.keyless_request("GET /models");
    let (_, body) = server.requests.try_recv().unwrap();
    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    assert_eq!(body["tools"][0]["function"]["name"], "connection_check");
    server.assert_no_requests();
}

#[test]
fn error_envelopes_never_publish_private_material() {
    for status in [200,400,422,500] {
        let secret = "private-reasoning-sentinel";
        let server=Provider::start(vec![Json(200,json!([])),Json(status,json!({"error":{"message":secret}}))]);
        let (_root,ctx)=fixture("openai",server.port,"readOnly");
        let report=block_on(test_connection(&ctx.state,"openai",&server.origin,"model")).unwrap();
        assert!(!report.ok);
        assert!(!serde_json::to_string(&report).unwrap().contains(secret));
    }
}

#[test]
fn signal_and_verified_exchange_are_independent() {
    for (name,verified) in [("connection_check",true),("update_instance_notes",false)] {
        let message=json!({"role":"assistant","content":null,"reasoning_content":"private",
            "tool_calls":[{"id":"probe","type":"function","function":{"name":name,"arguments":"{}"}}]});
        let server=Provider::start(vec![Json(200,json!([])),Json(200,json!({"choices":[{"message":message}]})),
            Json(200,json!({"choices":[{"message":{"content":"OK"}}]}))]);
        let (_root,ctx)=fixture("openai",server.port,"fullAccess");
        let report=block_on(test_connection(&ctx.state,"openai",&server.origin,"demo")).unwrap();
        assert!(report.reachable == Some(true) && report.signal_observed);
        assert_eq!(report.tool_exchange_verified, verified);
        assert_eq!(report.ok, verified);
        assert_eq!(report.failure.is_some(), !verified);
        assert!(report.field_accepted.is_none());
        assert!(!serde_json::to_string(&report).unwrap().contains("private"));
        server.keyless_request("GET /models");
        server.keyless_request("POST /chat/completions");
        if verified {
            let follow=server.request("POST /chat/completions","openai");
            assert_eq!(follow["messages"][2],message);
            assert_eq!(follow["messages"][3]["tool_call_id"],"probe");
        }
        server.assert_no_requests();
    }
}

#[test]
fn only_an_explicit_initial_rejection_spends_a_baseline_request() {
    use crate::{assistant::controls, models::assistant::Effort};
    for (status,reason,retry) in [
        (400,"Unsupported parameter: reasoning_effort",true),
        (422,"Invalid reasoning_effort: high",true),
        (400,"Bad request",false),
        (400,"Missing required reasoning_content in messages",false),
        (422,"Context length exceeded",false),
        (401,"Invalid reasoning_effort: high",false),
        (403,"Invalid reasoning_effort: high",false),
        (429,"Invalid reasoning_effort: high",false),
        (500,"Invalid reasoning_effort: high",false),
    ] {
        let server=Provider::start(vec![
            Json(200,json!([])),
            Json(status,json!({"error":{"message":reason}})),
            Json(200,json!({"choices":[{"message":{"content":"OK"}}]})),
        ]);
        let (_root,ctx)=fixture("openai",server.port,"readOnly");
        let mut target=profiles::default_snapshot(&ctx.state).unwrap();
        target.profile.thinking=Effort::High;
        // An unverified local profile cannot send a control through the real command.
        assert!(block_on(connection::test_connection(&ctx.state,&target)).is_err());
        server.assert_no_requests();
        // Exercise only the transport against a synthetic server with a known patch.
        let report=block_on(connection::probe(&ctx.state,&target,json!({"reasoning_effort":"high"}))).unwrap();
        assert!(!report.ok && report.reachable == Some(true));
        assert_eq!(report.field_accepted,retry.then_some(false));
        assert_eq!(report.baseline_accepted,retry.then_some(true));
        server.keyless_request("GET /v1/models");
        let first=server.request("POST /v1/chat/completions","openai");
        assert_eq!(first["reasoning_effort"],"high");
        if retry {
            let next=server.request("POST /v1/chat/completions","openai");
            assert!(next.get("reasoning_effort").is_none());
        }
        server.assert_no_requests();
        assert_eq!(controls::was_rejected(&target),retry);
    }
}

#[test]
fn accepted_control_can_have_no_observable_effect() {
    let server=Provider::start(vec![Json(200,json!([])),Json(200,json!({"choices":[{"message":{"content":"OK"}}]}))]);
    let (_root,ctx)=fixture("openai",server.port,"readOnly");
    let mut target=profiles::default_snapshot(&ctx.state).unwrap();
    target.profile.thinking=crate::models::assistant::Effort::High;
    let report=block_on(connection::probe(&ctx.state,&target,json!({"reasoning_effort":"high"}))).unwrap();
    assert_eq!(report.field_accepted,Some(true));
    assert!(report.ok && report.reachable == Some(true) && !report.signal_observed && !report.tool_exchange_verified);
}

#[test]
fn failed_tool_followups_never_report_connection_success() {
    let call = super::run_turn_tests::openai_calls(&[("probe", "connection_check", json!({}))]);
    for (status, body) in [
        (400, json!({"error":{"message":"bad request"}})),
        (200, json!({"choices":[{"message":{"content":"  "}}]})),
        (200, json!({"choices":[{"message":{"content":"cut"},"finish_reason":"length"}]})),
        (200, json!({})),
        (200, call.clone()),
    ] {
        let server = Provider::start(vec![Json(200, json!([])), Json(200, call.clone()), Json(status, body)]);
        let (_root, ctx) = fixture("openai", server.port, "readOnly");
        let report = block_on(test_connection(&ctx.state, "openai", &server.origin, "demo")).unwrap();
        assert!(report.reachable == Some(true) && report.tools && report.tool_result_submitted);
        assert!(!report.ok && !report.tool_exchange_verified);
        assert_eq!(report.failure.unwrap().status, Some(status));
        server.keyless_request("GET /models");
        server.keyless_request("POST /chat/completions");
        server.keyless_request("POST /chat/completions");
        server.assert_no_requests();
    }
}

#[test]
fn empty_probe_replies_are_never_successful() {
    for (style, body) in [
        ("openai", json!({"choices":[{"message":{"content":"  "}}]})),
        ("openai", json!({"choices":[{"message":{},"finish_reason":"length"}]})),
        ("anthropic", json!({"content":[]})),
        ("anthropic", json!({"content":[{"type":"text","text":" "}],"stop_reason":"max_tokens"})),
    ] {
        let server = Provider::start(vec![Json(200, json!([])), Json(200, body)]);
        let (_root, ctx) = fixture(style, server.port, "readOnly");
        let report = block_on(test_connection(&ctx.state, style, &server.origin, "demo")).unwrap();
        assert!(report.reachable == Some(true) && !report.ok && !report.tool_exchange_verified);
        assert_eq!(report.failure.unwrap().kind, "invalidResponse");
    }
}

#[test]
fn auto_baseline_rejects_invalid_calls_and_never_verifies_an_exchange() {
    let valid = super::run_turn_tests::openai_calls(&[("probe", "connection_check", json!({}))]);
    let mut malformed = valid.clone();
    malformed["choices"][0]["message"]["tool_calls"][0]["function"]["arguments"] = json!("{");
    for (reply, accepted) in [(malformed, false), (valid, true)] {
        let server = Provider::start(vec![
            Json(200, json!([])),
            Json(400, json!({"error":{"message":"Unsupported parameter: reasoning_effort"}})),
            Json(200, reply),
        ]);
        let (_root, ctx) = fixture("openai", server.port, "readOnly");
        let mut target = profiles::default_snapshot(&ctx.state).unwrap();
        target.profile.thinking = crate::models::assistant::Effort::High;
        let report = block_on(connection::probe(&ctx.state, &target, json!({"reasoning_effort":"high"}))).unwrap();
        assert_eq!(report.baseline_accepted, Some(accepted));
        assert!(!report.tool_result_submitted && !report.tool_exchange_verified);
    }
}

#[test]
fn openrouter_text_probes_require_an_upstream_including_on_auto() {
    for baseline in [false, true] {
        for identified in [false, true] {
            let mut body = super::run_turn_tests::openai_text("OK");
            if identified {
                body["provider"] = json!("example");
            }
            let mut replies = vec![Json(200, json!([]))];
            if baseline {
                replies.push(Json(400, json!({"error":{"message":"Unsupported parameter: reasoning_effort"}})));
            }
            replies.push(Json(200, body));
            let server = Provider::start(replies);
            let (_root, ctx) = fixture("openai", server.port, "readOnly");
            let mut target = profiles::default_snapshot(&ctx.state).unwrap();
            target.profile.route = crate::models::assistant::Route::Preset {
                preset_id: "openrouter".into(), plan: false, style: "openai".into(), base_url: server.origin.clone(),
            };
            target.profile.thinking = crate::models::assistant::Effort::High;
            let report = block_on(connection::probe(&ctx.state, &target, json!({"reasoning_effort":"high"}))).unwrap();
            assert_eq!(report.ok, identified && !baseline);
            assert_eq!(report.baseline_accepted, baseline.then_some(identified));
        }
    }
}

#[test]
fn empty_baseline_does_not_confirm_automatic_mode() {
    let server = Provider::start(vec![
        Json(200, json!([])),
        Json(400, json!({"error":{"message":"Unsupported parameter: reasoning_effort"}})),
        Json(200, json!({"choices":[{"message":{"content":""}}]})),
    ]);
    let (_root, ctx) = fixture("openai", server.port, "readOnly");
    let mut target = profiles::default_snapshot(&ctx.state).unwrap();
    target.profile.thinking = crate::models::assistant::Effort::High;
    let report = block_on(connection::probe(&ctx.state, &target, json!({"reasoning_effort":"high"}))).unwrap();
    assert_eq!(report.baseline_accepted, Some(false));
}
