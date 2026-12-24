//! Provider discovery and a bounded probe. Never dispatch launcher tools here.

use crate::{
    assistant::{AssistantConnectionReport, AssistantFailure, AssistantModelInfo, AssistantModelList, controls, llm, profiles::Snapshot, replay, tools::{ToolSpec, ToolTier}},
    errors::{AppResult, assistant::{ASSISTANT_API_KEY_REQUIRED, ASSISTANT_API_KEY_UNCONFIRMED, ASSISTANT_PROVIDER_ERROR}, expected},
    models::assistant::Effort, state::LauncherState,
};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::{collections::HashSet, time::{Duration, Instant}};

impl AssistantFailure {
    pub(super) fn provider(status: Option<u16>, message: String) -> Self {
        Self {
            kind: crate::errors::assistant::classify_failure(status, &message).into(),
            status,
            message: String::new(),
        }
    }

    pub(super) fn chat_error(&self) -> String {
        match self.status {
            Some(status) => format!(
                "{ASSISTANT_PROVIDER_ERROR}: HTTP {status} — category={}",
                self.kind
            ),
            None => format!("{ASSISTANT_PROVIDER_ERROR}: category={}", self.kind),
        }
    }
}

impl AssistantConnectionReport {
    fn failed(mut self, mut failure: AssistantFailure) -> Self {
        self.ok = false;
        if failure.status.is_some() {
            self.reachable = Some(true);
        }
        if failure
            .status
            .is_none_or(|status| (200..300).contains(&status))
        {
            failure.message.clear();
        }
        self.failure = Some(failure);
        self
    }

    fn stopped(self, kind: &str) -> Self {
        self.failed(AssistantFailure {
            kind: kind.into(),
            status: None,
            message: String::new(),
        })
    }

    fn key_error(self, error: String) -> AppResult<Self> {
        match error.as_str() {
            ASSISTANT_API_KEY_REQUIRED => Ok(self.stopped("keyMissing")),
            ASSISTANT_API_KEY_UNCONFIRMED => Ok(self.stopped("keyUnconfirmed")),
            _ => Err(expected(error)),
        }
    }
}

fn connection_key(
    state: &LauncherState,
    snapshot: &Snapshot,
    url: &Url,
) -> Result<Option<String>, String> {
    let key = snapshot.key_for(state, url)?;
    if let Some(key) = &key {
        crate::redaction::register_secret(key);
    }
    Ok(key)
}

pub(super) fn parse_models(body: &Value, key: Option<&str>) -> Option<Vec<AssistantModelInfo>> {
    let entries = body
        .as_array()
        .or_else(|| body.get("data")?.as_array())
        .or_else(|| body.get("models")?.as_array())?;
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for entry in entries {
        let Some(id) = entry["id"]
            .as_str()
            .or_else(|| entry["name"].as_str())
            .or_else(|| entry.as_str())
        else {
            continue;
        };
        if id.chars().any(char::is_control) {
            continue;
        }
        let id = id.trim();
        let id = id.strip_prefix("models/").unwrap_or(id).trim();
        if !id.is_empty() && id.chars().count() <= 200 && seen.insert(id) {
            ids.push((id, entry));
        }
    }
    ids.sort_by_cached_key(|(id, _)| id.to_lowercase());
    let mut models = Vec::new();
    for (id, entry) in ids {
        let cleaned = llm::sanitize_error(id, key);
        // A masked identifier cannot be used as a model name.
        if cleaned != id {
            continue;
        }
        let field = |name: &str| {
            entry[name]
                .as_str()
                .map(|value| llm::sanitize_error(value, key))
        };
        models.push(AssistantModelInfo {
            id: cleaned,
            name: field("display_name"),
            owned_by: field("owned_by"),
        });
        if models.len() == 1000 {
            break;
        }
    }
    Some(models)
}

async fn fetch_models(
    client: &Client,
    provider: &str,
    url: Url,
    key: Option<&str>,
) -> Result<AssistantModelList, AssistantFailure> {
    let endpoint = url.origin().ascii_serialization();
    let request = client.get(url).timeout(Duration::from_secs(20));
    let (status, body) = llm::send_json(request, provider, key, None).await?;
    let models = parse_models(&body, key)
        .ok_or_else(|| AssistantFailure::provider(Some(status), "Missing model list".into()))?;
    Ok(AssistantModelList { endpoint, models })
}

pub(super) async fn list_models(
    state: &LauncherState,
    snapshot: &Snapshot,
) -> AppResult<AssistantModelList> {
    let provider = snapshot.profile.route.style();
    let base_url = snapshot.profile.route.base_url();
    let base = crate::models::assistant::effective_base_url(provider, base_url);
    let url = llm::resolve_models_url(provider, &base)?;
    let key = connection_key(state, snapshot, &url)?;
    let client =
        llm::build_http_client(&state.data_dir, &state.snapshot()?.config).map_err(|_| {
            expected(format!(
                "{ASSISTANT_PROVIDER_ERROR}: network client setup failed"
            ))
        })?;
    let list = fetch_models(&client, provider, url, key.as_deref()).await;
    snapshot.check(state).map_err(expected)?;
    list.map_err(|failure| expected(failure.chat_error()))
}

pub(super) async fn test_connection(
    state: &LauncherState,
    snapshot: &Snapshot,
) -> AppResult<AssistantConnectionReport> {
    let patch = controls::patch(snapshot, true).map_err(expected)?;
    probe(state, snapshot, patch).await
}

pub(super) async fn probe(
    state: &LauncherState,
    snapshot: &Snapshot,
    patch: Value,
) -> AppResult<AssistantConnectionReport> {
    let provider = snapshot.profile.route.style();
    let base_url = snapshot.profile.route.base_url();
    let model = &snapshot.profile.model;
    let mut report = AssistantConnectionReport {
        ok: false,
        reachable: None,
        field_accepted: None,
        signal_observed: false,
        tool_result_submitted: false,
        tool_exchange_verified: false,
        baseline_accepted: None,
        endpoint: String::new(),
        model: model.trim().into(),
        answered_model: None,
        latency_ms: None,
        listed: None,
        tools: false,
        failure: None,
    };
    let base = crate::models::assistant::effective_base_url(provider, base_url);
    let Ok(url) = llm::resolve_endpoint_url(provider, &base) else {
        return Ok(report.stopped("address"));
    };
    report.endpoint = url.origin().ascii_serialization();
    if report.model.is_empty() {
        return Ok(report.stopped("modelMissing"));
    }
    let Ok(models_url) = llm::resolve_models_url(provider, &base) else {
        return Ok(report.stopped("address"));
    };
    let key = match connection_key(state, snapshot, &models_url) {
        Ok(key) => key,
        Err(error) => return report.key_error(error),
    };
    let Ok(client) = llm::build_http_client(&state.data_dir, &state.snapshot()?.config) else {
        return Ok(report.stopped("network"));
    };
    let list = fetch_models(&client, provider, models_url, key.as_deref()).await;
    snapshot.check(state).map_err(expected)?;
    report.reachable = Some(list.as_ref().map_or_else(|e| e.status.is_some(), |_| true));
    match list {
        Ok(list) => report.listed = Some(list.models.iter().any(|item| item.id == report.model)),
        Err(failure)
            if matches!(
                failure.kind.as_str(),
                "unauthorized" | "forbidden" | "balance"
            ) =>
        {
            return Ok(report.failed(failure));
        }
        Err(_) => {}
    }

    // Settings can change while the GET is in flight. Check the POST destination again.
    let key = match connection_key(state, snapshot, &url) {
        Ok(key) => key,
        Err(error) => return report.key_error(error),
    };
    let profile = &snapshot.profile;
    let supports_tools = controls::supports_tools(profile);
    let prompt = if supports_tools {
        "Call connection_check once with no arguments. After the result, reply OK."
    } else {
        "Reply OK."
    };
    let mut messages = vec![json!({"role":"user","content":prompt})];
    let tools = if supports_tools {
        vec![ToolSpec {
            name: "connection_check",
            description: "Check that the assistant connection works.",
            tier: ToolTier::ReadOnly,
            input_schema: json!({"type":"object","properties":{}}),
        }]
    } else {
        Vec::new()
    };
    // A baseline can verify only the first reply. Apply the same checks
    // before accepting text or submitting the inert tool result.
    let validate_first = |body: &Value, key: Option<&str>, turn: &llm::ProviderTurn| {
        match turn.tool_calls.as_slice() {
            [] => {}
            [call] if supports_tools
                && call.name == "connection_check"
                && call.args_error.is_none()
                && call.arguments == json!({}) => {}
            _ => return Err(()),
        }
        replay::upstream(profile, body, None, key).map_err(|_| ())
    };
    let start = Instant::now();
    let post = |messages: &[Value], pin: Option<&str>, patch: &Value| {
        llm::chat_request(&client, profile, &url, messages, &tools, pin, patch, false)
            .timeout(Duration::from_secs(60))
    };
    let first = llm::send_json(
        post(&messages, None, &patch),
        provider,
        key.as_deref(),
        Some((snapshot, &patch)),
    )
    .await;
    snapshot.check(state).map_err(expected)?;
    report.latency_ms = Some(start.elapsed().as_millis() as u64);
    let (status, body) = match first {
        Ok(value) => value,
        Err(failure) if failure.kind == "unsupportedEffort" => {
            report.field_accepted = Some(false);
            // Only this explicit settings test can spend the second request
            // on a baseline. A baseline success does not validate the choice.
            if controls::resolve_controls(profile, Effort::Auto).is_ok() {
                let key = connection_key(state, snapshot, &url).map_err(expected)?;
                let baseline = llm::send_json(
                    post(&messages, None, &json!({})),
                    provider,
                    key.as_deref(),
                    None,
                )
                .await;
                snapshot.check(state).map_err(expected)?;
                report.baseline_accepted = Some(baseline.is_ok_and(|(_, body)| {
                    replay::capture(profile, &body, key.as_deref())
                        .and_then(|envelope| llm::parse_chat_response(provider, envelope.body()))
                        .is_ok_and(|turn| validate_first(&body, key.as_deref(), &turn).is_ok())
                }));
            }
            return Ok(report.failed(failure));
        }
        Err(failure) => return Ok(report.failed(failure)),
    };
    report.reachable = Some(true);
    let invalid = || AssistantFailure::provider(Some(status), "invalid response".into());
    let Ok(envelope) = replay::capture(profile, &body, key.as_deref()) else {
        return Ok(report.failed(invalid()));
    };
    let parsed = llm::parse_chat_response(provider, envelope.body());
    let (assistant, reasoning) = envelope.into_parts();
    report.signal_observed = reasoning.signal();
    let Ok(turn) = parsed else {
        return Ok(report.failed(invalid()));
    };
    let Ok(pin) = validate_first(&body, key.as_deref(), &turn) else {
        return Ok(report.failed(invalid()));
    };
    report.field_accepted = (profile.thinking != Effort::Auto).then_some(true);
    report.answered_model = body["model"]
        .as_str()
        .filter(|s| s.len() <= 200 && !s.chars().any(char::is_control))
        .map(|name| llm::sanitize_error(name, key.as_deref()));
    report.tools = supports_tools;
    // A text answer is usable without verifying an exchange. A provider
    // that asks for a result must also accept it and finish the exchange.
    let Some(call) = turn.tool_calls.first() else {
        report.ok = true;
        return Ok(report);
    };
    messages.push(assistant);
    llm::append_tool_results(
        provider,
        &mut messages,
        &mut [llm::CompletedToolResult {
            id: call.id.clone(),
            name: call.name.clone(),
            output_json: json!({"ok":true}).to_string(),
            is_error: false,
        }],
    );
    let key = connection_key(state, snapshot, &url).map_err(expected)?;
    report.tool_result_submitted = true;
    let second = llm::send_json(
        post(&messages, pin.as_deref(), &patch),
        provider,
        key.as_deref(),
        None,
    )
    .await;
    snapshot.check(state).map_err(expected)?;
    let (status, body) = match second {
        Ok(value) => value,
        Err(failure) => return Ok(report.failed(failure)),
    };
    let invalid = || AssistantFailure::provider(Some(status), "invalid response".into());
    let Ok(envelope) = replay::capture(profile, &body, key.as_deref()) else {
        return Ok(report.failed(invalid()));
    };
    let parsed = llm::parse_chat_response(provider, envelope.body());
    report.signal_observed |= envelope.into_parts().1.signal();
    if replay::upstream(profile, &body, pin.as_deref(), key.as_deref()).is_err()
        || !parsed.is_ok_and(|turn| turn.tool_calls.is_empty() && !turn.truncated)
    {
        return Ok(report.failed(invalid()));
    }
    report.ok = true;
    report.tool_exchange_verified = true;
    Ok(report)
}
