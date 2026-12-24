//! Fetching metadata from the official address and its mirror, with the size limits.

use crate::{
    sources::{UrlCandidate, download_url_candidates, identity_url, loader_mirror_path, read_metadata_bytes, resolve_request_url, trusted_url, valid_sha1},
    state::LauncherState,
};
use std::{path::Path, time::Duration};

pub(crate) async fn fetch_bytes_once(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Vec<u8>, String> {
    fetch_bytes_once_with_origin(client, url, limit, resolver, false).await
}

/// Before the error of a metadata request the service answered with an error status.
pub(crate) const SERVICE_REFUSED: &str = "下载服务返回错误：";

pub(crate) async fn fetch_bytes_once_with_origin(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    resolver: &(dyn Fn(&str) -> String + Sync),
    same_origin: bool,
) -> Result<Vec<u8>, String> {
    trusted_url(url)?;
    let request_url = reqwest::Url::parse(&resolve_request_url(url, resolver)?)
        .map_err(|_| "下载地址格式错误")?;
    let origin = crate::sources::origin(&request_url);
    if let Some(http) = crate::request_pacing::cooldown(&origin) {
        return Err(TransferError::Http(http).to_string());
    }
    let response = client
        .get(request_url.clone())
        .send()
        .await
        .map_err(|e| format!("元数据请求失败：{e}"))?;
    if matches!(response.status().as_u16(), 429 | 503) {
        crate::request_pacing::HttpFailure::from_response(&response)
            .record(&crate::sources::origin(response.url()), Duration::from_millis(500));
    }
    let response = response.error_for_status()
        .map_err(|e| format!("{SERVICE_REFUSED}{e}"))?;
    if same_origin && (!response.status().is_success() || response.url().origin() != request_url.origin()) {
        return Err("官方安装器校验请求离开发布方源站".into());
    }
    read_metadata_bytes(response, limit).await
}

/// Whether a metadata request failed because the service has no such file. A
/// version that was withdrawn, or never existed, is answered with 404 or 410,
/// and Fabric's metadata answers 400 for a loader or game version it does not
/// know. The status is read from the error the request returned.
pub(crate) fn missing_on_service(error: &str) -> bool {
    error.strip_prefix(SERVICE_REFUSED).is_some_and(|reason| {
        reason.starts_with("HTTP status client error (")
            && ["(400 ", "(404 ", "(410 "].iter().any(|status| reason.contains(status))
    })
}

pub(crate) async fn fetch_bytes(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
) -> Result<Vec<u8>, String> {
    let candidates = download_url_candidates(url, "official")?;
    fetch_bytes_once(client, &candidates[0].url, limit, &identity_url).await
}

pub(crate) async fn fetch_official_installer_sha1(
    client: &reqwest::Client,
    installer: &str,
) -> Result<String, String> {
    fetch_official_installer_sha1_resolved(client, installer, &identity_url).await
}

pub(crate) async fn fetch_official_installer_sha1_resolved(
    client: &reqwest::Client,
    installer: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<String, String> {
    let parsed = reqwest::Url::parse(installer).map_err(|_| "安装器地址无效")?;
    trusted_url(installer)?;
    if !matches!(parsed.host_str(), Some("maven.minecraftforge.net" | "maven.neoforged.net"))
        || !parsed.path().ends_with("-installer.jar")
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("安装器校验值必须来自加载器的官方发布源".into());
    }
    // Do not route the sidecar through the candidate or mirror download clients.
    // A successful redirect is allowed only if the final origin is the publisher.
    let bytes = fetch_bytes_once_with_origin(client, &format!("{installer}.sha1"), 1024, resolver, true)
        .await
        .map_err(|error| if missing_on_service(&error) {
            error
        } else {
            "无法获取官方安装器 SHA-1；请切换到官方源并重试".to_string()
        })?;
    let digest = std::str::from_utf8(&bytes).ok().and_then(|value| value.split_whitespace().next());
    digest.filter(|value| valid_sha1(value))
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "官方安装器校验值无效；请切换到官方源并重试".into())
}

#[derive(Clone, Copy)]
pub(crate) enum LoaderMirrorStage {
    Metadata,
    Artifact,
}

/// A fixed-text loader warning in the persistent launcher log.
pub(crate) fn record_loader_warning(data_dir: &Path, message: &str) {
    let record = format!("{} [warn] {message}\n", chrono::Utc::now().to_rfc3339());
    if crate::process_output::append_log(&data_dir.join("logs"), &record).is_err() {
        eprintln!("{message}");
    }
}

pub(crate) fn record_loader_mirror_fallback(data_dir: &Path, stage: LoaderMirrorStage) {
    let kind = match stage {
        LoaderMirrorStage::Metadata => "metadata",
        LoaderMirrorStage::Artifact => "artifact",
    };
    // Only fixed strings go to this journal. The error can include a URL or proxy details.
    let message = format!("BMCLAPI loader {kind} rejected or unavailable; trying remaining sources");
    let record = format!("{} [warn] {message}\n", chrono::Utc::now().to_rfc3339());
    if crate::process_output::append_log(&data_dir.join("logs"), &record).is_err() {
        eprintln!("{message}");
    }
}

// The outer error stops iteration. Only a candidate failure may try another origin.
pub(crate) async fn fetch_metadata_candidate(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
) -> Result<Result<Vec<u8>, String>, String> {
    if let Some(control) = control {
        control.checkpoint().await?;
    }
    let result = crate::download_io::cancellable(control, fetch_bytes_once(client, url, limit, resolver)).await?;
    if let Some(control) = control {
        control.checkpoint().await?;
    }
    Ok(result)
}

pub(crate) async fn fetch_bytes_candidates_prefer_resolved<T>(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
    mut validate: impl FnMut(&[u8], &UrlCandidate) -> Result<T, String>,
    should_return: impl Fn(&T, &UrlCandidate) -> bool,
    fallback_log: Option<(&Path, LoaderMirrorStage)>,
) -> Result<(Vec<u8>, T, UrlCandidate), String> {
    let candidates = download_url_candidates(url, source)?;
    let loader_mirror = reqwest::Url::parse(url).ok().is_some_and(|url| {
        loader_mirror_path(url.host_str().unwrap_or_default(), url.path()).is_some()
    });
    let mut provisional = None;
    let mut errors = Vec::new();
    for candidate in candidates {
        match fetch_metadata_candidate(client, &candidate.url, limit, resolver, control).await? {
            Ok(bytes) => match validate(&bytes, &candidate) {
                Ok(value) if should_return(&value, &candidate) => return Ok((bytes, value, candidate)),
                Ok(value) => { provisional = Some((bytes, value, candidate)); continue; }
                Err(error) => errors.push(format!("{}：{error}", candidate.url)),
            },
            Err(error) => errors.push(format!("{}：{error}", candidate.url)),
        }
        if candidate.mirror && loader_mirror {
            if let Some((data_dir, stage)) = fallback_log {
                record_loader_mirror_fallback(data_dir, stage);
            }
        }
    }
    provisional.ok_or_else(|| format!("元数据候选均失败：{}", errors.join("；")))
}

pub(crate) async fn fetch_bytes_candidates_resolved<T>(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
    validate: impl Fn(&[u8]) -> Result<T, String>,
) -> Result<(Vec<u8>, T, UrlCandidate), String> {
    fetch_bytes_candidates_prefer_resolved(client, url, limit, source, resolver, control, |bytes, _| validate(bytes), |_, _| true, None).await
}

pub(crate) async fn fetch_loader_versions_resolved<T>(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    fallback_data_dir: Option<&Path>,
    accept_mirror: impl Fn(&[T]) -> bool,
    validate: impl Fn(&[u8]) -> Result<Vec<T>, String>,
) -> Result<(Vec<u8>, Vec<T>, UrlCandidate), String> {
    fetch_bytes_candidates_prefer_resolved(client, url, limit, source, resolver, None, |bytes, candidate| {
        let versions = validate(bytes)?;
        // A stale mirror cannot decide that a pinned build is unavailable.
        if candidate.mirror && !accept_mirror(&versions) {
            return Err("镜像列表缺少指定的加载器版本".into());
        }
        Ok(versions)
    }, |versions, candidate| {
        !candidate.mirror || !versions.is_empty()
    }, fallback_data_dir.map(|dir| (dir, LoaderMirrorStage::Metadata))).await
}

pub(crate) async fn fetch_loader_versions<T>(
    state: &LauncherState,
    url: &str,
    limit: usize,
    source: &str,
    accept_mirror: impl Fn(&[T]) -> bool,
    validate: impl Fn(&[u8]) -> Result<Vec<T>, String>,
) -> Result<Vec<T>, String> {
    fetch_loader_versions_resolved(state.client()?, url, limit, source, &identity_url, Some(&state.data_dir), accept_mirror, validate)
        .await.map(|(_, versions, _)| versions)
}

pub(crate) async fn fetch_loader_artifact_bytes<T>(
    state: &LauncherState,
    url: &str,
    limit: usize,
    source: &str,
    validate: impl Fn(&[u8]) -> Result<T, String>,
) -> Result<(Vec<u8>, T), String> {
    fetch_bytes_candidates_prefer_resolved(
        state.client()?, url, limit, source, &identity_url, Some(&state.control), |bytes, _| validate(bytes), |_, _| true,
        Some((&state.data_dir, LoaderMirrorStage::Artifact)),
    ).await.map(|(bytes, value, _)| (bytes, value))
}

#[derive(Debug)]
pub(crate) enum TransferError {
    Http(crate::request_pacing::HttpFailure),
    Other(String),
}

impl From<String> for TransferError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for TransferError {
    fn from(message: &str) -> Self {
        Self::Other(message.into())
    }
}

impl std::fmt::Display for TransferError {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Http(http) => write!(output, "下载失败（HTTP {}）", http.status),
            Self::Other(message) => output.write_str(message),
        }
    }
}
