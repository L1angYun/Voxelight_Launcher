//! Built-in BYO-API assistant and opt-in localhost-only MCP server.

pub(crate) mod approval;
mod child_budget;
mod compact;
mod connection;
mod controls;
mod delegation;
mod diagnostics;
pub(crate) mod profiles;
pub(crate) mod session;
mod replay;
pub(crate) mod llm;
pub(crate) mod mcp;
pub(crate) mod tools;

use crate::{
    errors::{expected, AppResult},
    models::Config,
    processes::GameRegistry,
    server_manager::ServerRegistry,
    storage::LauncherState,
};
use serde::Serialize;
use std::sync::Arc;
use tauri::State;

pub use mcp::{McpService, McpStatus};

pub(crate) const ASSISTANT_SECRET_KEY: &str = "assistant_api_key";
pub(crate) const ASSISTANT_API_KEY_REQUIRED: &str = "请先在「设置 → Lumen 与 MCP」中保存你的 AI API Key";
pub(crate) const ASSISTANT_API_KEY_UNCONFIRMED: &str = "请先确认是否将已保存的 API Key 用于当前助手地址";
pub(crate) const ASSISTANT_MODEL_REQUIRED: &str = "请先在「设置 → Lumen 与 MCP」中填写模型名称";
pub(crate) const ASSISTANT_INVALID_BASE_URL: &str = "助手 API 地址必须为 HTTPS 网址，或本机回环 HTTP（127.0.0.1 / localhost）";
pub(crate) const ASSISTANT_PROVIDER_ERROR: &str = "AI 服务请求失败";
pub(crate) const ASSISTANT_REPLY_TRUNCATED: &str = "assistant.replyTruncated";
pub(crate) const ASSISTANT_TEXT_TOOL_CALL: &str = "assistant.textToolCall";
pub(crate) const ASSISTANT_EMPTY_REPLY: &str = "assistant.emptyReply";
pub(crate) const ASSISTANT_EMPTY_MESSAGE: &str = "请输入消息内容";

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantStatus {
    pub profile_id: String,
    pub default_confirmation: Option<profiles::DefaultConfirmation>,
    pub legacy_recovery: bool,
    pub cleanup_pending: bool,
    pub retirement_needs_review: bool,
    pub retirement_profile_id: Option<String>,
    pub legacy_key_origin: Option<String>,
    pub not_ready_reason: Option<&'static str>,
    pub recovery_effort: Option<profiles::Effort>,
    pub revision: u64,
    pub allowed: Vec<profiles::Effort>,
    pub default_label: Option<String>,
    /// Whether the saved key belongs to the saved API address.
    pub api_key_configured: bool,
    pub api_key_unconfirmed: bool,
    pub api_key_unreadable: bool,
    /// The origin the saved key belongs to, and is only ever sent to.
    pub api_key_endpoint: Option<String>,
    pub provider: String,
    pub base_url: String,
    pub effective_base_url: String,
    pub model: String,
    pub permission: String,
    pub proactive: bool,
    pub loopback_endpoint: bool,
    pub ready: bool,
    /// A fresh interactive root can offer delegation. Actual calls are recorded in traces.
    pub can_delegate: bool,
    pub mcp: McpStatus,
    pub tools: Vec<tools::ToolSummary>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantModelList {
    pub endpoint: String,
    pub models: Vec<AssistantModelInfo>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantModelInfo {
    pub id: String,
    pub name: Option<String>,
    pub owned_by: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantConnectionReport {
    pub ok: bool,
    /// None when the probe stopped before sending a request.
    pub reachable: Option<bool>,
    pub field_accepted: Option<bool>,
    pub signal_observed: bool,
    pub tool_result_submitted: bool,
    pub tool_exchange_verified: bool,
    pub baseline_accepted: Option<bool>,
    pub endpoint: String,
    pub model: String,
    pub answered_model: Option<String>,
    pub latency_ms: Option<u64>,
    pub listed: Option<bool>,
    pub tools: bool,
    pub failure: Option<AssistantFailure>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantFailure {
    pub kind: String,
    pub status: Option<u16>,
    pub message: String,
}

pub(crate) fn is_loopback_url(url: &reqwest::Url) -> bool {
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    )
}

pub(crate) fn validate_base_url(raw: &str) -> Result<reqwest::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 512 || raw.chars().any(char::is_control) {
        return Err(ASSISTANT_INVALID_BASE_URL.into());
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| ASSISTANT_INVALID_BASE_URL.to_owned())?;
    if trimmed.contains('\\') || trimmed.split_once("://").is_none_or(|(_, rest)| {
        let authority = rest.split('/').next().unwrap_or_default();
        authority.is_empty() || authority.contains('@')
    }) || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.host_str().is_none()
    {
        return Err(ASSISTANT_INVALID_BASE_URL.into());
    }
    let valid_scheme = match parsed.scheme() {
        "https" => true,
        "http" => is_loopback_url(&parsed),
        _ => false,
    };
    if !valid_scheme {
        return Err(ASSISTANT_INVALID_BASE_URL.into());
    }
    Ok(parsed)
}

/// Legacy record, read only during migration or explicit recovery.
#[derive(serde::Deserialize)]
#[cfg_attr(test, derive(Serialize))]
struct SavedKey {
    endpoint: String,
    key: String,
}

const ASSISTANT_CONFIG_BUSY: &str = "已有安装或启动准备任务运行，请等待完成后修改配置";
pub(crate) static KEY_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
fn endpoint_origin(provider: &str, base_url: &str) -> Result<String, String> {
    validate_base_url(&llm::effective_base_url(provider, base_url))
        .map(|url| url.origin().ascii_serialization())
}

/// Write an old-format fixture for migration and reset tests.
#[cfg(test)]
pub(crate) fn save_key(
    data_dir: &std::path::Path,
    provider: &str,
    base_url: &str,
    key: &str,
) -> Result<(), String> {
    let record = if key.is_empty() {
        String::new()
    } else {
        let endpoint = endpoint_origin(provider, base_url)?;
        serde_json::to_string(&SavedKey { endpoint, key: key.to_owned() })
            .map_err(|_| "API Key 格式无效".to_owned())?
    };
    crate::secrets::save_service_secret(data_dir, ASSISTANT_SECRET_KEY, &record)
}

fn validate_provider(provider: &str) -> Result<(), String> {
    if !matches!(provider, "openai" | "anthropic") {
        return Err("助手服务提供商无效".into());
    }
    Ok(())
}

pub(crate) fn validate_config(config: &Config) -> Result<(), String> {
    validate_provider(&config.assistant_provider)?;
    if !matches!(
        config.assistant_permission.as_str(),
        "readOnly" | "controlled" | "fullAccess"
    ) {
        return Err("助手权限级别无效".into());
    }
    if config.assistant_mcp_port < 1024 {
        return Err("MCP 端口需要在 1024–65535 之间".into());
    }
    if config.assistant_model.chars().count() > 200
        || config.assistant_model.chars().any(char::is_control)
    {
        return Err("模型名称无效".into());
    }
    if !config.assistant_base_url.is_empty() {
        validate_base_url(&config.assistant_base_url)?;
    }
    Ok(())
}

fn build_status(state: &LauncherState, mcp: &McpService) -> Result<AssistantStatus, String> {
    let list = profiles::list(state)?;
    let config = state.snapshot()?.config;
    let profile = list.config.default_profile()?;
    let status = list.statuses.into_iter().find(|s| s.id == profile.id).ok_or("assistant.invalidProfile")?;
    let local = status.key_state == "local";
    let permission = tools::PermissionTier::parse(&config.assistant_permission);
    let legacy_key_origin = list.legacy.as_ref().and_then(|key| key.key_origin.clone());
    let legacy = list.legacy.filter(|_| !local && status.key_state == "missing");
    let recovery = legacy.as_ref().map(|key| key.key_state.as_str());
    let supports_tools = controls::supports_tools(profile);
    Ok(AssistantStatus {
        profile_id: profile.id.clone(),
        default_confirmation: list.default_confirmation,
        legacy_recovery: recovery.is_some(),
        cleanup_pending: list.cleanup_pending,
        retirement_needs_review: list.retirement_needs_review,
        retirement_profile_id: list.retirement_profile_id,
        legacy_key_origin,
        not_ready_reason: status.not_ready_reason,
        recovery_effort: status.recovery_effort,
        revision: profile.revision,
        allowed: status.allowed,
        default_label: status.default_label,
        api_key_configured: status.key_state == "bound",
        api_key_unconfirmed: status.key_state == "unconfirmed" || recovery == Some("unconfirmed"),
        api_key_unreadable: status.key_state == "unreadable" || recovery == Some("unreadable"),
        // The existing Settings notice can also clear an unmatched legacy
        // record. A matching record uses the explicit confirmation notice.
        api_key_endpoint: status.key_origin.or_else(|| {
            legacy.as_ref().filter(|key| key.key_state == "elsewhere")
                .and_then(|key| key.key_origin.clone())
        }),
        provider: profile.route.style().to_owned(),
        base_url: profile.route.base_url().to_owned(),
        effective_base_url: profile.route.base_url().to_owned(),
        model: profile.model.clone(),
        ready: status.ready,
        can_delegate: status.ready && supports_tools && child_budget::enabled(profile),
        loopback_endpoint: local,
        permission: permission.as_str().to_owned(),
        proactive: config.assistant_proactive,
        mcp: mcp.status(config.assistant_mcp_port),
        tools: if supports_tools { tools::summaries(permission) } else { Vec::new() },
    })
}

#[tauri::command]
pub fn get_assistant_status(
    state: State<'_, Arc<LauncherState>>,
    mcp: State<'_, Arc<McpService>>,
) -> AppResult<AssistantStatus> {
    build_status(&state, &mcp).map_err(expected)
}

#[tauri::command]
pub fn list_assistant_profiles(state: State<'_, Arc<LauncherState>>) -> AppResult<profiles::ProfileList> {
    profiles::list(&state).map_err(expected)
}

#[tauri::command]
pub fn edit_assistant_profile(
    state: State<'_, Arc<LauncherState>>,
    change: profiles::Change,
) -> AppResult<profiles::ProfileList> {
    profiles::edit(&state, change).map_err(expected)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileTarget {
    id: String,
    revision: u64,
    route: Option<profiles::Route>,
    model: Option<String>,
}

impl ProfileTarget {
    fn resolve(self, state: &LauncherState) -> Result<profiles::Snapshot, String> {
        match (self.route, self.model) {
            (Some(route), Some(model)) => profiles::draft(state, &self.id, self.revision, route, model),
            (None, None) => profiles::snapshot(state, &self.id, self.revision),
            _ => Err("assistant.invalidProfile".into()),
        }
    }
}

#[tauri::command]
pub async fn list_assistant_models(
    state: State<'_, Arc<LauncherState>>,
    target: ProfileTarget,
) -> AppResult<AssistantModelList> {
    connection::list_models(&state, &target.resolve(&state).map_err(expected)?).await
}

#[tauri::command]
pub async fn test_assistant_connection(
    state: State<'_, Arc<LauncherState>>,
    target: ProfileTarget,
) -> AppResult<AssistantConnectionReport> {
    connection::test_connection(&state, &target.resolve(&state).map_err(expected)?).await
}

#[tauri::command]
pub fn open_assistant_session(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<LauncherState>>,
    profile_id: String,
    revision: u64,
    continue_with_recap: Option<bool>,
    wake: Option<bool>,
    use_auto: Option<bool>,
) -> AppResult<String> {
    if continue_with_recap == Some(true) { return Err(expected("assistant.recapUnavailable")); }
    let snapshot = profiles::snapshot(&state, &profile_id, revision).map_err(expected)?;
    snapshot.check(&state).map_err(expected)?;
    state.lumen.open_with(window.label(), snapshot, wake.unwrap_or(false), use_auto.unwrap_or(false)).map_err(expected)
}

#[tauri::command]
pub fn get_assistant_reasoning(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<LauncherState>>,
    session_id: String,
    step_id: String,
) -> AppResult<Option<String>> {
    state.lumen.reasoning(window.label(), &session_id, &step_id).map_err(expected)
}

#[tauri::command]
pub fn cancel_assistant_session(
    window: tauri::WebviewWindow,
    state: State<'_, Arc<LauncherState>>,
    session_id: String,
) -> AppResult<()> {
    state.lumen.cancel(window.label(), &session_id).map_err(expected)
}

async fn dispatch(
    window: tauri::WebviewWindow,
    input: session::Input,
    request_id: Option<String>,
    stream_id: Option<String>,
) -> AppResult<session::Reply> {
    use tauri::Manager;
    let state = window.state::<Arc<LauncherState>>();
    let shared = state.inner().clone();
    shared
        .request_ledger
        .once(request_id.as_deref(), async {
            let mcp = window.state::<Arc<McpService>>().status(0);
            let ctx = tools::ToolContext {
                state: shared.clone(),
                games: shared.games.clone(),
                servers: window.state::<Arc<ServerRegistry>>().inner().clone(),
                app: Some(window.app_handle().clone()),
                mcp_port: mcp.running.then_some(mcp.port),
                mcp_session: None,
                turn: None,
            };
            shared.lumen.run_with_stream(window.label(), &ctx, input, stream_id).await.map_err(expected)
        })
        .await
}

#[tauri::command]
pub async fn assistant_chat(
    window: tauri::WebviewWindow,
    request: session::Start,
    request_id: Option<String>,
    stream_id: Option<String>,
) -> AppResult<session::Reply> {
    dispatch(window, session::Input::Start(request), request_id, stream_id).await
}

#[tauri::command]
pub async fn resume_assistant_turn(
    window: tauri::WebviewWindow,
    request: session::Resume,
    request_id: Option<String>,
    stream_id: Option<String>,
) -> AppResult<session::Reply> {
    dispatch(window, session::Input::Resume(request), request_id, stream_id).await
}

#[tauri::command]
pub async fn retry_assistant_answer(
    window: tauri::WebviewWindow,
    request: session::Retry,
    request_id: Option<String>,
    stream_id: Option<String>,
) -> AppResult<session::Reply> {
    dispatch(window, session::Input::Retry(request), request_id, stream_id).await
}

#[tauri::command]
pub async fn assistant_wake(
    window: tauri::WebviewWindow,
    request: session::Start,
    request_id: Option<String>,
    stream_id: Option<String>,
) -> AppResult<session::Reply> {
    dispatch(window, session::Input::Wake(request), request_id, stream_id).await
}

#[cfg(test)]
async fn run_chat(
    ctx: &tools::ToolContext,
    request: llm::AssistantTurnRequest,
) -> AppResult<llm::AssistantTurnResponse> {
    llm::run_turn(ctx, request).await.map_err(expected)
}

#[tauri::command]
pub async fn start_mcp_server(
    app: tauri::AppHandle,
    state: State<'_, Arc<LauncherState>>,
    games: State<'_, Arc<GameRegistry>>,
    servers: State<'_, Arc<ServerRegistry>>,
    mcp: State<'_, Arc<McpService>>,
    port: Option<u16>,
    request_id: Option<String>,
) -> AppResult<McpStatus> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let config_port = state.snapshot().map_err(expected)?.config.assistant_mcp_port;
            let target_port = port.unwrap_or(config_port);
            if target_port < 1024 {
                return Err(expected("MCP 端口需要在 1024–65535 之间"));
            }
            let ctx = tools::ToolContext {
                state: state.inner().clone(),
                games: games.inner().clone(),
                servers: servers.inner().clone(),
                app: Some(app),
                mcp_port: Some(target_port),
                mcp_session: None, turn: None,
            };
            mcp.start(ctx, target_port, tokio::runtime::Handle::current())
                .map_err(expected)
        })
        .await
}

#[tauri::command]
pub fn stop_mcp_server(
    state: State<'_, Arc<LauncherState>>,
    mcp: State<'_, Arc<McpService>>,
) -> AppResult<McpStatus> {
    mcp.stop();
    let default_port = state.snapshot().map_err(expected)?.config.assistant_mcp_port;
    Ok(mcp.status(default_port))
}

#[tauri::command]
pub fn rotate_mcp_token(mcp: State<'_, Arc<McpService>>) -> AppResult<McpStatus> {
    mcp.rotate_token().map_err(expected)
}

#[tauri::command]
pub fn get_mcp_token(mcp: State<'_, Arc<McpService>>) -> AppResult<Option<String>> {
    Ok(mcp.token())
}

#[cfg(test)]
mod tests;
