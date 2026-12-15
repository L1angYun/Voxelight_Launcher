//! Provider discovery and a single, non-executing chat check for the settings page.

use super::{
    llm, profiles::Snapshot,
    tools::{ToolSpec, ToolTier},
    AssistantConnectionReport, AssistantFailure, AssistantModelInfo, AssistantModelList,
    ASSISTANT_API_KEY_REQUIRED, ASSISTANT_API_KEY_UNCONFIRMED, ASSISTANT_PROVIDER_ERROR,
};
use crate::{
    errors::{expected, AppResult},
    storage::LauncherState,
};
use reqwest::{Client, Url};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::time::{Duration, Instant};

impl AssistantFailure {
    pub(super) fn provider(status: Option<u16>, message: String) -> Self {
        Self { kind: llm::classify_failure(status, &message).into(), status, message: String::new() }
    }

    pub(super) fn chat_error(&self) -> String {
        match self.status {
            Some(status) => format!("{ASSISTANT_PROVIDER_ERROR}: HTTP {status} — category={}", self.kind),
            None => format!("{ASSISTANT_PROVIDER_ERROR}: category={}", self.kind),
        }
    }
}

impl AssistantConnectionReport {
    fn failed(mut self, mut failure: AssistantFailure) -> Self {
        // Only a provider error body has a provider message. Local diagnostics stay in chat.
        if failure.status.is_none_or(|status| (200..300).contains(&status)) {
            failure.message.clear();
        }
        self.failure = Some(failure);
        self
    }

    fn stopped(self, kind: &str) -> Self {
        self.failed(AssistantFailure { kind: kind.into(), status: None, message: String::new() })
    }

    fn key_error(self, error: String) -> AppResult<Self> {
        match error.as_str() {
            ASSISTANT_API_KEY_REQUIRED => Ok(self.stopped("keyMissing")),
            ASSISTANT_API_KEY_UNCONFIRMED => Ok(self.stopped("keyUnconfirmed")),
            _ => Err(expected(error)),
        }
    }
}

fn connection_key(state: &LauncherState, snapshot: &Snapshot, url: &Url) -> Result<Option<String>, String> {
    let key = snapshot.key_for(state, url)?;
    if let Some(key) = &key {
        crate::processes::register_secret(key);
    }
    Ok(key)
}

pub(super) fn parse_models(body: &Value, key: Option<&str>) -> Option<Vec<AssistantModelInfo>> {
    let entries =
        body.as_array().or_else(|| body.get("data")?.as_array()).or_else(|| body.get("models")?.as_array())?;
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    for entry in entries {
        let Some(id) = entry["id"].as_str().or_else(|| entry["name"].as_str()).or_else(|| entry.as_str()) else {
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
        let field = |name: &str| entry[name].as_str().map(|value| llm::sanitize_error(value, key));
        models.push(AssistantModelInfo { id: cleaned, name: field("display_name"), owned_by: field("owned_by") });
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
    let (status, body) = llm::send_json(request, provider, key).await?;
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
    let base = llm::effective_base_url(provider, base_url);
    let url = llm::resolve_models_url(provider, &base)?;
    let key = connection_key(state, snapshot, &url)?;
    let client = llm::build_http_client(&state.data_dir, &state.snapshot()?.config)
        .map_err(|_| expected(format!("{ASSISTANT_PROVIDER_ERROR}: network client setup failed")))?;
    let list = fetch_models(&client, provider, url, key.as_deref()).await;
    snapshot.check(state).map_err(expected)?;
    list.map_err(|failure| expected(failure.chat_error()))
}

pub(super) async fn test_connection(
    state: &LauncherState,
    snapshot: &Snapshot,
) -> AppResult<AssistantConnectionReport> {
    let provider = snapshot.profile.route.style();
    let base_url = snapshot.profile.route.base_url();
    let model = &snapshot.profile.model;
    let mut report = AssistantConnectionReport {
        ok: false,
        endpoint: String::new(),
        model: model.trim().into(),
        answered_model: None,
        latency_ms: None,
        listed: None,
        tools: false,
        failure: None,
    };
    let base = llm::effective_base_url(provider, base_url);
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
    match fetch_models(&client, provider, models_url, key.as_deref()).await {
        Ok(list) => report.listed = Some(list.models.iter().any(|item| item.id == report.model)),
        Err(failure) if matches!(failure.kind.as_str(), "unauthorized" | "forbidden" | "balance") => {
            return Ok(report.failed(failure));
        }
        Err(_) => {}
    }

    // Settings can change while the GET is in flight. Check the POST destination again.
    let key = match connection_key(state, snapshot, &url) {
        Ok(key) => key,
        Err(error) => return report.key_error(error),
    };
    let messages = [json!({"role": "user", "content": "Reply with the single word OK."})];
    let tools = [ToolSpec {
        name: "connection_check",
        description: "Check that the assistant connection works.",
        tier: ToolTier::ReadOnly,
        input_schema: json!({"type": "object", "properties": {}}),
    }];
    let request = llm::chat_request(&client, provider, &url, &report.model, &messages, &tools, None);
    let start = Instant::now();
    let result = llm::send_json(request, provider, key.as_deref()).await;
    snapshot.check(state).map_err(expected)?;
    report.latency_ms = Some(start.elapsed().as_millis() as u64);
    let (status, body) = match result {
        Ok(response) => response,
        Err(failure) => return Ok(report.failed(failure)),
    };
    if let Err(error) = llm::parse_chat_response(provider, &body) {
        if !matches!(error.as_str(), super::ASSISTANT_EMPTY_REPLY | super::ASSISTANT_REPLY_TRUNCATED) {
            let message = llm::sanitize_error(&error, key.as_deref());
            return Ok(report.failed(AssistantFailure::provider(Some(status), message)));
        }
    }
    report.ok = true;
    report.tools = true;
    report.answered_model = body["model"].as_str().map(|value| llm::sanitize_error(value, key.as_deref()));
    Ok(report)
}
