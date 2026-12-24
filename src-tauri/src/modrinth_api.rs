//! Asking Modrinth, with its limits kept.

use crate::{
    errors::resources::{MODRINTH_NOT_FOUND, MODRINTH_RATE_LIMITED, MODRINTH_READ_FAILED, MODRINTH_UNREACHABLE},
    resource_request::identifier, state::LauncherState, version_context::MAX_METADATA_BYTES,
};
use serde::{Deserialize, de::DeserializeOwned};
use std::time::Duration;
use futures_util::StreamExt;

pub(crate) const API: &str = "https://api.modrinth.com/v2";

#[derive(Deserialize)]
pub(crate) struct Project {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) project_type: String,
    #[serde(default)]
    pub(crate) slug: Option<String>,
    #[serde(default)]
    pub(crate) description: Option<String>,
    #[serde(default)]
    pub(crate) icon_url: Option<String>,
    #[serde(default)]
    pub(crate) downloads: Option<u64>,
    #[serde(default)]
    pub(crate) author: Option<String>,
    #[serde(default)]
    pub(crate) external_url: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Version {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) version_type: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) version_number: String,
    #[serde(default)]
    pub(crate) project_id: String,
    #[serde(default)]
    pub(crate) date_published: String,
    pub(crate) game_versions: Vec<String>,
    #[serde(default)]
    pub(crate) loaders: Vec<String>,
    #[serde(default)]
    pub(crate) dependencies: Vec<Dependency>,
    #[serde(default)]
    pub(crate) environment: String,
    pub(crate) files: Vec<ResourceFile>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Dependency {
    pub(crate) dependency_type: String,
    pub(crate) project_id: Option<String>,
    pub(crate) version_id: Option<String>,
    #[serde(default)]
    pub(crate) file_name: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct ResourceFile {
    pub(crate) filename: String,
    pub(crate) url: String,
    pub(crate) primary: bool,
    pub(crate) size: u64,
    pub(crate) hashes: FileHashes,
}

#[derive(Clone, Deserialize)]
pub(crate) struct FileHashes {
    pub(crate) sha512: String,
}

pub(crate) fn is_zero(value: &usize) -> bool {
    *value == 0
}

pub(crate) fn cdn_url(value: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(value).map_err(|_| "Modrinth 下载地址无效")?;
    let test_http = cfg!(test) && url.scheme() == "http" && url.port().is_some();
    if (url.scheme() != "https" && !test_http)
        || url.host_str() != Some("cdn.modrinth.com")
        || (!test_http && url.port_or_known_default() != Some(443))
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("只允许从 Modrinth 官方 CDN 的 HTTPS 地址下载资源".into());
    }
    Ok(url)
}

/// Test-only service addresses for this thread: the API bases, and the address
/// the CDN host names resolve to. Production uses the constants and HTTPS checks.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct TestEndpoints {
    pub(crate) modrinth_api: String,
    pub(crate) curseforge_api: String,
    pub(crate) cdn: std::net::SocketAddr,
    /// The version the Minecraft and loader step would produce; tests of the
    /// create path use it instead of installing a game.
    pub(crate) prepared_version: Option<String>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_ENDPOINTS: std::cell::RefCell<Option<TestEndpoints>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn test_endpoints() -> Option<TestEndpoints> {
    TEST_ENDPOINTS.with(|endpoints| endpoints.borrow().clone())
}

/// The Modrinth API base.
pub(super) fn modrinth_api() -> String {
    #[cfg(test)]
    if let Some(endpoints) = test_endpoints() {
        return endpoints.modrinth_api;
    }
    API.to_owned()
}

pub(super) fn client(state: &LauncherState, download: bool) -> Result<reqwest::Client, String> {
    let redirects = if download {
        crate::request_pacing::redirect_policy(
            |next, _| cdn_url(next).is_ok(),
            "重定向过多",
            "下载地址跳转到非 Modrinth CDN",
        )
    } else {
        reqwest::redirect::Policy::none()
    };
    let builder = reqwest::Client::builder()
        .user_agent(concat!(
            "VoxelightLauncher/",
            env!("CARGO_PKG_VERSION"),
            " (Tauri desktop)"
        ))
        .connect_timeout(Duration::from_secs(20))
        .redirect(redirects);
    let builder = if download { builder } else { builder.timeout(Duration::from_secs(60)) };
    #[cfg(test)]
    let builder = match test_endpoints() {
        Some(endpoints) => builder.resolve("cdn.modrinth.com", endpoints.cdn),
        None => builder,
    };
    crate::state::for_state_builder(state, builder)?
        .build()
        .map_err(|_| "无法建立 Modrinth 网络客户端".into())
}

/// The Modrinth API origin. Discover, installs and Lumen's approval cards share its cooldown.
pub(crate) fn modrinth_origin() -> Result<String, String> {
    let base = reqwest::Url::parse(&modrinth_api()).map_err(|_| MODRINTH_UNREACHABLE)?;
    Ok(crate::sources::origin(&base))
}

/// Keeps the wait a 429 or 503 answer asks for, for every later Modrinth request. True when
/// the answer is a rate limit rather than an ordinary failure.
pub(crate) fn record_modrinth_limit(origin: &str, response: &reqwest::Response) -> bool {
    if !matches!(response.status().as_u16(), 429 | 503) {
        return false;
    }
    let failure = crate::request_pacing::HttpFailure::from_response(response);
    failure.record(origin, Duration::from_millis(500));
    failure.status == 429 || failure.retry_after.is_some_and(|delay| !delay.is_zero())
}

/// All Modrinth API requests, including pack metadata and identification POSTs,
/// observe the same server deadline before processing their own response format.
pub(crate) async fn send_modrinth(
    request: reqwest::RequestBuilder,
    unavailable: &str,
) -> Result<reqwest::Response, String> {
    let origin = modrinth_origin()?;
    if crate::request_pacing::cooldown(&origin).is_some() {
        return Err(MODRINTH_RATE_LIMITED.into());
    }
    let response = request.send().await
        .map_err(|error| crate::network::proxy_auth_code(&error)
            .unwrap_or_else(|| unavailable.into()))?;
    if response.status() == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(crate::errors::network::Error::Authentication.code().into());
    }
    if record_modrinth_limit(&origin, &response) {
        return Err(MODRINTH_RATE_LIMITED.into());
    }
    Ok(response)
}

pub(crate) async fn api_json<T: DeserializeOwned>(
    client: &reqwest::Client,
    endpoint: &str,
    query: &[(String, String)],
) -> Result<T, String> {
    let request = client.get(format!("{}/{endpoint}", modrinth_api())).query(query);
    let response = send_modrinth(request, MODRINTH_UNREACHABLE).await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(MODRINTH_NOT_FOUND.into());
    }
    if !response.status().is_success() {
        return Err(format!(
            "Modrinth 请求失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_METADATA_BYTES as u64)
    {
        return Err("Modrinth 元数据过大，已停止处理".into());
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| MODRINTH_READ_FAILED)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_METADATA_BYTES {
            return Err("Modrinth 元数据超过处理限制".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Modrinth 返回的资源信息无法解析".into())
}

pub(crate) fn primary_file(version: &Version) -> Result<&ResourceFile, String> {
    version
        .files
        .iter()
        .find(|file| file.primary)
        .or_else(|| version.files.first())
        .ok_or_else(|| "该 Modrinth 版本没有可下载文件".into())
}

pub(crate) fn compatible(version: &Version, minecraft: &str, loader: Option<&str>) -> bool {
    version.game_versions.iter().any(|v| v == minecraft)
        && loader.is_none_or(|loader| version.loaders.iter().any(|v| v == loader))
}

pub(crate) fn published_later(candidate: &str, installed: &str) -> bool {
    let parse = chrono::DateTime::parse_from_rfc3339;
    matches!((parse(candidate), parse(installed)), (Ok(new), Ok(old)) if new > old)
}

pub(crate) async fn project_versions(
    client: &reqwest::Client,
    project_id: &str,
    minecraft: &str,
    loader: Option<&str>,
) -> Result<Vec<Version>, String> {
    identifier(project_id)?;
    let mut query = vec![
        (
            "game_versions".into(),
            serde_json::json!([minecraft]).to_string(),
        ),
        ("include_changelog".into(), "false".into()),
    ];
    if let Some(loader) = loader {
        query.push(("loaders".into(), serde_json::json!([loader]).to_string()));
    }
    let mut versions: Vec<Version> =
        api_json(client, &format!("project/{project_id}/version"), &query).await?;
    versions.retain(|version| compatible(version, minecraft, loader));
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(versions)
}
