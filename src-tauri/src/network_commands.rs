//! The proxy settings: testing a connection, finding a local proxy, saving its password.

use crate::{
    errors::network::Error,
    network::{Credentials, Endpoint, Settings, draft_endpoint, get_credentials},
};
use std::net::Ipv4Addr;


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

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DetectedProxy {
    pub(crate) scheme: String,
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) source: String,
    pub(crate) label: String,
    pub(crate) url: String,
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalProxyReport {
    pub(crate) system_proxy: Option<DetectedProxy>,
    pub(crate) auto_config_url: Option<String>,
    pub(crate) candidates: Vec<DetectedProxy>,
}

/// Ports that local proxy programs listen on by default. A hit is shown by its address alone:
/// the launcher does not name the program.
pub(crate) const LOCAL_PROXY_PORTS: &[u16] = &[7890, 7897, 7891, 10809, 10808, 2081, 20171, 1081, 1087, 8118, 8888, 3128];

pub(crate) fn parse_proxy_uri(raw: &str) -> Option<Endpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = reqwest::Url::parse(&candidate).ok()?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    let port = parsed.port_or_known_default()?;
    Endpoint::parse(scheme, host, port).ok()
}

pub(crate) fn parse_windows_proxy_server(raw: &str) -> Option<Endpoint> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return parse_proxy_uri(trimmed);
    }
    let mut https_entry: Option<&str> = None;
    let mut http_entry: Option<&str> = None;
    let mut fallback_entry: Option<&str> = None;
    for part in trimmed.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some((proto, addr)) = part.split_once('=') {
            match proto.trim().to_ascii_lowercase().as_str() {
                "https" => https_entry = Some(addr.trim()),
                "http" => http_entry = Some(addr.trim()),
                _ => {}
            }
        } else if fallback_entry.is_none() {
            fallback_entry = Some(part);
        }
    }
    for entry in [https_entry, http_entry, fallback_entry].into_iter().flatten() {
        if let Some(endpoint) = parse_proxy_uri(entry) {
            return Some(endpoint);
        }
    }
    None
}

pub(crate) fn sanitize_pac_url(raw: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    let mut sanitized = format!("{}://{host}", parsed.scheme());
    if let Some(port) = parsed.port() {
        sanitized.push_str(&format!(":{port}"));
    }
    sanitized.push_str(parsed.path());
    Some(sanitized)
}

pub(crate) fn detected_from_endpoint(endpoint: Endpoint, source: &str, label: &str) -> DetectedProxy {
    let url = endpoint.url();
    DetectedProxy {
        host: endpoint.editable_host(),
        scheme: endpoint.scheme,
        port: endpoint.port,
        source: source.into(),
        label: label.into(),
        url,
    }
}

pub(crate) fn detect_env_proxies<F>(getenv: F) -> Vec<DetectedProxy>
where
    F: Fn(&str) -> Option<String>,
{
    let mut found = Vec::new();
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        let Some(raw) = getenv(key) else { continue };
        let Some(endpoint) = parse_proxy_uri(&raw) else { continue };
        let item = detected_from_endpoint(endpoint, "environment", key);
        if !found.iter().any(|existing: &DetectedProxy| existing.url == item.url) {
            found.push(item);
        }
    }
    found
}

#[cfg(windows)]
pub(crate) fn read_windows_system_proxy() -> (Option<DetectedProxy>, Option<String>) {
    use std::ffi::c_void;

    #[repr(C)]
    struct WinHttpCurrentUserIeProxyConfig {
        f_auto_detect: i32,
        lpsz_auto_config_url: *mut u16,
        lpsz_proxy: *mut u16,
        lpsz_proxy_bypass: *mut u16,
    }

    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpGetIEProxyConfigForCurrentUser(
            p_proxy_config: *mut WinHttpCurrentUserIeProxyConfig,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalFree(hmem: *mut c_void) -> *mut c_void;
    }

    unsafe fn take_pwstr(ptr: *mut u16) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while len < 4096 && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        GlobalFree(ptr.cast());
        Some(text)
    }

    let mut cfg = WinHttpCurrentUserIeProxyConfig {
        f_auto_detect: 0,
        lpsz_auto_config_url: std::ptr::null_mut(),
        lpsz_proxy: std::ptr::null_mut(),
        lpsz_proxy_bypass: std::ptr::null_mut(),
    };
    let ok = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut cfg) };
    if ok == 0 {
        return (None, None);
    }
    let pac_raw = unsafe { take_pwstr(cfg.lpsz_auto_config_url) };
    let proxy_raw = unsafe { take_pwstr(cfg.lpsz_proxy) };
    let _bypass = unsafe { take_pwstr(cfg.lpsz_proxy_bypass) };

    let system_proxy = proxy_raw
        .as_deref()
        .and_then(parse_windows_proxy_server)
        .map(|endpoint| detected_from_endpoint(endpoint, "windowsSystem", "Windows"));
    let auto_config_url = pac_raw.as_deref().and_then(sanitize_pac_url);
    (system_proxy, auto_config_url)
}

#[cfg(not(windows))]
pub(crate) fn read_windows_system_proxy() -> (Option<DetectedProxy>, Option<String>) {
    (None, None)
}

pub(crate) async fn probe_local_http_proxy(port: u16) -> Option<Endpoint> {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    let mut stream = tokio::time::timeout(
        Duration::from_millis(180),
        TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .ok()?
    .ok()?;
    // A CONNECT to a closed loopback port is the cheapest request that only a
    // forward proxy answers as a proxy. An ordinary origin server answers
    // 400/404/405/501, which must not be mistaken for a proxy, as it would
    // break every later manifest, asset and assistant request through it.
    let request = b"CONNECT 127.0.0.1:1 HTTP/1.1\r\nHost: 127.0.0.1:1\r\nProxy-Connection: close\r\nConnection: close\r\n\r\n";
    tokio::time::timeout(Duration::from_millis(180), stream.write_all(request))
        .await
        .ok()?
        .ok()?;
    let mut buf = [0u8; 128];
    let n = tokio::time::timeout(Duration::from_millis(220), stream.read(&mut buf))
        .await
        .ok()?
        .ok()?;
    let status = proxy_connect_status(&buf[..n])?;
    proxy_connect_status_is_proxy(status)
        .then(|| Endpoint::parse("http", "127.0.0.1", port).ok())
        .flatten()
}

/// The status code of a proxy's CONNECT reply. A non-HTTP listener, a
/// malformed status line and HTTP/2 or later are all "not a probe answer".
pub(crate) fn proxy_connect_status(reply: &[u8]) -> Option<u16> {
    let line = reply.split(|byte| matches!(byte, b'\r' | b'\n')).next()?;
    let mut fields = line.split(|byte| *byte == b' ').filter(|field| !field.is_empty());
    let version = fields.next()?;
    if !version.eq_ignore_ascii_case(b"HTTP/1.1") && !version.eq_ignore_ascii_case(b"HTTP/1.0") {
        return None;
    }
    let status = fields.next()?;
    if status.len() != 3 || !status.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(status).ok()?.parse().ok()
}

/// Only a forward proxy's CONNECT outcome counts: it either authenticated,
/// could not reach the deliberately closed target, or established the tunnel.
/// An origin server answers 400/403/404/405/501, which is not evidence.
pub(crate) fn proxy_connect_status_is_proxy(status: u16) -> bool {
    matches!(status, 200 | 407 | 502 | 503 | 504)
}

pub(crate) async fn detect_local_proxies_inner(exclude_ports: &[u16]) -> LocalProxyReport {
    let (system_proxy, auto_config_url) =
        tokio::task::spawn_blocking(read_windows_system_proxy)
            .await
            .unwrap_or((None, None));
    let env_proxies = detect_env_proxies(|key| std::env::var(key).ok());

    let mut handles = Vec::new();
    for &port in LOCAL_PROXY_PORTS {
        if exclude_ports.contains(&port) {
            continue;
        }
        handles.push(tokio::spawn(async move { probe_local_http_proxy(port).await }));
    }

    let mut candidates = Vec::new();
    if let Some(sys) = &system_proxy {
        candidates.push(sys.clone());
    }
    for env_proxy in env_proxies {
        if !candidates.iter().any(|c| c.url == env_proxy.url) {
            candidates.push(env_proxy);
        }
    }
    for handle in handles {
        if let Ok(Some(endpoint)) = handle.await {
            let item = detected_from_endpoint(endpoint, "localPort", "");
            if !candidates.iter().any(|c| c.url == item.url) {
                candidates.push(item);
            }
        }
    }

    LocalProxyReport {
        system_proxy,
        auto_config_url,
        candidates,
    }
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
