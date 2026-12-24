//! Asking CurseForge: the service key, pacing, retries, and what its answers mean.

use crate::{
    errors::curseforge::{CF_RATE_LIMITED, CF_READ_FAILED, CF_REFUSED, CF_UNREACHABLE, MANUAL_DOWNLOAD, NOT_FOUND},
    models::ResourceDependency, resource_request::ResourceKind, resource_targets::ManualReason,
    state::LauncherState,
};
use futures_util::StreamExt;
use serde::{Deserialize, de::DeserializeOwned};
use sha1::Sha1;
use sha2::Digest;
use std::{collections::HashMap, fs, io::Read, path::Path, sync::OnceLock, time::{Duration, Instant}};

pub(crate) const API: &str = "https://api.curseforge.com/v1";
pub(crate) const MAX_METADATA: usize = 16 * 1024 * 1024;
pub(crate) const MAX_FILE: u64 = 1024 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct Response<T> {
    pub(crate) data: T,
    #[serde(default)]
    pub(crate) pagination: Option<Pagination>,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pagination {
    #[serde(default)]
    pub(crate) total_count: u64,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Project {
    pub(crate) id: u64,
    pub(crate) game_id: u64,
    pub(crate) name: String,
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) summary: String,
    pub(crate) class_id: Option<u64>,
    #[serde(default)]
    pub(crate) download_count: f64,
    #[serde(default)]
    pub(crate) authors: Vec<Author>,
    pub(crate) logo: Option<Logo>,
    #[serde(default)]
    pub(crate) latest_files_indexes: Vec<FileIndex>,
    #[serde(default)]
    pub(crate) latest_files: Vec<CfFile>,
    pub(crate) allow_mod_distribution: Option<bool>,
    #[serde(default)]
    pub(crate) links: Links,
}

pub(crate) fn file_dependencies(file: &CfFile) -> impl Iterator<Item = ResourceDependency> + '_ {
    file.dependencies.iter().map(|dependency| {
        let kind = match dependency.relation_type {
            1 => "embedded",
            2 => "optional",
            3 => "required",
            5 => "incompatible",
            _ => "unknown",
        };
        ResourceDependency {
            project_id: dependency.mod_id.to_string(),
            kind: kind.into(),
            name: None,
        }
    })
}

#[derive(Clone, Deserialize)]
pub(crate) struct Author {
    pub(crate) name: String,
}
#[derive(Clone, Deserialize)]
pub(crate) struct Logo {
    pub(crate) url: String,
}
#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Links {
    pub(crate) website_url: Option<String>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileIndex {
    pub(crate) game_version: String,
    #[serde(default)]
    pub(crate) mod_loader: Option<u32>,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CfFile {
    pub(crate) id: u64,
    pub(crate) mod_id: u64,
    #[serde(default)]
    pub(crate) game_id: u64,
    pub(crate) is_available: bool,
    pub(crate) file_name: String,
    pub(crate) file_length: u64,
    pub(crate) download_url: Option<String>,
    pub(crate) hashes: Vec<CfHash>,
    #[serde(default)]
    pub(crate) game_versions: Vec<String>,
    #[serde(default)]
    pub(crate) dependencies: Vec<Dependency>,
    #[serde(default)]
    pub(crate) file_date: String,
    #[serde(default)]
    pub(crate) is_server_pack: bool,
    /// 1 release, 2 beta, 3 alpha.
    #[serde(default)]
    pub(crate) release_type: u32,
    #[serde(default)]
    pub(crate) display_name: String,
    #[serde(default)]
    pub(crate) file_fingerprint: u64,
}
#[derive(Clone, Deserialize)]
pub(crate) struct CfHash {
    pub(crate) value: String,
    pub(crate) algo: u32,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Dependency {
    pub(crate) mod_id: u64,
    pub(crate) relation_type: u32,
}

pub(crate) fn class_id(kind: &str) -> Result<u64, String> {
    match kind {
        "mod" => Ok(6),
        "resourcepack" => Ok(12),
        "shader" => Ok(6552),
        "modpack" => Ok(4471),
        _ => Err("不支持的 CurseForge 资源类型".into()),
    }
}
pub(crate) fn kind_for_class(class: u64) -> Option<ResourceKind> {
    match class {
        6 => Some(ResourceKind::Mod),
        12 => Some(ResourceKind::ResourcePack),
        6552 => Some(ResourceKind::Shader),
        _ => None,
    }
}
pub(crate) fn loader_code(loader: &str) -> Result<u32, String> {
    match loader.to_ascii_lowercase().as_str() {
        "" | "vanilla" | "optifine" | "any" => Ok(0),
        "forge" => Ok(1),
        "fabric" => Ok(4),
        "quilt" => Ok(5),
        "neoforge" => Ok(6),
        _ => Err("不支持此 CurseForge 加载器筛选".into()),
    }
}
pub(crate) fn loader_name(code: u32) -> Option<&'static str> {
    match code {
        1 => Some("forge"),
        4 => Some("fabric"),
        5 => Some("quilt"),
        6 => Some("neoforge"),
        _ => None,
    }
}

pub(crate) fn service_key(state: &LauncherState) -> Result<String, String> {
    crate::curseforge_key::effective_cf_key(&state.data_dir, None)?
        .ok_or_else(|| "请先在设置中保存你自己申请的 CurseForge API Key；不会使用其它启动器的 Key。".into())
}
pub(crate) fn api_client(state: &LauncherState) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!(
            "VoxelightLauncher/",
            env!("CARGO_PKG_VERSION"),
            " (Tauri desktop)"
        ))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none());
    crate::state::for_state_builder(state, builder)?
        .build()
        .map_err(|_| "无法创建 CurseForge API 客户端".into())
}
/// The CurseForge API base.
pub(crate) fn curseforge_api() -> String {
    #[cfg(test)]
    if let Some(endpoints) = crate::modrinth_api::test_endpoints() {
        return endpoints.curseforge_api;
    }
    API.to_owned()
}

/// CurseForge asks for modest request rates: this process sends at most one
/// request every 250 ms, retries a failed request at most 3 times (honouring
/// Retry-After), and keeps answers (projects, files, searches, lookups) for
/// 5 minutes. The key is a header and never part of a cache key.
pub(crate) static PACER: crate::request_pacing::Pacer = crate::request_pacing::Pacer::new(Duration::from_millis(250));
pub(crate) const MAX_RETRIES: u32 = 3;

pub(crate) fn answer_cache() -> &'static crate::request_pacing::TtlCache<Vec<u8>> {
    static CACHE: OnceLock<crate::request_pacing::TtlCache<Vec<u8>>> = OnceLock::new();
    CACHE.get_or_init(|| crate::request_pacing::TtlCache::new(Duration::from_secs(5 * 60), 512))
}

pub(crate) async fn api<T: DeserializeOwned>(
    client: &reqwest::Client,
    key: &str,
    path: &str,
    query: &[(String, String)],
) -> Result<T, String> {
    send_json(client, key, reqwest::Method::GET, path, query, None).await
}

pub(crate) async fn api_post<T: DeserializeOwned>(
    client: &reqwest::Client,
    key: &str,
    path: &str,
    body: &serde_json::Value,
) -> Result<T, String> {
    send_json(client, key, reqwest::Method::POST, path, &[], Some(body)).await
}

/// Runs requests for the task that owns the current operation, so a cancel
/// drops them at once, with their pacing and retry waits. Only for code that
/// runs inside that task (installs, updates, the update check): searches and
/// project details are not tasks and must not stop with someone else's.
pub(crate) async fn in_task<T>(
    state: &LauncherState,
    requests: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    state.control.during_cancellable_io(requests).await?
}

/// Followed by the status and a closing parenthesis.
pub(crate) const CF_HTTP_FAILED: &str = "CurseForge 请求失败（HTTP ";

/// One attempt's outcome: the body of a success, a retryable failure (with any
/// Retry-After value), or a final failure.
pub(crate) enum Attempt {
    Done(Vec<u8>),
    Retry(Option<crate::request_pacing::HttpFailure>, String),
    Fail(String),
}

pub(crate) async fn send_json<T: DeserializeOwned>(
    client: &reqwest::Client,
    key: &str,
    method: reqwest::Method,
    path: &str,
    query: &[(String, String)],
    body: Option<&serde_json::Value>,
) -> Result<T, String> {
    let base = curseforge_api();
    let body = body
        .map(serde_json::to_vec)
        .transpose()
        .map_err(|_| "CurseForge 请求内容无效")?;
    let cache_key = format!(
        "{base}\u{1f}{}",
        crate::request_pacing::cache_key(method.as_str(), path, query, body.as_deref())
    );
    if let Some(bytes) = answer_cache().get(&cache_key, Instant::now()) {
        return serde_json::from_slice(&bytes).map_err(|_| "CurseForge 数据格式无法解析".into());
    }
    let header = crate::curseforge_key::sensitive_cf_header(key)?;
    let origin = crate::sources::origin(&reqwest::Url::parse(&base).map_err(|_| CF_UNREACHABLE)?);
    let mut attempt = 0;
    let bytes = loop {
        // A concurrent request can start a cooldown while we wait for our slot.
        loop {
            crate::request_pacing::wait_for_origin(&origin, crate::request_pacing::RETRY_BUDGET)
                .await.map_err(|_| CF_RATE_LIMITED)?;
            let wait = PACER.reserve(Instant::now());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            if crate::request_pacing::cooldown(&origin).is_none() {
                break;
            }
        }
        let mut request = client
            .request(method.clone(), format!("{base}/{path}"))
            .query(query)
            .header("x-api-key", header.clone());
        if let Some(body) = &body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.clone());
        }
        let outcome = match request.send().await {
            Ok(response) => read_answer(response).await,
            Err(error) => match crate::network::proxy_auth_code(&error) {
                Some(code) => Attempt::Fail(code),
                None => Attempt::Retry(None, CF_UNREACHABLE.into()),
            },
        };
        match outcome {
            Attempt::Done(bytes) => break bytes,
            Attempt::Fail(error) => return Err(error),
            Attempt::Retry(failure, error) => {
                attempt += 1;
                let base = Duration::from_millis(500);
                let delay = crate::request_pacing::retry_delay(
                    failure.and_then(|http| http.retry_after),
                    attempt,
                    MAX_RETRIES,
                    base,
                    crate::request_pacing::RETRY_BUDGET,
                );
                if let Some(http) = failure {
                    // Even the last attempt can limit the next caller.
                    http.record(&origin, delay.unwrap_or(base));
                    if http.over_budget() {
                        return Err(CF_RATE_LIMITED.into());
                    }
                }
                let Some(delay) = delay else { return Err(error) };
                if !failure.is_some_and(|http| http.limited()) {
                    tokio::time::sleep(delay).await;
                }
            }
        }
    };
    let value = serde_json::from_slice(&bytes).map_err(|_| "CurseForge 数据格式无法解析".to_string())?;
    answer_cache().insert(cache_key, bytes, Instant::now());
    Ok(value)
}

pub(crate) async fn read_answer(response: reqwest::Response) -> Attempt {
    let status = response.status().as_u16();
    match status {
        407 => {
            return Attempt::Fail(crate::errors::network::Error::Authentication.code().into())
        }
        401 | 403 => {
            return Attempt::Fail(
                CF_REFUSED.into(),
            )
        }
        404 => return Attempt::Fail(NOT_FOUND.into()),
        429 | 500..=599 => {
            let failure = crate::request_pacing::HttpFailure::from_response(&response);
            let error = if status == 429 {
                CF_RATE_LIMITED.to_string()
            } else {
                format!("{CF_HTTP_FAILED}{status}）")
            };
            return Attempt::Retry(Some(failure), error);
        }
        _ if !response.status().is_success() => {
            return Attempt::Fail(format!("{CF_HTTP_FAILED}{status}）"))
        }
        _ => {}
    }
    if response.content_length().is_some_and(|n| n > MAX_METADATA as u64) {
        return Attempt::Fail("CurseForge 元数据过大".into());
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return Attempt::Retry(None, CF_READ_FAILED.into());
        };
        if bytes.len().saturating_add(chunk.len()) > MAX_METADATA {
            return Attempt::Fail("CurseForge 元数据超过限制".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Attempt::Done(bytes)
}
pub(crate) fn download_url(value: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(value).map_err(|_| "CurseForge 下载地址无效")?;
    let hosts = [
        "mediafilez.forgecdn.net",
        "edge.forgecdn.net",
        "media.forgecdn.net",
    ];
    // Tests serve the CDN over plain HTTP on a loopback port (TestEndpoints).
    let test_http = cfg!(test) && url.scheme() == "http" && url.port().is_some();
    if (url.scheme() != "https" && !test_http)
        || (!test_http && url.port_or_known_default() != Some(443))
        || !hosts.contains(&url.host_str().unwrap_or(""))
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("下载地址不是允许的 CurseForge 官方 CDN HTTPS 地址".into());
    }
    Ok(url)
}
/// Whether `value` is a trusted HTTPS link on `www.curseforge.com` (default
/// port, no credentials).
pub(crate) fn trusted_curseforge_page(value: &str) -> bool {
    reqwest::Url::parse(value).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("www.curseforge.com")
            && url.port_or_known_default() == Some(443)
            && url.username().is_empty()
            && url.password().is_none()
    })
}
/// The project's CurseForge page: its own API link when that is HTTPS on
/// `www.curseforge.com` without credentials, otherwise the page for its id.
pub(crate) fn project_page(project: &Project) -> String {
    project
        .links
        .website_url
        .as_deref()
        .filter(|value| trusted_curseforge_page(value))
        .map(str::to_owned)
        .unwrap_or_else(|| format!("https://www.curseforge.com/projects/{}", project.id))
}
/// Single restricted-file predicate shared by dependency resolution, pinned
/// validation, downloads, installs and update checks: third-party distribution
/// disabled, missing/empty download URL, or URL outside the official CDN hosts.
pub(crate) fn is_restricted_file(project: &Project, file: &CfFile) -> bool {
    manual_reason(project, file).is_some()
}
pub(crate) fn distribution_error(project: &Project, file: &CfFile) -> String {
    let page = project_page(project);
    format!("{MANUAL_DOWNLOAD}{}\n「{}」文件 {} 禁止第三方分发或未提供可用下载地址。请在项目页面手动下载授权文件并放入目标资源目录：{}。启动器不会拼接下载地址绕过限制。", file.id, project.name, file.id, page)
}

pub(crate) fn client_file(file: &CfFile) -> bool {
    file.is_available && !file.is_server_pack && (file.game_id == 0 || file.game_id == 432)
}
pub(crate) fn compatible(file: &CfFile, minecraft: &str, loader: Option<&str>) -> bool {
    client_file(file)
        && file.game_versions.iter().any(|v| v == minecraft)
        && loader.is_none_or(|kind| {
            file.game_versions
                .iter()
                .any(|v| v.eq_ignore_ascii_case(kind))
        })
}
pub(crate) fn expected_hashes(file: &CfFile) -> Result<Vec<(u32, String)>, String> {
    let mut values = Vec::new();
    for hash in &file.hashes {
        let length = match hash.algo {
            1 => 40,
            2 => 32,
            _ => continue,
        };
        if hash.value.len() != length || !hash.value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("CurseForge 文件校验值格式无效".into());
        }
        values.push((hash.algo, hash.value.to_ascii_lowercase()));
    }
    if values.is_empty() {
        return Err("CurseForge 文件未提供 SHA-1 或 MD5，无法校验安装".into());
    }
    Ok(values)
}
pub(crate) fn file_hashes(path: &Path) -> Result<(String, String, u64), String> {
    file_hashes_checked(path, &|| Ok(()))
}

pub(crate) fn file_hashes_checked(
    path: &Path,
    checkpoint: &dyn Fn() -> Result<(), String>,
) -> Result<(String, String, u64), String> {
    let mut file = fs::File::open(path).map_err(|_| "无法读取本地资源文件")?;
    let mut sha1 = Sha1::new();
    let mut md5 = md5::Context::new();
    let mut size = 0u64;
    let mut buffer = [0u8; 128 * 1024];
    loop {
        checkpoint()?;
        let count = file.read(&mut buffer).map_err(|_| "读取本地资源失败")?;
        if count == 0 {
            break;
        }
        size += count as u64;
        sha1.update(&buffer[..count]);
        md5.consume(&buffer[..count]);
    }
    Ok((
        format!("{:x}", sha1.finalize()),
        format!("{:x}", md5.compute()),
        size,
    ))
}
pub(crate) fn matches(values: &(String, String, u64), size: u64, expected: &[(u32, String)]) -> bool {
    values.2 == size
        && expected
            .iter()
            .all(|(algo, hash)| hash == if *algo == 1 { &values.0 } else { &values.1 })
}
pub(crate) async fn files_page_with_total(
    client: &reqwest::Client,
    key: &str,
    project: u64,
    minecraft: &str,
    loader: Option<&str>,
    offset: usize,
    page_size: u32,
) -> Result<(Vec<CfFile>, Option<u64>), String> {
    let mut query = vec![
        ("pageSize".into(), page_size.to_string()),
        ("index".into(), offset.to_string()),
    ];
    if !minecraft.is_empty() {
        query.push(("gameVersion".into(), minecraft.into()));
    }
    if let Some(loader) = loader {
        let code = loader_code(loader)?;
        if code != 0 {
            query.push(("modLoaderType".into(), code.to_string()));
        }
    }
    let result: Response<Vec<CfFile>> =
        api(client, key, &format!("mods/{project}/files"), &query).await?;
    if result.data.iter().any(|file| file.mod_id != project) {
        return Err("CurseForge 文件列表项目身份不一致".into());
    }
    Ok((result.data, result.pagination.map(|page| page.total_count)))
}

pub(crate) async fn files_page(
    client: &reqwest::Client,
    key: &str,
    project: u64,
    minecraft: &str,
    loader: Option<&str>,
    offset: usize,
) -> Result<(Vec<CfFile>, Option<u64>), String> {
    files_page_with_total(client, key, project, minecraft, loader, offset, 50).await
}

/// The loader tags a CurseForge file declares.
pub(crate) fn loader_tags(file: &CfFile) -> Vec<String> {
    let mut loaders: Vec<_> = file
        .game_versions
        .iter()
        .filter_map(|tag| {
            let tag = tag.to_ascii_lowercase();
            matches!(
                tag.as_str(),
                "fabric" | "quilt" | "forge" | "neoforge" | "iris" | "optifine" | "vanilla"
            )
            .then_some(tag)
        })
        .collect();
    loaders.dedup();
    loaders
}

/// Why the launcher must not download `file`, if it must not, in the order
/// the install checks refuse it.
pub(crate) fn manual_reason(project: &Project, file: &CfFile) -> Option<ManualReason> {
    if project.allow_mod_distribution == Some(false) {
        return Some(ManualReason::DistributionForbidden);
    }
    match file.download_url.as_deref().filter(|url| !url.is_empty()) {
        None => Some(ManualReason::NoDownloadUrl),
        Some(url) if download_url(url).is_err() => Some(ManualReason::UntrustedUrl),
        Some(_) => None,
    }
}

/// A batch 404 says nothing about which of its IDs are missing.
pub(crate) fn split_missing_batch<'a>(pending: &mut Vec<&'a [u64]>, chunk: &'a [u64]) {
    if chunk.len() > 1 {
        let (left, right) = chunk.split_at(chunk.len() / 2);
        pending.push(right);
        pending.push(left);
    }
}

/// The projects with these ids, fetched 100 per request. A project
/// CurseForge does not return (removed, or another game's) is left out.
pub(crate) async fn projects(state: &LauncherState, client: &reqwest::Client, key: &str, ids: &[u64]) -> Result<HashMap<u64, Project>, String> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut found = HashMap::new();
    let mut pending: Vec<_> = ids.chunks(100).rev().collect();
    while let Some(chunk) = pending.pop() {
        state.control.checkpoint().await?;
        let answer: Response<Vec<Project>> =
            match in_task(state, api_post(client, key, "mods", &serde_json::json!({ "modIds": chunk }))).await {
                Ok(answer) => answer,
                Err(error) if error == NOT_FOUND => {
                    split_missing_batch(&mut pending, chunk);
                    continue;
                }
                Err(error) => return Err(error),
            };
        for project in answer.data {
            if chunk.contains(&project.id) {
                found.insert(project.id, project);
            }
        }
    }
    Ok(found)
}

/// Whether `candidate` is newer than `current`: by file time (parsed when
/// both parse, which orders fractional seconds correctly), then by id.
pub(crate) fn newer(candidate: &CfFile, current: &CfFile) -> bool {
    let time = |file: &CfFile| chrono::DateTime::parse_from_rfc3339(&file.file_date).ok();
    match (time(candidate), time(current)) {
        (Some(a), Some(b)) if a != b => a > b,
        (Some(_), Some(_)) => candidate.id > current.id,
        _ => (candidate.file_date.as_str(), candidate.id) > (current.file_date.as_str(), current.id),
    }
}

/// Updates require a newer release. An unpinned install accepts any compatible
/// file, including projects that publish only beta builds.
pub(crate) async fn newest_release(
    state: &LauncherState,
    client: &reqwest::Client,
    key: &str,
    mod_id: u64,
    minecraft: &str,
    loader: Option<&str>,
    current: Option<&CfFile>,
) -> Result<Option<CfFile>, String> {
    let mut best: Option<CfFile> = None;
    for page in 0..10 {
        state.control.checkpoint().await?;
        let (files, total) = in_task(state, files_page(client, key, mod_id, minecraft, loader, page * 50)).await?;
        let last = files.len() < 50
            || total.is_some_and(|total| total <= (page * 50 + files.len()) as u64)
            || current.is_some_and(|current| files.iter().any(|file| file.id == current.id));
        for file in files {
            let eligible = compatible(&file, minecraft, loader)
                && current.is_none_or(|current| file.release_type == 1 && file.id != current.id
                    && crate::modrinth_api::published_later(&file.file_date, &current.file_date));
            if eligible && best.as_ref().is_none_or(|best| newer(&file, best)) {
                best = Some(file);
            }
        }
        if last || best.is_some() {
            return Ok(best);
        }
    }
    Err(crate::errors::resources::VERSION_PAGE_LIMIT.into())
}

pub(crate) fn version_label(file: &CfFile) -> String {
    if file.display_name.trim().is_empty() { file.file_name.clone() } else { file.display_name.clone() }
}
