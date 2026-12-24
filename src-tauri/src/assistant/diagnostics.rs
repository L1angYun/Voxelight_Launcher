//! Model-visible pages of already redacted diagnostic data. Budget the
//! escaped JSON sent on the wire, including when several tools share a turn.

use super::llm::embedded_bytes;
use serde_json::{json, Value};


pub(super) fn cost(ch: char) -> usize {
    match ch {
        '"' | '\\' => 4,
        '\n' | '\r' | '\t' | '\x08' | '\x0c' => 3,
        '\x00'..='\x1f' => 7,
        c => c.len_utf8(),
    }
}

fn prefix(text: &str, mut bytes: usize) -> &str {
    for (i, ch) in text.char_indices() {
        let Some(rest) = bytes.checked_sub(cost(ch)) else {
            return &text[..i];
        };
        bytes = rest;
    }
    text
}

fn suffix(text: &str, mut bytes: usize) -> &str {
    for (i, ch) in text.char_indices().rev() {
        let Some(rest) = bytes.checked_sub(cost(ch)) else {
            return &text[i + ch.len_utf8()..];
        };
        bytes = rest;
    }
    text
}

fn evidence(text: &str, budget: usize) -> String {
    const GAP: &str = "\n[...]\n";
    let available = budget.saturating_sub(2 * GAP.chars().map(cost).sum::<usize>());
    let head = prefix(text, available / 2);
    let tail = suffix(&text[head.len()..], available / 4);
    let mut left = available / 4;
    let mut causes = Vec::new();
    // Keep the deepest cause first when space is tight. Display records in
    // file order, even when a long trace separates nested exceptions.
    let mut start = text.len();
    for line in text.split_inclusive('\n').rev() {
        start -= line.len();
        if start + line.len() <= head.len() || start >= text.len() - tail.len() {
            continue;
        }
        let line = line.trim();
        if line.starts_with("Caused by:")
            || line.starts_with("Description:")
            || line.contains("Exception:")
            || line.contains("Error:")
            || line.contains("/FATAL]")
        {
            let part = prefix(line, left.saturating_sub(cost('\n')).min(768));
            if part.is_empty() {
                break;
            }
            left -= part.chars().map(cost).sum::<usize>() + cost('\n');
            causes.push(part);
        }
    }
    if causes.is_empty() {
        let tail = suffix(&text[head.len()..], available / 2);
        return format!("{head}{GAP}{tail}");
    }
    causes.reverse();
    format!("{head}{GAP}{}{GAP}{tail}", causes.join("\n"))
}

pub(super) fn report_page(
    value: &mut Value,
    instance_id: &str,
    start: Option<u32>,
    expected: Option<&str>,
) -> Result<(), String> {
    // Bind the cursor to the complete redacted window before slicing or budgeting.
    let bytes = serde_json::to_vec(&(instance_id, &*value)).map_err(|e| e.to_string())?;
    let window = crate::storage::sha256_bytes(&bytes);
    if expected.is_some_and(|id| id != window) {
        return Err("诊断窗口已变化，请丢弃旧分页并重新读取。".into());
    }
    value["windowId"] = json!(window);
    if let Some(start) = start {
        value["startChar"] = json!(start);
        if let Value::String(text) = &mut value["excerpt"] {
            *text = text.chars().skip(start as usize).collect();
        }
        value["excerptTruncated"] = json!(start > 0 || value["sourceTruncated"] == true);
    }
    Ok(())
}

/// A normal request returns the entire report if it fits, otherwise a view
/// of the fault and a cursor. Explicit pages are contiguous and lossless.
pub(super) fn report(mut value: Value, budget: usize, original: usize) -> Option<String> {
    let Value::String(text) = value.get_mut("excerpt")?.take() else {
        return None;
    };
    value["excerpt"] = json!("");
    value["excerptTruncated"] = json!(true);
    value["originalBytes"] = json!(original);
    let requested = value["startChar"].as_u64();
    value["nextStartChar"] = json!(0);
    let room = budget.checked_sub(embedded_bytes(&value.to_string()) + 20)?;
    if room < 64 {
        return None;
    }
    let part = if let Some(start) = requested {
        let part = prefix(&text, room);
        value["nextStartChar"] = json!(start + part.chars().count() as u64);
        part.to_owned()
    } else {
        evidence(&text, room)
    };
    value["excerpt"] = Value::String(part);
    let result = value.to_string();
    (embedded_bytes(&result) <= budget).then_some(result)
}

/// The newest records must survive a small multi-tool budget. A cursor
/// points just before the records actually sent, never the requested count.
pub(super) fn log_page(mut value: Value, budget: usize) -> Option<String> {
    let Value::Array(items) = value.get_mut("lines")?.take() else {
        return None;
    };
    let end = value["nextBeforeLine"].as_u64().unwrap_or(0) as usize + items.len();
    value["lines"] = json!([]);
    value["truncated"] = json!(true);
    value["nextBeforeLine"] = json!(end);
    let mut left = budget.checked_sub(embedded_bytes(&value.to_string()) + 64)?;
    let mut page = Vec::new();
    for mut item in items.into_iter().rev() {
        let bytes = embedded_bytes(&item.to_string()) + 1;
        if bytes > left {
            if page.is_empty() {
                let Value::String(message) = item.get_mut("message")?.take() else {
                    return None;
                };
                item["message"] = json!("");
                let room = left.checked_sub(embedded_bytes(&item.to_string()))?;
                let part = suffix(&message, room);
                if part.is_empty() {
                    return None;
                }
                value["nextBeforeChar"] =
                    json!(message[..message.len() - part.len()].chars().count());
                item["message"] = json!(part);
                page.push(item);
            }
            break;
        }
        left -= bytes;
        page.push(item);
    }
    page.reverse();
    let next = end - page.len() + usize::from(value.get("nextBeforeChar").is_some());
    value["nextBeforeLine"] = json!(next);
    value["returnedLines"] = json!(page.len());
    value["lines"] = Value::Array(page);
    let result = value.to_string();
    (embedded_bytes(&result) <= budget).then_some(result)
}
