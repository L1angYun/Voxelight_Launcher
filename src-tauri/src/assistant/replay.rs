//! Provider messages stay private, including the final answer of every turn.
//! The ordinary response carries only metadata. Display text is a separate,
//! bounded projection, never an input to replay or tool dispatch.

use crate::models::assistant::ModelProfile;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashSet;


const INVALID: &str = "assistant.invalidReplay";
const MAX_DISPLAY_BYTES: usize = 32 * 1024;
/// Hard ceiling for one provider reply. The turn loop handles replies above
/// its per-reply limit of 16 by deferring the extra calls to the next reply;
/// one reply's pending calls and completed results fit the continuation cap,
/// and its worst deferred retry chain (32 + 16 results) fits the history cap.
pub(super) const MAX_CALLS: usize = super::llm::MAX_CONTINUATION_RESULTS;

// Display uses the first reported count. Budget settlement checks every count.
pub(super) const REASONING_TOKEN_PATHS: &[&str] = &[
    "/usage/completion_tokens_details/reasoning_tokens",
    "/usage/output_tokens_details/reasoning_tokens",
    "/usage/reasoning_tokens",
    "/usage/thinking_tokens",
];

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Full,
    Summary,
    None,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningView {
    step_id: String,
    kind: Kind,
    has_text: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
}

// Neither private type implements Debug, Serialize or Deserialize.
#[derive(Clone)]
pub(super) struct ReasoningRecord {
    view: ReasoningView,
    text: Option<std::sync::Arc<str>>,
    signal: bool,
}

impl ReasoningRecord {
    pub(super) fn view(&self) -> ReasoningView {
        self.view.clone()
    }
    pub(super) fn step_id(&self) -> &str {
        &self.view.step_id
    }
    pub(super) fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }
    pub(super) fn bytes(&self) -> usize {
        std::mem::size_of::<Self>() + self.view.step_id.len() + self.text().map_or(0, str::len)
    }
    pub(super) fn signal(&self) -> bool {
        self.signal
    }

    fn new(body: &Value, kind: Kind, raw: &str, observed: bool) -> Self {
        // A zero count and an omitted count are distinct. Request latency,
        // completion tokens and total tokens are not reasoning measurements.
        let reported = |fields: &[&str]| {
            fields
                .iter()
                .find_map(|path| body.pointer(path)?.as_u64().filter(|n| *n < 1 << 53))
        };
        let tokens = reported(REASONING_TOKEN_PATHS);
        let duration_ms = reported(&[
            "/usage/completion_tokens_details/reasoning_duration_ms",
            "/usage/reasoning_duration_ms",
            "/usage/thinking_duration_ms",
            "/choices/0/message/reasoning_duration_ms",
            "/reasoning_duration_ms",
        ]);
        let text = display_text(raw);
        let view = ReasoningView {
            step_id: uuid::Uuid::new_v4().simple().to_string(),
            kind: if text.is_some() { kind } else { Kind::None },
            has_text: text.is_some(),
            tokens,
            duration_ms,
        };
        let signal =
            observed || text.is_some() || tokens.unwrap_or(0) > 0 || duration_ms.unwrap_or(0) > 0;
        Self {
            view,
            text: text.map(Into::into),
            signal,
        }
    }
}

/// The renderer must treat the result as plain text, including any markup.
pub(super) fn display_text(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }
    let plain: String = raw
        .chars()
        .filter(|&c| {
            let invisible = matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' | '\u{feff}');
            matches!(c, '\n' | '\t') || (!c.is_control() && !invisible)
        })
        .collect();
    let cleaned = crate::redaction::redact(plain.trim());
    let mut end = cleaned.len().min(MAX_DISPLAY_BYTES);
    while !cleaned.is_char_boundary(end) {
        end -= 1;
    }
    (end > 0).then(|| cleaned[..end].to_owned())
}

pub(super) struct ReplayEnvelope {
    parser_body: Value,
    message: Value,
    reasoning: ReasoningRecord,
}

impl ReplayEnvelope {
    pub(super) fn body(&self) -> &Value {
        &self.parser_body
    }
    pub(super) fn into_parts(self) -> (Value, ReasoningRecord) {
        (self.message, self.reasoning)
    }
}

pub(super) fn capture(
    profile: &ModelProfile,
    body: &Value,
    key: Option<&str>,
) -> Result<ReplayEnvelope, String> {
    if !body["error"].is_null() || body["type"] == "error" {
        return Err(INVALID.into());
    }
    let key = key.filter(|value| !value.is_empty());
    if profile.route.style() == "anthropic" {
        messages(profile, body, key)
    } else {
        chat_completion(profile, body, key)
    }
}

fn fields(value: &Value, names: &[&str]) -> Value {
    let mut result = json!({});
    for name in names {
        if let Some(field) = value.get(*name) {
            result[*name] = field.clone();
        }
    }
    result
}

fn contains_key(value: &Value, key: &str) -> bool {
    match value {
        Value::String(text) => text.contains(key),
        Value::Array(entries) => entries.iter().any(|v| contains_key(v, key)),
        Value::Object(entries) => entries
            .iter()
            .any(|(k, v)| k.contains(key) || contains_key(v, key)),
        _ => false,
    }
}

fn validate_calls<'a>(
    calls: impl Iterator<Item = &'a Value>,
    chat: bool,
    key: Option<&str>,
) -> Result<(), String> {
    let mut ids = HashSet::new();
    for call in calls {
        let id = call["id"].as_str().ok_or(INVALID)?;
        let function = if chat { &call["function"] } else { call };
        let name = function["name"].as_str().ok_or(INVALID)?;
        let valid = |s: &str| {
            !s.is_empty()
                && s.len() <= 256
                && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        };
        if !valid(id) || !valid(name) || !ids.insert(id) || ids.len() > MAX_CALLS {
            return Err(INVALID.into());
        }
        if chat && call.get("type").is_some_and(|t| t != "function") {
            return Err(INVALID.into());
        }
        // A nested JSON string can spell an echoed key with Unicode escapes.
        if let (Some(secret), Some(args)) = (key, function["arguments"].as_str()) {
            if serde_json::from_str::<Value>(args).is_ok_and(|v| contains_key(&v, secret)) {
                return Err(INVALID.into());
            }
        }
    }
    Ok(())
}

fn nonempty(value: &Value) -> bool {
    value.as_str().is_some_and(|s| !s.trim().is_empty())
}

// Echo each Messages block intact, including signed thinking, redactions,
// parallel tool_use blocks and any interleaved text. Parse only public blocks.
fn messages(
    profile: &ModelProfile,
    body: &Value,
    key: Option<&str>,
) -> Result<ReplayEnvelope, String> {
    let blocks = body["content"].as_array().ok_or(INVALID)?;
    if body.get("role").is_some_and(|role| role != "assistant") {
        return Err(INVALID.into());
    }
    let preset = profile.route.preset_id();
    let mut thinking = Vec::new();
    let mut redacted = false;
    for block in blocks {
        match block["type"].as_str() {
            Some("thinking") => {
                if preset == Some("anthropic") && !nonempty(&block["signature"]) {
                    return Err(INVALID.into());
                }
                let text = block["thinking"].as_str().ok_or(INVALID)?;
                if !text.trim().is_empty() {
                    thinking.push(text);
                }
            }
            Some("redacted_thinking") if preset != Some("deepseek") && nonempty(&block["data"]) => {
                redacted = true;
            }
            Some("text") if block["text"].is_string() => (),
            Some("tool_use") => (),
            _ => return Err(INVALID.into()),
        }
    }
    validate_calls(
        blocks.iter().filter(|b| b["type"] == "tool_use"),
        false,
        key,
    )?;
    let mut message = json!({"role":"assistant","content":blocks});
    if let Some(key) = key {
        if blocks.iter().all(|b| b["type"] == "text") {
            for block in message["content"].as_array_mut().ok_or(INVALID)? {
                if let Value::String(text) = &mut block["text"] {
                    *text = text.replace(key, "[redacted]");
                }
            }
        }
        if contains_key(&message["content"], key) {
            return Err(INVALID.into());
        }
    }

    let public: Vec<_> = message["content"]
        .as_array()
        .ok_or(INVALID)?
        .iter()
        .filter(|b| b["type"] == "text" || b["type"] == "tool_use")
        .collect();
    let mut parser_body = fields(body, &["usage", "stop_reason"]);
    parser_body["content"] = json!(public);
    let kind = if preset == Some("deepseek") {
        Kind::Full
    } else {
        Kind::Summary
    };
    let reasoning = ReasoningRecord::new(body, kind, &thinking.join("\n"), redacted);
    Ok(ReplayEnvelope {
        parser_body,
        message,
        reasoning,
    })
}

fn chat_completion(
    profile: &ModelProfile,
    body: &Value,
    key: Option<&str>,
) -> Result<ReplayEnvelope, String> {
    let choice = &body["choices"][0];
    let source = &choice["message"];
    if !source.is_object() || source.get("role").is_some_and(|role| role != "assistant") {
        return Err(INVALID.into());
    }
    if !source["tool_calls"].is_null() {
        let calls = source["tool_calls"].as_array().ok_or(INVALID)?;
        validate_calls(calls.iter(), true, key)?;
        // Only the first call in a parallel batch is required to carry
        // Gemini's signature. Never shift one from another call.
        if profile.route.preset_id() == Some("gemini")
            && ["gemini-3-", "gemini-3.", "gemini-4-", "gemini-4."]
                .iter()
                .any(|s| profile.model.starts_with(s))
            && calls.first().is_some_and(|first| {
                !nonempty(&first["extra_content"]["google"]["thought_signature"])
            })
        {
            return Err(INVALID.into());
        }
    }
    if !source["reasoning_details"].is_null() && !source["reasoning_details"].is_array() {
        return Err(INVALID.into());
    }
    // Preserve exact argument strings, signatures in extra_content, opaque
    // reasoning details, empty values and nulls. Never replay response metadata.
    let mut message = fields(
        source,
        &[
            "content",
            "tool_calls",
            "reasoning_content",
            "reasoning",
            "reasoning_details",
            "encrypted_content",
            "extra_content",
            "refusal",
        ],
    );
    message["role"] = json!("assistant");
    if let Some(key) = key {
        if message["tool_calls"].is_null()
            && message["reasoning_details"].is_null()
            && message["encrypted_content"].is_null()
            && message["extra_content"].is_null()
        {
            if let Value::String(text) = &mut message["content"] {
                *text = text.replace(key, "[redacted]");
            }
        }
        if contains_key(&message, key) {
            return Err(INVALID.into());
        }
    }
    // Only text parts reach the existing answer parser, which would otherwise
    // also concatenate a provider extension containing a text property.
    if let Some(parts) = message["content"].as_array() {
        if parts
            .iter()
            .any(|part| part["type"] != "text" || !part["text"].is_string())
        {
            return Err(INVALID.into());
        }
    } else if !message["content"].is_null() && !message["content"].is_string() {
        return Err(INVALID.into());
    }
    let mut parser_message = fields(&message, &["role", "content", "tool_calls"]);
    let tags = extract_tags(profile, &mut message, &mut parser_message)?;
    let reasoning = chat_reasoning(profile, body, &tags);
    let mut parser_body = fields(body, &["usage"]);
    parser_body["choices"] =
        json!([{"message":parser_message,"finish_reason":choice["finish_reason"]}]);
    Ok(ReplayEnvelope {
        parser_body,
        message,
        reasoning,
    })
}

fn chat_reasoning(profile: &ModelProfile, body: &Value, tags: &str) -> ReasoningRecord {
    let msg = &body["choices"][0]["message"];
    let model = profile.model.trim_start_matches('~');
    let text_kind = match profile.route.preset_id() {
        Some("gemini") => Kind::Summary,
        Some("openrouter") if model.starts_with("anthropic/") || model.starts_with("google/") => {
            Kind::Summary
        }
        _ => Kind::Full,
    };
    let mut summary = Vec::new();
    let mut full = Vec::new();
    let mut opaque = nonempty(&msg["encrypted_content"]);
    if let Some(details) = msg["reasoning_details"].as_array() {
        for item in details {
            match item["type"].as_str() {
                Some("reasoning.summary") if nonempty(&item["summary"]) => {
                    summary.push(item["summary"].as_str().unwrap_or_default());
                }
                Some("reasoning.text") if nonempty(&item["text"]) => {
                    full.push(item["text"].as_str().unwrap_or_default());
                }
                Some("reasoning.encrypted") => opaque |= nonempty(&item["data"]),
                _ => (),
            }
        }
    }
    // Prefer a single identified representation over mirrored flat fields.
    if !summary.is_empty() {
        return ReasoningRecord::new(body, Kind::Summary, &summary.join("\n"), true);
    }
    if !full.is_empty() {
        return ReasoningRecord::new(body, text_kind, &full.join("\n"), true);
    }
    if msg["reasoning_details"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
    {
        // With opaque-only details a mirrored string could be ciphertext.
        return ReasoningRecord::new(body, Kind::None, "", opaque);
    }
    let flat = ["reasoning", "reasoning_content"]
        .into_iter()
        .find_map(|name| msg[name].as_str().filter(|s| !s.trim().is_empty()));
    if let Some(raw) = flat {
        let kind = match profile.route.preset_id() {
            Some("volcengine" | "dashscope") if opaque => Kind::Summary,
            Some("gemini" | "openrouter") => text_kind,
            Some(
                "deepseek" | "moonshot" | "zhipu" | "mimo" | "minimax" | "stepfun" | "qianfan"
                | "dashscope" | "siliconflow" | "ollama" | "lmstudio",
            ) => Kind::Full,
            Some("volcengine") if profile.model == "doubao-seed-2-0-pro-260215" => Kind::Full,
            _ if nonempty(&msg["reasoning"]) => Kind::Full,
            // An opaque deployment may use reasoning_content for a summary,
            // a private token, or another extension with unknown semantics.
            _ => return ReasoningRecord::new(body, Kind::None, "", true),
        };
        return ReasoningRecord::new(body, kind, raw, true);
    }
    ReasoningRecord::new(body, Kind::Full, tags, opaque)
}

fn extract_tags(
    profile: &ModelProfile,
    message: &mut Value,
    parser: &mut Value,
) -> Result<String, String> {
    let preserve = match profile.route.preset_id() {
        Some("lmstudio" | "ollama") => false,
        Some("minimax") if profile.model.starts_with("MiniMax-M2") => true,
        _ => return Ok(String::new()),
    };
    let content = &message["content"];
    let joined;
    let mut remaining = if let Some(parts) = content.as_array() {
        joined = parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        joined.as_str()
    } else {
        content.as_str().unwrap_or_default()
    };
    let mut tagged = Vec::new();
    while let Some(raw) = remaining.trim_start().strip_prefix("<think>") {
        let end = closing_tag(raw).ok_or(crate::errors::assistant::ASSISTANT_REPLY_TRUNCATED)?;
        tagged.push(raw[..end].trim());
        remaining = &raw[end + "</think>".len()..];
    }
    if !tagged.is_empty() {
        let answer = json!(remaining.trim_start());
        let text = tagged.join("\n");
        parser["content"] = answer.clone();
        if !preserve {
            message["content"] = answer;
        }
        return Ok(text);
    }
    Ok(String::new())
}

// A fenced example inside the block must not turn the remaining reasoning
// into an answer. A second unclosed opening tag is ambiguous, so fail closed.
pub(super) fn closing_tag(raw: &str) -> Option<usize> {
    let mut fence: Option<(u8, usize)> = None;
    let mut offset = 0;
    for line in raw.split_inclusive('\n') {
        let trimmed = line.trim_start();
        let first = trimmed.as_bytes().first().copied().unwrap_or_default();
        let width = trimmed.bytes().take_while(|c| *c == first).count();
        if let Some((marker, n)) = fence {
            if first == marker && width >= n && trimmed[width..].trim().is_empty() {
                fence = None;
            }
        } else if (first == b'`' || first == b'~') && width >= 3 {
            fence = Some((first, width));
        } else {
            let end = line.find("</think>");
            if line[..end.unwrap_or(line.len())].contains("<think>") {
                return None;
            }
            if let Some(i) = end {
                return Some(offset + i);
            }
        }
        offset += line.len();
    }
    None
}

/// Apply only at the boundary before a new user prompt. Tools, approvals,
/// probes and answer-only retries must always see the entire active group.
/// DeepSeek accepts the intact history even on a tool-free request, and
/// requires it on every subsequent request with tools.
pub(super) fn close_turn(profile: &ModelProfile, messages: &mut [Value]) {
    let model = profile.model.trim();
    let preset = profile.route.preset_id();
    if preset == Some("anthropic") {
        let family = model
            .rsplit_once('-')
            .filter(|(_, suffix)| suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_digit()))
            .map_or(model, |(family, _)| family);
        if matches!(
            family,
            "claude-opus-4"
                | "claude-opus-4-1"
                | "claude-sonnet-4"
                | "claude-sonnet-4-5"
                | "claude-haiku-4-5"
                | "claude-3-7-sonnet"
        ) {
            for msg in messages.iter_mut().filter(|m| m["role"] == "assistant") {
                if let Some(blocks) = msg["content"].as_array_mut() {
                    blocks.retain(|b| b["type"] != "thinking" && b["type"] != "redacted_thinking");
                }
            }
        }
        return;
    }

    // The current request patches omit keep, clear_thinking and
    // preserve_thinking, so use documented per-deployment defaults.
    if profile.route.plan() {
        return;
    }
    let last_turn_only = match preset {
        Some("moonshot") => matches!(model, "kimi-k2.5" | "kimi-k2.6"),
        Some("zhipu") => matches!(
            model,
            "glm-4.5"
                | "glm-4.5-air"
                | "glm-4.6"
                | "glm-4.7"
                | "glm-5"
                | "glm-5.1"
                | "glm-5.2"
                | "glm-5.3"
                | "glm-5.3-flash"
                | "glm-5.3-flashx"
        ),
        Some("dashscope") => {
            model.starts_with("qwen3.6-") || model.starts_with("qwen3.7-") || model == "kimi-k2.6"
        }
        _ => false,
    };
    if last_turn_only {
        for msg in messages {
            if msg["role"] == "assistant"
                && msg["encrypted_content"].is_null()
                && msg["reasoning_details"].is_null()
            {
                if let Some(fields) = msg.as_object_mut() {
                    fields.remove("reasoning_content");
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;

/// The router must identify a stable upstream for every retained reply.
/// An incompatible or unidentified route cannot safely continue a tool group.
pub(super) fn upstream(
    profile: &ModelProfile,
    body: &Value,
    previous: Option<&str>,
    key: Option<&str>,
) -> Result<Option<String>, String> {
    if profile.route.preset_id() != Some("openrouter") {
        return Ok(None);
    }
    let name = body["provider"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && !s.chars().any(char::is_control)
                && !key.is_some_and(|k| s.contains(k))
        })
        .ok_or(INVALID)?;
    if previous.is_some_and(|old| old != name) {
        return Err(INVALID.into());
    }
    Ok(Some(name.into()))
}
