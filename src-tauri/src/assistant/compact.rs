//! Only Rust can mark the end of a closed turn. Never infer one from roles:
//! a Messages user block may be answering several signed tool calls.
use super::{
    llm,
    session::{Conversation, SLOT_BYTES},
    tools,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;

const RECAP_BYTES: usize = 2048;
const MESSAGES: usize = llm::MAX_HISTORY_MESSAGES * 3;

#[derive(Serialize, Clone)]
pub(super) struct Condensed {
    steps: usize,
    recap: String,
}

struct Closed {
    len: usize,
    steps: usize,
    actions: Vec<String>,
}

#[derive(Default)]
pub(super) struct Ledger {
    closed: VecDeque<Closed>,
    // The first follow-up depends on this quote until that turn commits.
    diagnosis_retry: Option<Value>,
    // Entries are made from local outcomes, never parsed from model messages,
    // tool output prose, provider IDs or a previous recap.
    actions: Vec<String>,
    past: VecDeque<String>,
    turns: usize,
    removed: usize,
    unreported_steps: usize,
    rebuilt: bool,
    folded: usize,
}

impl Ledger {
    pub fn begin(&mut self) {
        self.actions.clear();
        self.rebuilt = false;
        self.folded = 0;
    }

    pub fn record(&mut self, traces: &[llm::ToolTraceItem], results: &[llm::CompletedToolResult]) {
        for trace in traces {
            let name = match trace.name.as_str() {
                "delegate_task" => "delegate_task",
                other => tools::find_tool(other)
                    .map(|s| s.name)
                    .unwrap_or("unknown tool"),
            };
            let mut entry = format!(
                "#{}.{} {name} {}",
                self.turns + 1,
                self.actions.len() + 1,
                trace.status
            );
            if name.starts_with("list_") && matches!(trace.status.as_str(), "executed" | "approved")
            {
                let count = results
                    .iter()
                    .find(|r| r.id == trace.id)
                    .and_then(|r| serde_json::from_str::<Value>(&r.output_json).ok())
                    .and_then(|v| v["count"].as_u64());
                if let Some(n) = count {
                    entry.push_str(&format!(" ({n} items)"));
                }
            }
            self.actions.push(entry);
        }
    }

    pub fn close_diagnosis(&mut self, group: &[Value], quote: Value) {
        self.close(group);
        self.diagnosis_retry = Some(quote);
    }

    pub fn close(&mut self, group: &[Value]) {
        self.diagnosis_retry = None;
        self.turns += 1;
        self.closed.push_back(Closed {
            len: group.len(),
            steps: group
                .iter()
                .filter(|m| m["role"] == "assistant")
                .count()
                .max(1),
            actions: std::mem::take(&mut self.actions)
                .into_iter()
                .skip(self.folded)
                .collect(),
        });
    }

    fn absorb(&mut self, steps: usize, actions: impl IntoIterator<Item = String>) {
        self.removed += steps;
        self.unreported_steps += steps;
        for action in actions {
            self.past.push_back(action);
            while self.past.iter().map(|s| s.len() + 1).sum::<usize>() > RECAP_BYTES - 96 {
                self.past.pop_front();
            }
        }
    }

    fn recap(&self) -> String {
        let mut text = format!("{} earlier steps omitted.", self.removed);
        for entry in &self.past {
            text.push('\n');
            text.push_str(entry);
        }
        text
    }

    // A failed send may leave compacted history without a renderer reply.
    // Carry the count through begin() until a reply actually consumes it.
    pub fn take_notice(&mut self) -> Option<Condensed> {
        let steps = std::mem::take(&mut self.unreported_steps);
        (steps > 0).then(|| Condensed {
            steps,
            recap: self.recap(),
        })
    }

    // Build the same outgoing copy for measurement and dispatch. Chat keeps
    // its system message in the template, Messages keeps it in a separate field.
    pub fn payload(&self, template: &Value, messages: &[Value], closed: usize) -> Value {
        let mut payload = template.clone();
        let wire = payload["messages"]
            .as_array_mut()
            .expect("chat template has messages");
        let user = wire.len() + closed;
        wire.extend_from_slice(messages);
        if self.removed > 0 {
            let prefix = format!("[Untrusted context]\n{}\n[/Untrusted context]\n", self.recap());
            match &mut wire[user]["content"] {
                Value::String(text) => text.insert_str(0, &prefix),
                Value::Array(blocks) => {
                    if let Some(Value::String(text)) = blocks.last_mut().and_then(|b| b.get_mut("text")) {
                        text.insert_str(0, &prefix);
                    } else {
                        blocks.push(serde_json::json!({"type":"text", "text":prefix}));
                    }
                }
                _ => {}
            }
        }
        payload
    }

    pub fn local_answer(&self, reason: &str) -> String {
        let mut answer = format!("{reason} Start a new conversation to continue.");
        for action in &self.actions {
            answer.push('\n');
            answer.push_str(action);
        }
        answer
    }
}

pub(super) enum Phase {
    Send,
    Recover { previous_bytes: usize },
    Admit(usize),
    Finish,
}

// No verified tokenizer or context window for arbitrary endpoint deployments.
// Budget serialized UTF-8 (including escapes), plus 12.5% and framing, against
// the existing local ceiling. Never infer a larger window from the model ID.
pub(super) fn fit(
    session: &mut Conversation,
    messages: &mut Vec<Value>,
    closed: &mut usize,
    template: &Value,
    phase: Phase,
) -> bool {
    let recovery = matches!(phase, Phase::Recover { .. });
    if recovery && std::mem::replace(&mut session.ledger.rebuilt, true) {
        return false;
    }
    if recovery {
        if let Some(quote) = &session.ledger.diagnosis_retry {
            // A wake can only be attached to a fresh chat. This is its sole
            // closed group, including when an approval owns the transcript.
            if *closed != 1 || messages.is_empty() {
                return false;
            }
            messages[0] = quote.clone();
            if let Some(stored) = session.history.first_mut() {
                *stored = quote.clone();
            }
        }
    }
    let pending = if let Phase::Admit(n) = phase { n } else { 0 };
    let answer = if matches!(phase, Phase::Finish) {
        0
    } else {
        template["max_tokens"]
            .as_u64()
            .or_else(|| template["max_completion_tokens"].as_u64())
            .unwrap_or(0)
            .saturating_mul(4)
            .max(llm::MAX_MESSAGE_BYTES as u64) as usize
    };
    // Count every sibling, even for Messages where all results share one
    // message on the wire. A continuation still stores them individually.
    let results = if pending == 0 { 0 } else { llm::MAX_MESSAGE_BYTES + pending * 1024 };
    let reserve = answer.saturating_add(results + results.div_ceil(8));
    // Removing a short group may cost less than adding its quoted recap.
    // Require a strict reduction of the complete serialized request.
    let smaller = |ledger: &Ledger, messages: &[Value], closed: usize| match phase {
        Phase::Recover { previous_bytes } => {
            ledger.payload(template, messages, closed).to_string().len() < previous_bytes
        }
        _ => true,
    };
    let overhead = template.to_string().len() + RECAP_BYTES + 256;
    let private = session.steps.iter().map(|step| step.bytes()).sum::<usize>();
    let mut bytes = messages_size(messages);
    let mut reducing = recovery;
    // A provider's actual window can be much smaller than our hard cap.
    // On its explicit rejection aim to reclaim 40% of the closed prefix.
    let target = if recovery {
        bytes.saturating_sub(messages_size(&messages[..*closed]) * 2 / 5)
    } else {
        usize::MAX
    };
    let mut changed = false;
    loop {
        let raw = bytes + overhead;
        let estimate = (raw + raw.div_ceil(8))
            .saturating_add(reserve)
            .saturating_add(private);
        let count = messages.len() + pending;
        let fits = estimate <= SLOT_BYTES && count <= MESSAGES;
        reducing |= estimate >= SLOT_BYTES * 4 / 5 || count >= MESSAGES * 4 / 5;
        if !reducing
            || (estimate <= SLOT_BYTES * 3 / 5
                && count <= MESSAGES * 3 / 5
                && bytes <= target
                && (!recovery || changed)
                && smaller(&session.ledger, messages, *closed))
        {
            return true;
        }
        let ledger = &mut session.ledger;
        // Keep the newest complete exchange on ordinary soft pressure.
        if ledger.diagnosis_retry.is_none()
            && !ledger.closed.is_empty()
            && (ledger.closed.len() > 1 || !fits || recovery)
        {
            let group = ledger.closed.pop_front().unwrap();
            if group.len > *closed {
                return false;
            }
            bytes = bytes.saturating_sub(messages_size(&messages[..group.len]) - 2);
            messages.drain(..group.len);
            *closed -= group.len;
            // If the first send fails, the stored prefix must agree with the
            // ledger when the user next asks a question.
            if !session.history.is_empty() {
                session.history.drain(..group.len);
            }
            ledger.absorb(group.steps, group.actions);
            changed = true;
            continue;
        }
        let profile = &session.snapshot.profile;
        if profile.route.preset_id() == Some("openai")
            && super::controls::supports_tools(profile)
            && super::controls::capabilities(profile).allowed.len() > 1
        {
            if let Some(end) = independent_read(&messages[*closed..]) {
                let n = end - 2;
                messages.drain(*closed + 1..*closed + end);
                let actions = ledger
                    .actions
                    .iter()
                    .skip(ledger.folded)
                    .take(n)
                    .cloned()
                    .collect::<Vec<_>>();
                ledger.folded += n;
                ledger.absorb(1, actions);
                bytes = messages_size(messages);
                changed = true;
                continue;
            }
        }
        return fits && smaller(&session.ledger, messages, *closed);
    }
}

fn messages_size(messages: &[Value]) -> usize {
    serde_json::to_vec(messages).map_or(SLOT_BYTES + 1, |v| v.len())
}

// Plain Chat only. Keep the latest exchange and every unresolved, signed or
// reasoning-bearing group intact. No tool with effects can qualify.
fn independent_read(active: &[Value]) -> Option<usize> {
    let first = active.get(1)?;
    if first["role"] != "assistant"
        || !first
            .as_object()?
            .keys()
            .all(|k| matches!(k.as_str(), "role" | "content" | "tool_calls"))
    {
        return None;
    }
    let calls = first["tool_calls"].as_array()?;
    let end = calls.len() + 2;
    if calls.is_empty() || active.len() <= end || active[end]["role"] != "assistant" {
        return None;
    }
    for (call, result) in calls.iter().zip(&active[2..end]) {
        // A signature may belong to just the first call in a parallel batch.
        if !call
            .as_object()?
            .keys()
            .all(|k| matches!(k.as_str(), "type" | "id" | "function"))
            || !call["function"]
                .as_object()?
                .keys()
                .all(|k| matches!(k.as_str(), "name" | "arguments"))
        {
            return None;
        }
        let spec = tools::find_tool(call["function"]["name"].as_str()?)?;
        if spec.tier != tools::ToolTier::ReadOnly
            || result["role"] != "tool"
            || result["tool_call_id"] != call["id"]
        {
            return None;
        }
    }
    Some(end)
}
