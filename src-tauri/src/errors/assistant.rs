//! What the assistant and its tool server can report.

pub(crate) const ASSISTANT_API_KEY_REQUIRED: &str = "请先在「设置 → Lumen 与 MCP」中保存你的 AI API Key";
pub(crate) const ASSISTANT_API_KEY_UNCONFIRMED: &str = "请先确认是否将已保存的 API Key 用于当前助手地址";
pub(crate) const ASSISTANT_MODEL_REQUIRED: &str = "请先在「设置 → Lumen 与 MCP」中填写模型名称";
pub(crate) const ASSISTANT_INVALID_BASE_URL: &str = "助手 API 地址必须为 HTTPS 网址，或本机回环 HTTP（127.0.0.1 / localhost）";
pub(crate) const ASSISTANT_PROVIDER_ERROR: &str = "AI 服务请求失败";
pub(crate) const ASSISTANT_REPLY_TRUNCATED: &str = "assistant.replyTruncated";
pub(crate) const ASSISTANT_TEXT_TOOL_CALL: &str = "assistant.textToolCall";
pub(crate) const ASSISTANT_EMPTY_REPLY: &str = "assistant.emptyReply";
pub(crate) const ASSISTANT_EMPTY_MESSAGE: &str = "请输入消息内容";

pub(crate) fn classify_failure(status: Option<u16>, message: &str) -> &'static str {
    let text = message.to_ascii_lowercase();
    let has = |terms: &[&str]| terms.iter().any(|term| text.contains(term));
    if has(&[
        "insufficient balance", "insufficient_balance", "insufficient funds",
        "quota", "credit", "余额", "欠费", "额度不足",
    ]) {
        return "balance";
    }
    let Some(status) = status else {
        return if has(&["api key", "密钥"]) {
            "unauthorized"
        } else if has(&["timed out", "timeout", "超时"]) {
            "timeout"
        } else if text.is_empty() || has(&[
            "dns", "connect", "reset", "tls", "certificate", "proxy", "network",
            "request", "response body", "builder error", "网络", "连接", "代理",
        ]) {
            "network"
        } else {
            "invalidResponse"
        };
    };
    if status == 400
        && has(&["tool", "function calling", "function_call", "function-calling", "工具", "函数调用"])
        && has(&[
            "not support", "n't support", "unsupported", "no support", "not allowed",
            "not available", "not enabled", "unavailable", "不支持",
        ])
    {
        return "tools";
    }
    if matches!(status, 400 | 404 | 422)
        && (has(&[
            "model_not_found", "model not found", "does not exist", "model not exist",
            "supported api model names", "invalid model", "invalid_model", "unknown model",
            "no endpoints found", "not a valid model", "model:", "模型",
        ]) || (text.contains("model") && has(&["not found", "not available", "unsupported", "not supported"])))
    {
        return "model";
    }
    if (200..300).contains(&status) && (text.trim_start().starts_with('<') || has(&["invalid json", "not json"])) {
        return "address";
    }
    // Specific statuses take priority over their class.
    [
        (401..=401, "unauthorized"),
        (402..=402, "balance"),
        (403..=403, "forbidden"),
        (404..=405, "address"),
        (429..=429, "rateLimited"),
        (300..=399, "address"),
        (400..=499, "badRequest"),
        (500..=599, "server"),
    ]
        .into_iter()
        .find_map(|(range, kind)| range.contains(&status).then_some(kind))
        .unwrap_or("invalidResponse")
}

pub(crate) const MCP_NOT_RUNNING: &str = "MCP 服务尚未启动";
/// Prefix of the MCP server's own failures (locks, socket setup, threads).
pub(crate) const MCP_FAILED: &str = "MCP 服务内部错误：";
pub(crate) const BIND_FAILED_PREFIX: &str = "无法在 127.0.0.1:";
pub(crate) const BIND_FAILED_INFIX: &str = " 启动 MCP 服务：";

/// The message for a port the MCP server cannot bind: in use, or reserved by Windows.
pub(crate) fn bind_failed(port: u16, error: &std::io::Error) -> String {
    format!("{BIND_FAILED_PREFIX}{port}{BIND_FAILED_INFIX}{error}")
}

/// The port named by a `bind_failed` message.
pub(crate) fn unavailable_port(detail: &str) -> Option<u16> {
    let (port, _) = detail
        .strip_prefix(BIND_FAILED_PREFIX)?
        .split_once(BIND_FAILED_INFIX)?;
    port.parse().ok()
}
