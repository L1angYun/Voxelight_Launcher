//! Root-turn answer snapshots. Only provider text reaches the preview. The
//! assembled private message still has to pass replay and tool admission.

use crate::assistant::{
    llm::{ASSISTANT_EMPTY_REPLY, ASSISTANT_REPLY_TRUNCATED, ASSISTANT_TEXT_TOOL_CALL, AssistantFailure, MAX_RESPONSE_BYTES, ProviderTurn, RequestKind, ToolContext, check_choice, check_provider_body, transport_failure},
    replay, session,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{sync::Arc, time::{Duration, Instant}};
use tauri::Emitter;

const INTERVAL: Duration = Duration::from_millis(40);
const INVALID: &str = "assistant.invalidReplay";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Event<'a> {
    session_id: &'a str,
    stream_id: &'a str,
    seq: u64,
    text: &'a str,
}

pub(super) struct Answer {
    session_id: String,
    stream_id: String,
    signal: Arc<crate::turn_signal::Signal>,
    current: Box<dyn Fn() -> bool + Send + Sync>,
    emit: Box<dyn Fn(Event<'_>) + Send + Sync>,
    seq: u64,
    last: String,
}

impl Answer {
    pub(super) fn for_turn(
        ctx: &ToolContext,
        turn: &session::Conversation,
        stream_id: String,
    ) -> Self {
        let owner = turn.owner.clone();
        let app = ctx.app.clone();
        let snapshot = turn.snapshot.clone();
        let state = ctx.state.clone();
        Self {
            session_id: turn.session_id.clone(),
            stream_id,
            signal: turn.signal.clone(),
            current: Box::new(move || snapshot.check(&state).is_ok()),
            emit: Box::new(move |event| {
                if let Some(app) = &app {
                    let _ = app.emit_to(owner.as_str(), "lumen://answer", event);
                }
            }),
            seq: 0,
            last: String::new(),
        }
    }

    pub(super) fn publish(&mut self, text: &str) {
        if self.signal.stopped() || self.signal.expired() {
            return;
        }
        let text = crate::redaction::redact(text);
        if text == self.last || !(self.current)() {
            return;
        }
        // Do not acquire the profile lock inside the cancellation barrier.
        self.signal.while_active(|| {
            if !self.signal.expired() {
                self.seq += 1;
                self.last = text;
                (self.emit)(Event {
                    session_id: &self.session_id,
                    stream_id: &self.stream_id,
                    seq: self.seq,
                    text: &self.last,
                });
            }
        });
    }
}

// Some compatible servers put private tags in plain content. Hold ambiguous
// suffixes across frames, including the first '<' and a split key echo.
fn visible<'a>(
    mut text: &'a str,
    key: Option<&str>,
    final_text: bool,
) -> Result<&'a str, &'static str> {
    while let Some(raw) = text.trim_start().strip_prefix("<think>") {
        let end = replay::closing_tag(raw).ok_or(ASSISTANT_REPLY_TRUNCATED)?;
        text = raw[end + "</think>".len()..].trim_start();
    }
    'tags: for (i, _) in text.match_indices('<') {
        let tail = &text[i..];
        for marker in [
            "<｜",
            "<|",
            "</｜",
            "</|",
            "<think",
            "</think",
            "<tool_call",
            "</tool_call",
        ] {
            if tail
                .get(..marker.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(marker))
            {
                if !final_text {
                    text = &text[..i];
                    break 'tags;
                }
                return Err(if marker.contains("think") {
                    ASSISTANT_REPLY_TRUNCATED
                } else {
                    ASSISTANT_TEXT_TOOL_CALL
                });
            }
            if !final_text
                && marker
                    .get(..tail.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(tail))
            {
                text = &text[..i];
                break 'tags;
            }
        }
    }
    if let Some(key) = key.filter(|k| !k.is_empty()) {
        if text.contains(key) {
            return Err(INVALID);
        }
        if !final_text {
            for (i, _) in key.char_indices().rev() {
                if text.ends_with(&key[..i]) {
                    text = &text[..text.len() - i];
                    break;
                }
            }
        }
    }
    Ok(text)
}

pub(super) fn validate_answer(turn: &mut ProviderTurn, key: Option<&str>) -> Result<(), String> {
    let text = visible(&turn.text, key, true)?;
    if text.trim().is_empty() && turn.tool_calls.is_empty() {
        return Err(ASSISTANT_EMPTY_REPLY.into());
    }
    if text.len() != turn.text.len() {
        turn.text = text.to_owned();
    }
    Ok(())
}

pub(super) enum Body {
    Buffered(Vec<u8>),
    Events(Value),
}

pub(super) async fn read_response(
    kind: RequestKind,
    mut response: reqwest::Response,
    provider: &str,
    key: Option<&str>,
    answer: Option<&mut Answer>,
) -> Result<Body, AssistantFailure> {
    let status = response.status().as_u16();
    let too_large =
        || AssistantFailure::provider(Some(status), "response exceeds 4 MiB limit".into());
    if response
        .content_length()
        .is_some_and(|len| len > MAX_RESPONSE_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut total = 0;
    let mut buffer = Vec::new();
    let mut sniff = response.status().is_success() && answer.is_some();
    let mut stream: Option<Decoder<'_>> = None;
    let mut answer = answer;
    loop {
        let chunk = if let Some(decoder) = stream.as_mut().filter(|s| s.pending) {
            match tokio::time::timeout_at(decoder.next.into(), response.chunk()).await {
                Ok(chunk) => chunk,
                Err(_) => {
                    decoder.flush();
                    continue;
                }
            }
        } else {
            response.chunk().await
        };
        let Some(chunk) = chunk.map_err(|error| transport_failure(error, key))? else {
            break;
        };
        total += chunk.len();
        if total > MAX_RESPONSE_BYTES {
            return Err(too_large());
        }
        if let Some(decoder) = &mut stream {
            decoder.push(&chunk)?;
            continue;
        }
        if !sniff {
            buffer.extend_from_slice(&chunk);
            continue;
        }
        // Gateways sometimes keep the wrong MIME type when falling back to JSON.
        // Ignore a split UTF-8 BOM and leading whitespace only during detection.
        for (i, &byte) in chunk.iter().enumerate() {
            if byte.is_ascii_whitespace() && buffer.is_empty() {
                continue;
            }
            if b"\xef\xbb\xbf".get(buffer.len()) == Some(&byte) {
                buffer.push(byte);
                if buffer.len() == 3 {
                    buffer.clear();
                }
                continue;
            }
            sniff = false;
            if matches!(byte, b'{' | b'[') {
                buffer.extend_from_slice(&chunk[i..]);
            } else if let Some(sink) = answer.take() {
                let mut decoder = Decoder::new(kind, provider, status, key, sink);
                decoder.push(&buffer)?;
                decoder.push(&chunk[i..])?;
                stream = Some(decoder);
            }
            break;
        }
    }
    match stream {
        Some(decoder) => decoder.finish().map(Body::Events),
        None => Ok(Body::Buffered(buffer)),
    }
}

fn invalid() -> AssistantFailure {
    AssistantFailure::provider(None, "invalid provider stream".into())
}

fn truncated() -> AssistantFailure {
    AssistantFailure {
        kind: ASSISTANT_REPLY_TRUNCATED.into(),
        status: None,
        message: String::new(),
    }
}

type ResultFrame<T = ()> = Result<T, AssistantFailure>;

struct Decoder<'a> {
    kind: RequestKind,
    status: u16,
    key: Option<&'a str>,
    answer: &'a mut Answer,
    line: Vec<u8>,
    cr: bool,
    event: String,
    data: String,
    wire: Wire,
    text: String,
    pending: bool,
    next: Instant,
}

impl<'a> Decoder<'a> {
    fn new(kind: RequestKind, provider: &str, status: u16, key: Option<&'a str>, answer: &'a mut Answer) -> Self {
        Self {
            kind,
            status,
            key,
            answer,
            line: Vec::new(),
            cr: false,
            event: String::new(),
            data: String::new(),
            wire: Wire::new(provider),
            text: String::new(),
            pending: false,
            next: Instant::now(),
        }
    }

    fn flush(&mut self) {
        self.pending = false;
        if let Ok(text) = visible(&self.text, self.key, false) {
            if !text.trim().is_empty() {
                self.answer.publish(text);
            }
        }
        self.next = Instant::now() + INTERVAL;
    }

    fn push(&mut self, chunk: &[u8]) -> ResultFrame {
        if self.answer.signal.stopped() || self.answer.signal.expired() {
            return Err(invalid());
        }
        for &byte in chunk {
            let after_cr = std::mem::replace(&mut self.cr, byte == b'\r');
            if after_cr && byte == b'\n' {
                continue;
            }
            if byte != b'\r' && byte != b'\n' {
                self.line.push(byte);
                continue;
            }
            // A transport chunk can end anywhere, even inside a code point.
            let line = std::str::from_utf8(&self.line).map_err(|_| invalid())?;
            if line.is_empty() {
                self.dispatch()?;
            } else {
                let (name, value) = line.split_once(':').unwrap_or((line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match name {
                    "data" => {
                        self.data.push_str(value);
                        self.data.push('\n');
                    }
                    "event" => {
                        self.event.clear();
                        self.event.push_str(value);
                    }
                    _ => (),
                }
            }
            self.line.clear();
        }
        if self.pending && Instant::now() >= self.next {
            self.flush();
        }
        Ok(())
    }

    fn dispatch(&mut self) -> ResultFrame {
        let event = std::mem::take(&mut self.event);
        let data = self.data.trim();
        if event == "error" {
            // An error event takes precedence even over a terminal sentinel.
            if let Ok(frame) = serde_json::from_str(data) {
                check_frame(&frame, self.status, self.kind)?;
            }
            return Err(invalid());
        }
        if data == "[DONE]" {
            self.wire.done()?;
        } else if !data.is_empty() {
            let frame: Value = serde_json::from_str(data).map_err(|_| invalid())?;
            check_frame(&frame, self.status, self.kind)?;
            if !frame.is_object() {
                return Err(invalid());
            }
            if frame["type"] == "message_start" {
                check_provider_body(&frame["message"], self.status, self.kind)?;
            }
            let before = self.text.len();
            self.wire.frame(&event, frame, &mut self.text)?;
            if self.text.len() != before {
                self.pending = true;
                if Instant::now() >= self.next {
                    self.flush();
                }
            }
        }
        self.data.clear();
        Ok(())
    }

    fn finish(self) -> ResultFrame<Value> {
        if !self.line.is_empty() || !self.data.is_empty() || !self.event.is_empty() {
            return Err(truncated());
        }
        self.wire.finish()
    }
}

fn choice_index(choice: &Value) -> Option<u64> {
    choice.get("index").map_or(Some(0), Value::as_u64)
}

// A stream can interleave several choices in any order. Only the one
// decoded into the reply can refuse it.
fn check_frame(frame: &Value, status: u16, kind: RequestKind) -> ResultFrame {
    let selected = frame["choices"].as_array()
        .and_then(|choices| choices.iter().find(|choice| choice_index(choice) == Some(0)))
        .unwrap_or(&Value::Null);
    check_choice(frame, selected, status, kind)
}

fn append(field: &mut Value, value: &Value) -> ResultFrame {
    let piece = value.as_str().ok_or_else(invalid)?;
    if field.is_null() {
        *field = Value::String(String::new());
    }
    let Value::String(text) = field else {
        return Err(invalid());
    };
    text.push_str(piece);
    Ok(())
}

fn stable(field: &mut Value, value: &Value) -> ResultFrame {
    if field.is_null() {
        *field = value.clone();
    } else if field != value {
        return Err(invalid());
    }
    Ok(())
}

fn merge_usage(body: &mut Value, frame: &Value) -> ResultFrame {
    if let Some(usage) = frame["usage"].as_object() {
        if body["usage"].is_null() {
            body["usage"] = json!({});
        }
        body["usage"]
            .as_object_mut()
            .ok_or_else(invalid)?
            .extend(usage.clone());
    }
    Ok(())
}

enum Wire {
    Chat(Chat),
    Messages(Messages),
}

impl Wire {
    fn new(provider: &str) -> Self {
        if provider == "anthropic" {
            Self::Messages(Messages::default())
        } else {
            Self::Chat(Chat::default())
        }
    }

    fn frame(&mut self, event: &str, frame: Value, text: &mut String) -> ResultFrame {
        match self {
            Self::Chat(chat) => chat.frame(&frame, text),
            Self::Messages(messages) => messages.frame(event, frame, text),
        }
    }

    fn done(&mut self) -> ResultFrame {
        match self {
            Self::Chat(chat) if !chat.done => {
                chat.done = true;
                Ok(())
            }
            _ => Err(invalid()),
        }
    }

    fn finish(self) -> ResultFrame<Value> {
        match self {
            Self::Chat(chat) => chat.finish(),
            Self::Messages(messages) if messages.done => Ok(messages.body),
            _ => Err(truncated()),
        }
    }
}

#[derive(Default)]
struct Chat {
    body: Value,
    message: Value,
    calls: std::collections::BTreeMap<u64, Value>,
    finish_reason: Option<String>,
    done: bool,
}

impl Chat {
    fn frame(&mut self, frame: &Value, text: &mut String) -> ResultFrame {
        if self.done {
            return Err(invalid());
        }
        for field in ["provider", "reasoning_duration_ms", "id"] {
            if !frame[field].is_null() {
                stable(&mut self.body[field], &frame[field])?;
            }
        }
        merge_usage(&mut self.body, frame)?;
        // Some compatible endpoints omit choices in the final usage frame.
        if frame.get("choices").is_none() && frame["usage"].is_object() {
            return Ok(());
        }
        let choices = frame["choices"].as_array().ok_or_else(invalid)?;
        let mut seen = false;
        for choice in choices {
            if !choice["error"].is_null() || !choice.is_object() {
                return Err(invalid());
            }
            if choice_index(choice).ok_or_else(invalid)? != 0 {
                continue;
            }
            if seen || self.finish_reason.is_some() || !choice["message"].is_null() {
                return Err(invalid());
            }
            seen = true;
            if !choice["delta"].is_null() {
                self.delta(&choice["delta"], text)?;
            } else if choice["finish_reason"].is_null() {
                return Err(invalid());
            }
            if !choice["finish_reason"].is_null() {
                let reason = choice["finish_reason"].as_str().ok_or_else(invalid)?;
                if !matches!(reason, "stop" | "length" | "tool_calls") {
                    return Err(invalid());
                }
                self.finish_reason = Some(reason.to_owned());
            }
        }
        Ok(())
    }

    fn delta(&mut self, delta: &Value, text: &mut String) -> ResultFrame {
        if !delta.is_object()
            || !delta["function_call"].is_null()
            || !delta["error"].is_null()
            || delta["type"] == "error"
        {
            return Err(invalid());
        }
        for field in ["role", "extra_content", "reasoning_duration_ms"] {
            if !delta[field].is_null() {
                stable(&mut self.message[field], &delta[field])?;
            }
        }
        if !delta["role"].is_null() && delta["role"] != "assistant" {
            return Err(invalid());
        }
        for name in [
            "reasoning_content",
            "reasoning",
            "encrypted_content",
            "refusal",
        ] {
            if let Some(value) = delta.get(name) {
                if !value.is_null() {
                    append(&mut self.message[name], value)?;
                } else if self.message.get(name).is_none() {
                    self.message[name] = Value::Null;
                }
            }
        }
        if !delta["reasoning_details"].is_null() {
            self.reasoning_details(&delta["reasoning_details"])?;
        }
        match &delta["content"] {
            Value::Null => (),
            Value::String(piece) => {
                append(&mut self.message["content"], &delta["content"])?;
                text.push_str(piece);
            }
            Value::Array(parts) => {
                if self.message["content"].is_null() {
                    self.message["content"] = json!([]);
                }
                let content = self.message["content"].as_array_mut().ok_or_else(invalid)?;
                for part in parts {
                    if part["type"] != "text" {
                        return Err(invalid());
                    }
                    if !content.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(part["text"].as_str().ok_or_else(invalid)?);
                    content.push(part.clone());
                }
            }
            _ => return Err(invalid()),
        }
        if !delta["tool_calls"].is_null() {
            for item in delta["tool_calls"].as_array().ok_or_else(invalid)? {
                let index = item["index"]
                    .as_u64()
                    .filter(|&n| n < replay::MAX_CALLS as u64)
                    .ok_or_else(invalid)?;
                let call = self
                    .calls
                    .entry(index)
                    .or_insert_with(|| json!({"type":"function","function":{}}));
                for field in ["id", "type", "extra_content"] {
                    if !item[field].is_null() {
                        stable(&mut call[field], &item[field])?;
                    }
                }
                let function = &item["function"];
                if !function.is_null() && !function.is_object() {
                    return Err(invalid());
                }
                for field in ["name", "arguments"] {
                    if !function[field].is_null() {
                        append(&mut call["function"][field], &function[field])?;
                    }
                }
            }
        }
        Ok(())
    }

    fn reasoning_details(&mut self, value: &Value) -> ResultFrame {
        if self.message["reasoning_details"].is_null() {
            self.message["reasoning_details"] = json!([]);
        }
        let details = self.message["reasoning_details"]
            .as_array_mut()
            .ok_or_else(invalid)?;
        for item in value.as_array().ok_or_else(invalid)? {
            let Some(index) = item.get("index") else {
                details.push(item.clone());
                continue;
            };
            let i = index.as_u64().ok_or_else(invalid)?;
            if i == details.len() as u64 {
                details.push(item.clone());
                continue;
            }
            let detail = details
                .get_mut(usize::try_from(i).map_err(|_| invalid())?)
                .ok_or_else(invalid)?;
            if detail["index"] != *index {
                return Err(invalid());
            }
            for (name, part) in item.as_object().ok_or_else(invalid)? {
                if matches!(name.as_str(), "text" | "summary" | "data" | "signature")
                    && !part.is_null()
                {
                    append(&mut detail[name], part)?;
                } else if !part.is_null() {
                    stable(&mut detail[name], part)?;
                }
            }
        }
        Ok(())
    }

    fn finish(mut self) -> ResultFrame<Value> {
        if !self.done {
            return Err(truncated());
        }
        if self.finish_reason.as_deref() == Some("tool_calls") && self.calls.is_empty() {
            return Err(invalid());
        }
        if !self.calls.is_empty() {
            if self.finish_reason.as_deref() != Some("tool_calls") {
                return Err(truncated());
            }
            let mut calls = Vec::new();
            for (index, call) in self.calls {
                if index != calls.len() as u64 {
                    return Err(invalid());
                }
                // A valid JSON prefix must never admit a partially received batch.
                let raw = call["function"]["arguments"].as_str().ok_or_else(invalid)?;
                parse_input(raw)?;
                calls.push(call);
            }
            self.message["tool_calls"] = Value::Array(calls);
        }
        if self.message.get("content").is_none() {
            self.message["content"] = Value::Null;
        }
        self.body["choices"] = json!([{"message":self.message,"finish_reason":self.finish_reason}]);
        Ok(self.body)
    }
}

fn parse_input(raw: &str) -> ResultFrame<Value> {
    let input: Value = serde_json::from_str(raw).map_err(|_| invalid())?;
    if !input.is_object() {
        return Err(invalid());
    }
    Ok(input)
}

#[derive(Default)]
struct Messages {
    body: Value,
    block: Option<Value>,
    input: Option<String>,
    done: bool,
}

impl Messages {
    fn frame(&mut self, event: &str, frame: Value, text: &mut String) -> ResultFrame {
        let kind = frame["type"].as_str().ok_or_else(invalid)?;
        if self.done || (!event.is_empty() && event != "message" && event != kind) {
            return Err(invalid());
        }
        if kind == "ping" {
            return Ok(());
        }
        if kind == "message_start" {
            let message = &frame["message"];
            if !self.body.is_null()
                || !message.is_object()
                || message.get("role").is_some_and(|role| role != "assistant")
                || !message["stop_reason"].is_null()
                || message
                    .get("content")
                    .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
            {
                return Err(invalid());
            }
            self.body = message.clone();
            self.body["content"] = json!([]);
            return Ok(());
        }
        if self.body.is_null() {
            return Err(invalid());
        }
        if kind == "message_stop" {
            if self.block.is_some() || self.body["stop_reason"].is_null() {
                return Err(truncated());
            }
            self.done = true;
            return Ok(());
        }
        if !self.body["stop_reason"].is_null() {
            return Err(invalid());
        }
        let blocks = self.body["content"].as_array_mut().ok_or_else(invalid)?;
        if kind == "message_delta" {
            if !frame["delta"]["error"].is_null() {
                return Err(invalid());
            }
            if self.block.is_some() {
                return Err(truncated());
            }
            let uses_tool = blocks.iter().any(|b| b["type"] == "tool_use");
            let reason = &frame["delta"]["stop_reason"];
            if uses_tool && reason != "tool_use" {
                return Err(truncated());
            }
            if !matches!(
                reason.as_str(),
                Some("end_turn" | "stop_sequence" | "max_tokens" | "tool_use")
            ) || (!uses_tool && reason == "tool_use")
            {
                return Err(invalid());
            }
            self.body["stop_reason"] = reason.clone();
            return merge_usage(&mut self.body, &frame);
        }
        if frame["index"].as_u64() != Some(blocks.len() as u64) {
            return Err(invalid());
        }
        match kind {
            "content_block_start" if self.block.is_none() => {
                let block = frame["content_block"].clone();
                match block["type"].as_str() {
                    Some("text") => {
                        let piece = block["text"].as_str().ok_or_else(invalid)?;
                        Self::add_text(text, true, piece);
                    }
                    Some("tool_use")
                        if block.get("input").is_none() || block["input"].is_object() =>
                    {
                        ()
                    }
                    Some("thinking" | "redacted_thinking") => (),
                    _ => return Err(invalid()),
                }
                self.block = Some(block);
            }
            "content_block_delta" => {
                let block = self.block.as_mut().ok_or_else(invalid)?;
                let delta = &frame["delta"];
                match (block["type"].as_str(), delta["type"].as_str()) {
                    (Some("text"), Some("text_delta")) => {
                        let piece = delta["text"].as_str().ok_or_else(invalid)?;
                        Self::add_text(text, block["text"] == "", piece);
                        append(&mut block["text"], &delta["text"])?;
                    }
                    (Some("text"), Some("citations_delta")) if delta["citation"].is_object() => {
                        if block["citations"].is_null() {
                            block["citations"] = json!([]);
                        }
                        block["citations"]
                            .as_array_mut()
                            .ok_or_else(invalid)?
                            .push(delta["citation"].clone());
                    }
                    (Some("thinking"), Some("thinking_delta")) => {
                        append(&mut block["thinking"], &delta["thinking"])?
                    }
                    (Some("thinking"), Some("signature_delta")) => {
                        append(&mut block["signature"], &delta["signature"])?
                    }
                    (Some("tool_use"), Some("input_json_delta"))
                        if block.get("input").is_none()
                            || block["input"].as_object().is_some_and(|map| map.is_empty()) =>
                    {
                        self.input
                            .get_or_insert_with(String::new)
                            .push_str(delta["partial_json"].as_str().ok_or_else(invalid)?);
                    }
                    _ => return Err(invalid()),
                }
            }
            "content_block_stop" => {
                let mut block = self.block.take().ok_or_else(invalid)?;
                if let Some(input) = self.input.take() {
                    block["input"] = parse_input(&input)?;
                }
                if block["type"] == "tool_use" && !block["input"].is_object() {
                    return Err(truncated());
                }
                blocks.push(block);
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }

    fn add_text(text: &mut String, first: bool, piece: &str) {
        if first && !text.is_empty() && !piece.is_empty() {
            text.push('\n');
        }
        text.push_str(piece);
    }
}

#[cfg(test)]
#[path = "stream_tests.rs"]
mod tests;
