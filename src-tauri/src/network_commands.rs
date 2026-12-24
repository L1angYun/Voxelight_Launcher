//! The proxy settings: testing a connection, finding a local proxy, saving its password.

use crate::{
    errors::network::Error,
    network::{Credentials, Settings, draft_endpoint, get_credentials},
    proxy_detection::{LocalProxyReport, detect_local_proxies_inner},
};

pub(crate) type Shared<'a> = tauri::State<'a, std::sync::Arc<crate::state::LauncherState>>;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProxyTestResult {
    latency_ms: u64,
}

#[tauri::command]
pub(crate) async fn test_proxy_connection(
    state: Shared<'_>,
    proxy_mode: String,
    proxy_scheme: String,
    proxy_host: String,
    proxy_port: u16,
) -> crate::errors::AppResult<ProxyTestResult> {
    test_proxy_connection_inner(&state, &proxy_mode, &proxy_scheme, &proxy_host, proxy_port).await
}

pub(crate) async fn test_proxy_connection_inner(
    state: &crate::state::LauncherState,
    proxy_mode: &str,
    proxy_scheme: &str,
    proxy_host: &str,
    proxy_port: u16,
) -> crate::errors::AppResult<ProxyTestResult> {
    use std::time::Duration;
    let settings = Settings::parse(proxy_mode, proxy_scheme, proxy_host.trim(), proxy_port)?;
    let builder = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8));
    // Only the saved address can hold credentials. A record left under an
    // abandoned address (its deletion failed) is never sent again.
    let saved = draft_endpoint(&state.snapshot()?.config);
    let credentials = match settings.endpoint() {
        Some(endpoint) if saved.as_ref() == Some(endpoint) => get_credentials(&state.data_dir, endpoint)?,
        _ => None,
    };
    let client = settings
        .apply(builder, credentials.as_ref())?
        .build()
        .map_err(|_| Error::Connection)?;
    // The probe target goes through the same allowlist as every other request.
    crate::sources::trusted_url(crate::sources::MANIFEST_URL).map_err(|_| Error::Connection)?;
    let url = reqwest::Url::parse(crate::sources::MANIFEST_URL).map_err(|_| Error::Connection)?;
    let latency = crate::source_select::probe_manifest(&client, url, Duration::from_secs(8)).await?;
    Ok(ProxyTestResult {
        latency_ms: latency.as_millis().min(u128::from(u64::MAX)) as u64,
    })
}

#[tauri::command]
pub(crate) async fn detect_local_proxies(
    mcp: tauri::State<'_, std::sync::Arc<crate::assistant::McpService>>,
) -> crate::errors::AppResult<LocalProxyReport> {
    let mcp_status = mcp.status(0);
    let exclude = if mcp_status.running {
        vec![mcp_status.port]
    } else {
        Vec::new()
    };
    Ok(detect_local_proxies_inner(&exclude).await)
}

#[tauri::command]
pub(crate) fn set_proxy_credentials(
    state: Shared<'_>,
    proxy_mode: String,
    proxy_scheme: String,
    proxy_host: String,
    proxy_port: u16,
    username: String,
    password: String,
) -> crate::errors::AppResult<bool> {
    set_proxy_credentials_inner(&state, &proxy_mode, &proxy_scheme, &proxy_host, proxy_port, username, password)
}

pub(crate) fn set_proxy_credentials_inner(
    state: &crate::state::LauncherState,
    proxy_mode: &str,
    proxy_scheme: &str,
    proxy_host: &str,
    proxy_port: u16,
    username: String,
    password: String,
) -> crate::errors::AppResult<bool> {
    let _operation = state
        .operation
        .try_lock()
        .map_err(|_| crate::errors::AppError::new("config.busy"))?;
    let submitted = Settings::parse(proxy_mode, proxy_scheme, proxy_host.trim(), proxy_port)?;
    let saved = Settings::from_config(&state.snapshot()?.config)?;
    let configured = store_endpoint_credentials(&state.data_dir, &submitted, &saved, username, password)?;
    state.source_settings_changed.store(true, std::sync::atomic::Ordering::Release);
    Ok(configured)
}

pub(crate) fn store_endpoint_credentials(
    data_dir: &std::path::Path,
    submitted: &Settings,
    saved: &Settings,
    username: String,
    password: String,
) -> Result<bool, Error> {
    let endpoint = submitted
        .endpoint()
        .filter(|value| Some(*value) == saved.endpoint())
        .ok_or(Error::SaveEndpointFirst)?;
    let payload = if username.is_empty() && password.is_empty() {
        String::new()
    } else {
        serde_json::to_string(&Credentials::new(username, password)?)
            .map_err(|_| Error::InvalidCredentials)?
    };
    crate::secrets::save_service_secret(data_dir, &endpoint.credential_key(), &payload)
        .map_err(|_| Error::InvalidCredentials)?;
    Ok(!payload.is_empty())
}

#[cfg(test)]
mod tests {
    use crate::proxy_detection::detect_env_proxies;
    use super::*;

    #[test]
    fn detected_ipv6_proxy_can_be_saved_as_custom() {
        let proxies = detect_env_proxies(|name| (name == "HTTPS_PROXY").then(|| "http://[::1]:8080".into()));
        let detected = &proxies[0];
        assert_eq!(detected.host, "[::1]");
        let saved = Settings::parse("custom", &detected.scheme, &detected.host, detected.port).unwrap();
        assert_eq!(saved.endpoint().unwrap().url(), detected.url);
    }
}
