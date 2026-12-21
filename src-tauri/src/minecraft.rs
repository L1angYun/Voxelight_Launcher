use crate::{
    models::*,
    storage::{process_path_text, safe_join, to_process_path, trusted_url, validate_id, LauncherState},
};
use futures_util::{stream, StreamExt, TryStreamExt};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
pub(crate) use crate::process_output::next_process_line;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};

mod lwjgl;
pub(crate) mod quick_play;

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
const METADATA_TOO_LARGE: &str = "元数据超出大小限制";
const VERSION_PROFILE_BYTES: u64 = 8 * 1024 * 1024;
const VERSION_PROFILE_TOO_LARGE: &str = "版本元数据大小超过 8 MiB";

#[cfg(not(test))]
static ACTIVE_DATA_DIR: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

#[cfg(test)]
thread_local! {
    static TEST_ACTIVE_DATA_DIR: std::sync::RwLock<Option<PathBuf>> = const { std::sync::RwLock::new(None) };
}

fn record_data_dir_in(lock: &std::sync::RwLock<Option<PathBuf>>, dir: &Path) {
    if let Ok(guard) = lock.read() {
        if guard.as_deref() == Some(dir) {
            return;
        }
    }
    if let Ok(mut guard) = lock.write() {
        *guard = Some(dir.to_path_buf());
    }
}

fn scan_data_dir_from(
    lock: &std::sync::RwLock<Option<PathBuf>>,
    fallback: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let recorded = lock.read().ok().and_then(|guard| guard.clone());
    recorded.or_else(fallback)
}

fn record_active_data_dir(dir: &Path) {
    #[cfg(not(test))]
    record_data_dir_in(&ACTIVE_DATA_DIR, dir);
    #[cfg(test)]
    TEST_ACTIVE_DATA_DIR.with(|lock| record_data_dir_in(lock, dir));
}

fn scan_data_dir() -> Option<PathBuf> {
    #[cfg(not(test))]
    {
        scan_data_dir_from(&ACTIVE_DATA_DIR, || crate::storage::data_directory().ok())
    }
    #[cfg(test)]
    {
        TEST_ACTIVE_DATA_DIR.with(|lock| scan_data_dir_from(lock, || None))
    }
}

#[cfg(test)]
fn clear_test_active_data_dir() {
    TEST_ACTIVE_DATA_DIR.with(|lock| {
        if let Ok(mut guard) = lock.write() {
            *guard = None;
        }
    });
}

fn verified_profile_path(data_dir: &Path, id: &str) -> Result<PathBuf, String> {
    validate_id(id)?;
    safe_join(data_dir, &format!("verified-profiles/versions/{id}/{id}.json"))
}

async fn cache_verified_profile(state: &LauncherState, id: &str, bytes: &[u8]) -> Result<(), String> {
    let path = verified_profile_path(&state.data_dir, id)?;
    if read_version_profile(&path).await.ok().flatten().as_deref() == Some(bytes) {
        return Ok(());
    }
    let parent = path.parent().ok_or("已校验版本缓存目录无效")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| format!("无法创建已校验版本缓存目录：{error}"))?;
    let temp = path.with_extension(format!("json-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .await
        .map_err(|error| format!("无法写入已校验版本缓存：{error}"))?;
    file.write_all(bytes)
        .await
        .map_err(|error| format!("无法写入已校验版本缓存：{error}"))?;
    file.sync_all()
        .await
        .map_err(|error| format!("无法同步已校验版本缓存：{error}"))?;
    drop(file);
    if let Err(error) = tokio::fs::rename(&temp, &path).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(format!("无法保存已校验版本缓存：{error}"));
    }
    Ok(())
}

fn read_manifest_cache_sync(data_dir: &Path, name: &str) -> Option<Value> {
    use std::io::Read;
    let file = fs::File::open(data_dir.join(name)).ok()?;
    if file.metadata().ok()?.len() > MAX_MANIFEST_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    if name != manifest_cache_file(false) {
        return parse_manifest(&bytes).ok();
    }
    // Older Mojang caches can pin valid hashes even when an advertised
    // version is missing. Preserve the original schema checks for these pins.
    let value = parse_manifest_json(&bytes).ok()?;
    value["latest"]["release"].as_str()?;
    value["latest"]["snapshot"].as_str()?;
    validate_manifest_entries(&value).ok()?;
    Some(value)
}

pub(crate) fn read_cached_manifests_sync(data_dir: &Path, source: &str) -> Vec<Value> {
    let Ok(candidates) = download_url_candidates(MANIFEST_URL, source) else {
        return Vec::new();
    };
    let mut files = candidates
        .into_iter()
        .map(|candidate| manifest_cache_file(candidate.mirror))
        .collect::<Vec<_>>();
    if source != "official" {
        // Legacy caches have unknown origin and cannot establish an official hash chain.
        files.push("official-version-manifest.json");
    }
    let mut publisher = None;
    let mut manifests = Vec::new();
    for file in files {
        if let Some(value) = read_manifest_cache_sync(data_dir, file) {
            if file == manifest_cache_file(false) {
                publisher = Some(manifests.len());
            }
            manifests.push(value);
        }
    }
    prefer_cached_publisher(&mut manifests, publisher);
    manifests
}

/// Official Minecraft ids already known from the local manifest cache. Used to
/// refuse an instance folder named exactly like another official version: its
/// own profile would stop the inheritance chain at the wrong Minecraft version.
pub(crate) fn cached_official_version_ids(
    state: &LauncherState,
    source: &str,
) -> std::collections::HashSet<String> {
    read_cached_manifests_sync(&state.data_dir, source)
        .iter()
        .filter_map(|manifest| manifest["versions"].as_array())
        .flatten()
        .filter_map(|version| version["id"].as_str())
        .map(str::to_owned)
        .collect()
}

fn check_publisher_digest(pinned: &mut Option<String>, mirror: bool, digest: &str) -> Result<(), String> {
    if pinned.as_ref().is_some_and(|hash| !hash.eq_ignore_ascii_case(digest)) {
        return Err("SHA-1 或文件大小校验失败".into());
    }
    if !mirror {
        *pinned = Some(digest.to_owned());
    }
    Ok(())
}

fn manifest_digest<'a>(manifest: &'a Value, id: &str) -> Option<&'a str> {
    manifest_version(manifest, id).ok()?["sha1"].as_str().filter(|hash| valid_sha1(hash))
}

fn verify_bytes_against_manifests(bytes: &[u8], id: &str, manifests: &[Value]) -> Option<Value> {
    for manifest in manifests {
        if let Ok(version) = manifest_version(manifest, id) {
            if let Ok(metadata) =
                parse_official_metadata(bytes, id, version["sha1"].as_str().unwrap_or(""))
            {
                return Some(metadata);
            }
        }
    }
    None
}

fn verified_cached_profile_with_manifests(
    data_dir: &Path,
    id: &str,
    manifests: &[Value],
) -> Option<Value> {
    let path = verified_profile_path(data_dir, id).ok()?;
    let bytes = read_local_profile(&path, id).ok()?;
    verify_bytes_against_manifests(&bytes, id, manifests)
}

/// The verified official metadata for a manifest-listed version: the local
/// profile when its bytes match the manifest, otherwise launcher's verified
/// copy. Synchronous callers use the same authority as launch.
pub(crate) fn sync_official_profile(
    root: &Path,
    id: &str,
    manifests: &[Value],
    data_dir: Option<&Path>,
) -> Option<Value> {
    if let Ok(path) = safe_join(root, &format!("versions/{id}/{id}.json")) {
        if let Ok(bytes) = read_local_profile(&path, id) {
            if let Some(metadata) = verify_bytes_against_manifests(&bytes, id, manifests) {
                return Some(metadata);
            }
        }
    }
    data_dir.and_then(|dir| verified_cached_profile_with_manifests(dir, id, manifests))
}

/// Returns the exact SHA-1-verified official vanilla JSON bytes for `id` from
/// `.minecraft/versions/<id>/<id>.json` (when verified in place) or Voxelight's
/// own verified copy in `state.data_dir` (when the local file was left alone).
pub(crate) async fn verified_profile_bytes(
    state: &LauncherState,
    root: &Path,
    id: &str,
) -> Result<Vec<u8>, String> {
    validate_id(id)?;
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    let manifests = read_cached_manifests(state, &source).await?;
    let local_path = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    let verified_path = verified_profile_path(&state.data_dir, id)?;
    for path in [&local_path, &verified_path] {
        let Ok(Some(bytes)) = read_version_profile(path).await else {
            continue;
        };
        if verify_bytes_against_manifests(&bytes, id, &manifests).is_some() {
            return Ok(bytes);
        }
    }
    Err(format!("缺少已校验的原版版本元数据文件：{id}"))
}

pub fn game_directory(
    config: &Config,
    version_id: &str,
    instance: Option<&Instance>,
) -> Result<PathBuf, String> {
    validate_id(version_id)?;
    let configured = Path::new(&config.game_directory);
    if let Some(instance) = instance {
        if instance.version_id != version_id {
            return Err("实例绑定版本与请求不一致".into());
        }
        let path = crate::storage::to_process_path(Path::new(&instance.game_directory))?;
        crate::instances::validate_absolute_syntax(&path)?;
        let configured = crate::storage::to_process_path(configured)?;
        if configured.is_absolute() {
            if let Some(relative) = crate::processes::directory_tail(&path, &configured) {
                let root = crate::processes::configured_game_root(&configured)?;
                return crate::instances::checked_absolute(&root.join(relative));
            }
        }
        // A registered instance from a previously configured root remains
        // usable. The path comes from the record, never from the renderer.
        let identity = crate::processes::canonical_game_directory(&path)?;
        return crate::storage::to_process_path(&identity);
    }
    let root = crate::processes::configured_game_root(configured)?;
    if config.version_isolation {
        crate::instances::checked_absolute(&safe_join(&root, &format!("versions/{version_id}"))?)
    } else {
        Ok(root)
    }
}

fn java_path_variables(game_dir: &Path, assets: &Path, game_assets: &Path, natives: &Path, libraries: &Path) -> Result<Vec<(String, String)>, String> {
    [
        ("game_directory", game_dir),
        ("assets_root", assets),
        ("game_assets", game_assets),
        ("natives_directory", natives),
        ("library_directory", libraries),
    ].into_iter().map(|(key, path)| Ok((key.into(), process_path_text(path)?))).collect()
}

fn javaagent_argument(injector: &Path, server: &str) -> Result<String, String> {
    Ok(format!("-javaagent:{}={server}", process_path_text(injector)?))
}


#[cfg(all(test, windows))]
#[test]
fn r4_generated_javaagent_game_dir_and_natives_are_not_verbatim() {
    let game = Path::new(r"\\?\D:\Instance Space\game");
    let libs = Path::new(r"\\?\UNC\server\share\libraries");
    let fields: HashMap<_, _> = java_path_variables(
        game, &game.join("assets"), &game.join("legacy-assets"), &game.join("natives"), libs,
    ).unwrap().into_iter().collect();
    let args = read_arguments(&json!(["--gameDir", "${game_directory}", "-Djava.library.path=${natives_directory}"]), &fields).unwrap();
    assert_eq!(args, ["--gameDir", r"D:\Instance Space\game", r"-Djava.library.path=D:\Instance Space\game\natives"]);
    assert_eq!(fields["library_directory"], r"\\server\share\libraries");
    assert!(fields.values().all(|path| !path.contains(r"\\?\")));
    assert_eq!(
        javaagent_argument(Path::new(r"\\?\D:\Launcher Profile\injector.jar"), "https://auth.invalid").unwrap(),
        r"-javaagent:D:\Launcher Profile\injector.jar=https://auth.invalid",
    );
}

pub fn log(app: &AppHandle, state: &LauncherState, level: &str, message: impl Into<String>) {
    log_optional(Some(app), state, None, level, message);
}

pub(crate) fn log_optional(
    app: Option<&AppHandle>, state: &LauncherState, game_id: Option<&str>, level: &str, message: impl Into<String>,
) {
    let event = LogEvent {
        game_id: game_id.map(str::to_owned),
        level: level.into(),
        message: crate::processes::redact(&message.into()),
        timestamp: chrono::Utc::now().to_rfc3339(),
    };
    let directory = state.data_dir.join("logs");
    let _ = crate::process_output::append_log(
        &directory,
        &format!("{} [{}] {}\n", event.timestamp, event.level, event.message),
    );
    if let Some(app) = app {
        let _ = app.emit("launcher://log", event);
    }
}

pub fn progress(
    app: &AppHandle,
    state: &LauncherState,
    version: &str,
    stage: &str,
    completed: usize,
    total: usize,
    bytes_completed: u64,
    bytes_total: u64,
    message: impl Into<String>,
) {
    progress_optional(
        Some(app),
        state,
        version,
        stage,
        completed,
        total,
        bytes_completed,
        bytes_total,
        message,
    );
}

pub(crate) fn progress_optional(
    app: Option<&AppHandle>,
    state: &LauncherState,
    version: &str,
    stage: &str,
    completed: usize,
    total: usize,
    bytes_completed: u64,
    bytes_total: u64,
    message: impl Into<String>,
) {
    let event = ProgressEvent {
        task_id: String::new(),
        operation: String::new(),
        stage: stage.into(),
        completed,
        total,
        bytes_completed,
        bytes_total,
        message: message.into(),
        version_id: version.into(),
    };
    if let Some(event) = state.control.record_progress(event) {
        if let Some(app) = app {
            let _ = app.emit("launcher://progress", event);
        }
    }
}

const BMCLAPI_HOST: &str = "bmclapi2.bangbang93.com";
const BMCLAPI_ORIGIN: &str = "https://bmclapi2.bangbang93.com";

#[derive(Clone, Debug, Eq, PartialEq)]
struct UrlCandidate {
    url: String,
    mirror: bool,
}

fn loader_mirror_path(host: &str, path: &str) -> Option<String> {
    if matches!(host, "maven.minecraftforge.net" | "files.minecraftforge.net" | "maven.neoforged.net")
        && path.ends_with("-installer.jar.sha1")
    {
        return None;
    }
    let (prefix, tail) = match host {
        "maven.minecraftforge.net" | "maven.fabricmc.net" => ("/maven", path),
        "files.minecraftforge.net" => ("/maven", path.strip_prefix("/maven")?),
        "maven.neoforged.net" => ("/maven", path.strip_prefix("/releases")?),
        "meta.fabricmc.net" => ("/fabric-meta", path),
        "authlib-injector.yushi.moe" => ("/mirrors/authlib-injector", path),
        _ => return None,
    };
    (tail.starts_with('/') && tail.len() > 1).then(|| format!("{prefix}{tail}"))
}

pub(crate) fn mapped_bmclapi_url(url: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "下载地址格式错误")?;
    if parsed.scheme() != "https"
        || parsed.port_or_known_default() != Some(443)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err("镜像映射只接受无凭证的 HTTPS/443 地址".into());
    }
    let host = parsed.host_str().ok_or("下载地址缺少主机")?;
    let path = match host {
        "piston-meta.mojang.com"
        | "piston-data.mojang.com"
        | "launchermeta.mojang.com"
        | "launcher.mojang.com" => parsed.path().to_owned(),
        "resources.download.minecraft.net" => {
            let segments: Vec<_> = parsed.path_segments().ok_or("资源地址路径无效")?.collect();
            let [prefix, hash] = segments.as_slice() else {
                return Err("资源地址必须符合 /{prefix}/{hash}".into());
            };
            if prefix.len() != 2
                || !prefix.bytes().all(|byte| byte.is_ascii_hexdigit())
                || !valid_sha1(hash)
                || !hash[..2].eq_ignore_ascii_case(prefix)
            {
                return Err("资源地址哈希或前缀无效".into());
            }
            format!("/assets/{prefix}/{hash}")
        }
        "libraries.minecraft.net" => {
            if parsed.path() == "/" || parsed.path().is_empty() {
                return Err("依赖库地址缺少路径".into());
            }
            format!("/libraries{}", parsed.path())
        }
        _ => loader_mirror_path(host, parsed.path())
            .ok_or("此主机或路径没有受支持的 BMCLAPI 映射")?,
    };
    let query = parsed
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let mapped = format!("{BMCLAPI_ORIGIN}{path}{query}");
    trusted_url(&mapped)?;
    Ok(mapped)
}

fn download_url_candidates(url: &str, source: &str) -> Result<Vec<UrlCandidate>, String> {
    trusted_url(url)?;
    if !["official", "auto", "bmclapi"].contains(&source) {
        return Err("下载源无效".into());
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "下载地址格式错误")?;
    if parsed.host_str() == Some(BMCLAPI_HOST) {
        return Err("下载定义必须保留原始官方 URL，不能直接替换为镜像 URL".into());
    }
    let official = UrlCandidate {
        url: url.to_owned(),
        mirror: false,
    };
    if source == "official" {
        return Ok(vec![official]);
    }
    let supports_mirror = matches!(
        parsed.host_str(),
        Some(
            "piston-meta.mojang.com"
                | "piston-data.mojang.com"
                | "launchermeta.mojang.com"
                | "launcher.mojang.com"
                | "resources.download.minecraft.net"
                | "libraries.minecraft.net"
        )
    );
    if !supports_mirror && loader_mirror_path(parsed.host_str().unwrap_or_default(), parsed.path()).is_none() {
        return Ok(vec![official]);
    }
    let mirror = UrlCandidate {
        url: mapped_bmclapi_url(url)?,
        mirror: true,
    };
    Ok(if source == "auto" {
        vec![official, mirror]
    } else {
        vec![mirror, official]
    })
}

pub(crate) fn identity_url(url: &str) -> String {
    url.to_owned()
}

pub(crate) fn resolve_request_url(
    url: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<String, String> {
    let resolved = resolver(url);
    #[cfg(not(test))]
    if resolved != url {
        return Err("生产环境禁止覆盖已校验的下载地址".into());
    }
    Ok(resolved)
}

async fn fetch_bytes_once(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Vec<u8>, String> {
    fetch_bytes_once_with_origin(client, url, limit, resolver, false).await
}

/// Before the error of a metadata request the service answered with an error status.
const SERVICE_REFUSED: &str = "下载服务返回错误：";

async fn fetch_bytes_once_with_origin(
    client: &reqwest::Client,
    url: &str,
    limit: usize,
    resolver: &(dyn Fn(&str) -> String + Sync),
    same_origin: bool,
) -> Result<Vec<u8>, String> {
    trusted_url(url)?;
    let request_url = reqwest::Url::parse(&resolve_request_url(url, resolver)?)
        .map_err(|_| "下载地址格式错误")?;
    let origin = crate::parts::origin(&request_url);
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
            .record(&crate::parts::origin(response.url()), Duration::from_millis(500));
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

async fn read_metadata_bytes(response: reqwest::Response, limit: usize) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err(METADATA_TOO_LARGE.into());
    }
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if bytes.len() + chunk.len() > limit {
            return Err(METADATA_TOO_LARGE.into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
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

async fn fetch_official_installer_sha1_resolved(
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
enum LoaderMirrorStage {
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

fn record_loader_mirror_fallback(data_dir: &Path, stage: LoaderMirrorStage) {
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
async fn fetch_metadata_candidate(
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

async fn fetch_bytes_candidates_prefer_resolved<T>(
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

async fn fetch_bytes_candidates_resolved<T>(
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

async fn fetch_loader_versions_resolved<T>(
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

pub(crate) fn parse_json(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("版本元数据无效：{e}"))
}

pub(crate) async fn valid_manifest_response(response: reqwest::Response) -> bool {
    read_metadata_bytes(response, MAX_MANIFEST_BYTES).await.and_then(|bytes| parse_manifest(&bytes)).is_ok()
}

fn parse_manifest_json(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(METADATA_TOO_LARGE.into());
    }
    parse_json(bytes)
}

fn parse_manifest(bytes: &[u8]) -> Result<Value, String> {
    let value = parse_manifest_json(bytes)?;
    validate_manifest(&value)?;
    Ok(value)
}

fn validate_manifest(value: &Value) -> Result<(), String> {
    validate_advertised_versions(value)?;
    validate_manifest_entries(value)
}

fn validate_advertised_versions(value: &Value) -> Result<(), String> {
    let versions = value["versions"].as_array().ok_or("官方版本清单格式无效")?;
    for kind in ["release", "snapshot"] {
        let latest = value["latest"][kind].as_str().ok_or("官方版本清单缺少最新版本信息")?;
        // A release can also be the latest snapshot until the next preview.
        let expected = if value["latest"]["release"] == latest { "release" } else { kind };
        if !versions.iter().any(|version| version["id"] == latest && version["type"] == expected) {
            return Err("官方版本清单缺少最新版本信息".into());
        }
    }
    Ok(())
}

fn validate_manifest_entries(value: &Value) -> Result<(), String> {
    let versions = value["versions"].as_array().ok_or("官方版本清单格式无效")?;
    for version in versions {
        let id = version["id"].as_str().ok_or("版本 entry 缺少 ID")?;
        validate_id(id)?;
        let url = version["url"].as_str().ok_or("版本 entry 缺少 URL")?;
        trusted_url(url)?;
        let parsed = reqwest::Url::parse(url).map_err(|_| "版本元数据 URL 无效")?;
        if !matches!(
            parsed.host_str(),
            Some(
                "piston-meta.mojang.com"
                    | "piston-data.mojang.com"
                    | "launchermeta.mojang.com"
                    | "launcher.mojang.com"
            )
        ) {
            return Err("版本 entry 必须保留原始 Mojang 官方 URL".into());
        }
        if !version["sha1"].as_str().is_some_and(valid_sha1) {
            return Err("版本 entry 缺少有效 SHA-1".into());
        }
    }
    Ok(())
}

fn manifest_cache_file(mirror: bool) -> &'static str {
    if mirror {
        "version-manifest-bmclapi.json"
    } else {
        "version-manifest-mojang.json"
    }
}

async fn read_manifest_cache(state: &LauncherState, file: &str) -> Option<Value> {
    let directory = state.data_dir.clone();
    let file = file.to_owned();
    tokio::task::spawn_blocking(move || read_manifest_cache_sync(&directory, &file)).await.ok()?
}

async fn profile_ownership_manifests(state: &LauncherState) -> Vec<Value> {
    let mut manifests = Vec::new();
    for file in [manifest_cache_file(false), manifest_cache_file(true)] {
        if let Some(manifest) = read_manifest_cache(state, file).await {
            manifests.push(manifest);
        }
    }
    manifests
}

async fn cache_manifest(state: &LauncherState, bytes: &[u8], mirror: bool) {
    let cache = state.data_dir.join(manifest_cache_file(mirror));
    let temp = state
        .data_dir
        .join(format!("manifest-{}.tmp", uuid::Uuid::new_v4()));
    if tokio::fs::write(&temp, bytes).await.is_ok() {
        if tokio::fs::rename(&temp, cache).await.is_err() {
            let _ = tokio::fs::remove_file(temp).await;
        }
    }
}

// Older caches can contain two different hashes for the same version.
fn prefer_cached_publisher(manifests: &mut [Value], publisher: Option<usize>) {
    let Some(index) = publisher else { return };
    let (before, rest) = manifests.split_at_mut(index);
    let (official, after) = rest.split_first_mut().unwrap();
    let hashes: HashMap<_, _> = official["versions"].as_array().into_iter().flatten()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry["sha1"].as_str()?))).collect();
    for manifest in before.iter_mut().chain(after) {
        if let Some(entries) = manifest.get_mut("versions").and_then(Value::as_array_mut) {
            entries.retain(|entry| {
                let Some(hash) = entry["id"].as_str().and_then(|id| hashes.get(id)) else { return true };
                entry["sha1"].as_str().is_some_and(|sha| hash.eq_ignore_ascii_case(sha))
            });
        }
    }
}

async fn read_cached_manifests(state: &LauncherState, source: &str) -> Result<Vec<Value>, String> {
    read_cached_manifests_with_origin(state, source).await.map(|(manifests, _)| manifests)
}

async fn cached_catalog(state: &LauncherState, source: &str) -> Result<Option<Value>, String> {
    // A publisher cache usable for pins or a mirror filtered by those pins
    // can lack a selectable latest version.
    Ok(read_cached_manifests(state, source).await?.into_iter()
        .find(|manifest| validate_advertised_versions(manifest).is_ok()))
}

async fn read_cached_manifests_with_origin(state: &LauncherState, source: &str) -> Result<(Vec<Value>, Option<usize>), String> {
    let mut files = download_url_candidates(MANIFEST_URL, source)?
        .into_iter()
        .map(|candidate| manifest_cache_file(candidate.mirror))
        .collect::<Vec<_>>();
    if source != "official" {
        // Legacy caches have unknown origin and cannot establish an official hash chain.
        files.push("official-version-manifest.json");
    }
    let mut manifests = Vec::new();
    let mut publisher = None;
    for file in files {
        if let Some(value) = read_manifest_cache(state, file).await {
            if file == manifest_cache_file(false) {
                publisher = Some(manifests.len());
            }
            manifests.push(value);
        }
    }
    prefer_cached_publisher(&mut manifests, publisher);
    Ok((manifests, publisher))
}

/// An oversized manifest fails validation before there is any JSON to
/// parse. An ordinary network failure leaves the probe verdict intact.
async fn fetch_manifest_candidate(
    state: &LauncherState,
    candidate: &UrlCandidate,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
) -> Result<Result<Vec<u8>, String>, String> {
    let result = fetch_metadata_candidate(state.client()?, &candidate.url, MAX_MANIFEST_BYTES, resolver, control).await?;
    if matches!(&result, Err(error) if error == METADATA_TOO_LARGE) {
        crate::source_select::invalid_manifest(state, candidate.mirror);
    }
    Ok(result)
}

async fn manifest_with_resolver(
    state: &LauncherState,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    let mut errors = Vec::new();
    for candidate in download_url_candidates(MANIFEST_URL, source)? {
        let result = match fetch_manifest_candidate(state, &candidate, resolver, None).await {
            Ok(result) => result,
            // Without a usable client no origin can answer, but the cache still can.
            Err(error) => return cached_catalog(state, source).await?.ok_or(error),
        };
        let error = match result {
            Ok(bytes) => match parse_manifest(&bytes) {
                Ok(value) => {
                    cache_manifest(state, &bytes, candidate.mirror).await;
                    return Ok(value);
                }
                Err(error) => {
                    crate::source_select::invalid_manifest(state, candidate.mirror);
                    error
                }
            },
            Err(error) => error,
        };
        errors.push(format!("{}：{error}", candidate.url));
    }
    cached_catalog(state, source).await?
        .ok_or_else(|| format!("元数据候选均失败：{}", errors.join("；")))
}

pub async fn manifest(state: &LauncherState) -> Result<Value, String> {
    let source = crate::source_select::passive_download_source(state, &state.snapshot()?.config.download_source).await?;
    manifest_with_resolver(state, &source, &identity_url).await
}

pub async fn list_versions(state: &LauncherState) -> Result<Value, String> {
    let data = manifest(state).await?;
    let versions: Vec<Value> = data["versions"]
        .as_array()
        .ok_or("官方版本列表为空")?
        .iter()
        .map(|v| {
            json!({
                "id": v["id"], "type": v["type"], "releaseTime": v["releaseTime"], "url": v["url"]
            })
        })
        .collect();
    Ok(
        json!({ "latestRelease": data["latest"]["release"], "latestSnapshot": data["latest"]["snapshot"], "versions": versions }),
    )
}

pub fn scan_versions(config: &Config) -> Vec<InstalledVersion> {
    scan_versions_with_data_dir(config, scan_data_dir().as_deref())
}

fn scan_versions_with_data_dir(config: &Config, data_dir: Option<&Path>) -> Vec<InstalledVersion> {
    let Ok(root) = crate::processes::configured_game_root(Path::new(&config.game_directory)) else {
        return vec![];
    };
    scan_versions_at_root(&root, &config.download_source, data_dir)
}

/// Scan one already verified game root. Read-only: it only enumerates
/// `versions/*` and reads profile JSON, never following a link out of the root.
pub(crate) fn scan_versions_at_root(
    root: &Path,
    download_source: &str,
    data_dir: Option<&Path>,
) -> Vec<InstalledVersion> {
    let manifests = data_dir
        .map(|dir| read_cached_manifests_sync(dir, download_source))
        .unwrap_or_default();
    scan_versions_at_root_with_manifests(root, data_dir, manifests, None)
}

pub(crate) fn scan_versions_at_root_with_owned(
    root: &Path,
    source: &str,
    data_dir: Option<&Path>,
    owned_profiles: Option<&std::collections::BTreeMap<String, String>>,
) -> Vec<InstalledVersion> {
    let manifests = data_dir
        .map(|dir| read_cached_manifests_sync(dir, source))
        .unwrap_or_default();
    scan_versions_at_root_with_manifests(root, data_dir, manifests, owned_profiles)
}

fn scan_versions_at_root_with_manifests(
    root: &Path,
    data_dir: Option<&Path>,
    manifests: Vec<Value>,
    owned_profiles: Option<&std::collections::BTreeMap<String, String>>,
) -> Vec<InstalledVersion> {
    #[cfg(test)]
    SCAN_PATHS
        .lock()
        .expect("scan path list")
        .push(root.to_path_buf());
    let Ok(versions) = safe_join(root, "versions") else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(versions) else {
        return vec![];
    };
    let mut result = Vec::new();
    let mut walked = 0_usize;
    for entry in entries.flatten() {
        walked += 1;
        // A version list is bounded; a runaway folder must not stall startup.
        if walked > 20_000 {
            break;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        if validate_id(&id).is_err() {
            continue;
        }
        let Ok(path) = safe_join(root, &format!("versions/{id}/{id}.json")) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let resolved = resolve_local_chain_owned(root, &id, data_dir, &manifests, owned_profiles);
        let (metadata, has_client, reason, reason_code, java_major, loader, loader_version, effective_loader) = match resolved {
            Ok(resolution) => {
                let LocalResolution { metadata, loader, loader_version, effective_loader, .. } = resolution;
                let client_id = metadata["_launcherClientId"].as_str().unwrap_or(&id).to_owned();
                let installed = safe_join(root, &format!("versions/{client_id}/{client_id}.jar"))
                    .is_ok_and(|p| p.is_file());
                let (reason, reason_code) = if !valid_main_class(&metadata) {
                    (
                        Some("版本主类格式无效".into()),
                        Some("invalidMainClass".to_owned()),
                    )
                } else if !installed {
                    (
                        Some("继承的原版客户端尚未安装完成；请安装或修复版本".into()),
                        Some(scan_missing_base_code(&id, &client_id).to_owned()),
                    )
                } else {
                    (None, None)
                };
                let java_major = Some(required_java_major(&metadata));
                (metadata, installed, reason, reason_code, java_major, loader, loader_version, effective_loader)
            }
            // A PCL or HMCL instance whose vanilla base folder is absent (a
            // shared or freshly downloaded .minecraft, or a deleted base).
            // Launch preparation installs an official base, so this is the
            // repairable state, never an unreadable profile.
            Err(LocalResolveError::BaseMissing(base)) => {
                (
                    json!({}),
                    false,
                    Some(format!("缺少继承版本 {base}，请先安装原版")),
                    Some("baseMissing".to_owned()),
                    None,
                    "vanilla".into(),
                    String::new(),
                    None,
                )
            }
            Err(LocalResolveError::Other(error)) => {
                let code = scan_error_code(&error);
                (
                    json!({}),
                    false,
                    Some(error),
                    Some(code.to_owned()),
                    None,
                    "vanilla".into(),
                    String::new(),
                    None,
                )
            }
        };
        result.push(InstalledVersion {
            id,
            version_type: metadata["type"].as_str().unwrap_or("custom").into(),
            installed: has_client,
            launchable: reason.is_none(),
            reason,
            reason_code,
            java_major,
            loader,
            loader_version,
            effective_loader,
        });
    }
    result.sort_by(|a, b| b.id.cmp(&a.id));
    result
}

/// Test-only record of `versions/` folders scanned, so bootstrap can be checked
/// to scan each configured folder exactly once. Paths keep tests that run in
/// parallel from counting each other.
#[cfg(test)]
pub(crate) static SCAN_PATHS: std::sync::Mutex<Vec<std::path::PathBuf>> =
    std::sync::Mutex::new(Vec::new());

/// A stable code for a version folder that exists but cannot launch. The UI
/// translates it and keeps the folder listed; it is not "missing".
fn scan_error_code(error: &str) -> &'static str {
    if error.starts_with(crate::errors::LOADER_REINSTALL_PREFIX) {
        "loaderDamaged"
    } else if error.contains("请先安装目标 Minecraft 版本")
        || error.contains("缺少已校验的原版版本元数据")
        || error.contains("继承的原版客户端")
        || error.contains("继承元数据")
    {
        "baseMissing"
    } else if error.contains("主类") {
        "invalidMainClass"
    } else {
        "metadataInvalid"
    }
}

/// Whether the missing client belongs to the scanned folder itself or to the
/// base it inherits. Both keep the folder, but the interface says which file
/// to repair. The merged metadata no longer has `inheritsFrom`; the client id
/// the resolver chose says whose jar it is.
fn scan_missing_base_code(id: &str, client_id: &str) -> &'static str {
    if client_id == id {
        "clientJarMissing"
    } else {
        "baseMissing"
    }
}

pub(crate) fn supported_main_class(metadata: &Value) -> bool {
    matches!(
        metadata["mainClass"].as_str(),
        Some("net.minecraft.client.main.Main" | "net.minecraft.client.Minecraft")
    )
}

fn valid_main_class(metadata: &Value) -> bool {
    metadata["mainClass"].as_str().is_some_and(|name| {
        !name.is_empty()
            && name.len() < 256
            && name.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
            })
    })
}

pub(crate) fn library_key(library: &Value) -> String {
    let name = library["name"].as_str().unwrap_or_default();
    let (coordinate, extension) = name.split_once('@').unwrap_or((name, "jar"));
    let parts: Vec<_> = coordinate.split(':').collect();
    if parts.len() >= 3 {
        format!(
            "{}:{}:{}@{}",
            parts[0],
            parts[1],
            parts.get(3).copied().unwrap_or(""),
            extension
        )
    } else {
        name.into()
    }
}

/// Merge parent -> child while retaining Mojang's client download definition.
/// Child libraries override the same group/artifact/classifier independent of version.
pub(crate) fn merge_metadata(parent: &Value, child: &Value) -> Result<Value, String> {
    let mut merged = parent
        .as_object()
        .ok_or("父版本元数据不是 JSON 对象")?
        .clone();
    let child_object = child.as_object().ok_or("子版本元数据不是 JSON 对象")?;
    for (key, value) in child_object {
        if key == "javaVersion" && required_java_major(child) <= required_java_major(parent) {
            continue;
        }
        if !matches!(
            key.as_str(),
            "inheritsFrom"
                | "libraries"
                | "arguments"
                | "downloads"
                | "_launcherClientId"
                | "_launcherBaseId"
        ) {
            merged.insert(key.clone(), value.clone());
        }
    }
    let mut libraries: Vec<Value> = child["libraries"].as_array().cloned().unwrap_or_default();
    let overrides: HashSet<_> = libraries.iter().map(library_key).collect();
    libraries.extend(
        parent["libraries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|library| !overrides.contains(&library_key(library)))
            .cloned(),
    );
    merged.insert("libraries".into(), Value::Array(libraries));
    let mut arguments = parent["arguments"].as_object().cloned().unwrap_or_default();
    if let Some(child_arguments) = child["arguments"].as_object() {
        // Modern arrays extend the implicit arguments of a legacy parent.
        if arguments.is_empty() && !child["minecraftArguments"].is_string() {
            if let Some(legacy) = parent["minecraftArguments"].as_str() {
                let game = shell_words::split(legacy).map_err(|e| e.to_string())?;
                arguments.insert("game".into(), json!(game));
                arguments.insert("jvm".into(), json!([
                    "-Djava.library.path=${natives_directory}", "-cp", "${classpath}"
                ]));
                merged.remove("_launcherLegacyGameArguments");
            }
        }
        for (kind, values) in child_arguments {
            let mut inherited = arguments
                .get(kind)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            inherited.extend(
                values
                    .as_array()
                    .ok_or("继承启动参数必须为数组")?
                    .iter()
                    .cloned(),
            );
            arguments.insert(kind.clone(), Value::Array(inherited));
        }
    }
    if !arguments.is_empty() {
        merged.insert("arguments".into(), Value::Object(arguments));
    }
    // Some Forge generations retain minecraftArguments although their vanilla
    // parent already has arguments.game. In that case the child is the complete
    // game-argument list; choosing the parent's array drops Forge's tweak/FML flags.
    if let Some(legacy) = child.get("minecraftArguments").and_then(Value::as_str) {
        merged.insert("_launcherLegacyGameArguments".into(), legacy.into());
    }
    merged.remove("inheritsFrom");
    Ok(Value::Object(merged))
}

/// `minecraft` is the vanilla version inside the last profile when that one is
/// a complete profile under another name; otherwise the last profile is it.
fn merge_chain(mut chain: Vec<Value>, minecraft: Option<String>) -> Result<Value, String> {
    let base = chain.pop().ok_or("版本继承链为空")?;
    let client_id = base["id"].as_str().ok_or("原版元数据缺少 ID")?.to_owned();
    let mut metadata = base;
    for child in chain.into_iter().rev() {
        metadata = merge_metadata(&metadata, &child)?;
    }
    metadata["_launcherBaseId"] = minecraft.unwrap_or_else(|| client_id.clone()).into();
    metadata["_launcherClientId"] = client_id.into();
    Ok(metadata)
}

#[cfg(test)]
pub(crate) fn resolve_local_metadata(root: &Path, id: &str) -> Result<Value, String> {
    resolve_local_chain(root, id, None, &[]).map_err(LocalResolveError::into_message)
}

/// The Java major that starting `id` from `root` would choose from local
/// profiles, using the same rule as `java_constraint`. `None` means no readable
/// profile is known here, so the runtime sweep must keep every runtime rather
/// than guess.
pub(crate) fn local_profile_java_major(
    root: &Path,
    id: &str,
    data_dir: Option<&Path>,
    source: &str,
) -> Option<u32> {
    let manifests = data_dir
        .map(|dir| read_cached_manifests_sync(dir, source))
        .unwrap_or_default();
    let metadata = resolve_local_chain(root, id, data_dir, &manifests).ok()?;
    Some(required_java_major(&metadata))
}

/// Why the local resolver could not build a version's metadata. The scan must
/// tell an absent inherited base (repairable: launch preparation installs an
/// official base) from a profile it cannot read or trust.
#[derive(Debug)]
enum LocalResolveError {
    /// The profile of a version the scanned folder inherits does not exist.
    BaseMissing(String),
    Other(String),
}

impl LocalResolveError {
    #[cfg(test)]
    fn into_message(self) -> String {
        match self {
            Self::BaseMissing(base) => format!("缺少继承版本 {base}，请先安装原版"),
            Self::Other(message) => message,
        }
    }
}

impl From<String> for LocalResolveError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for LocalResolveError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

struct LocalResolution {
    metadata: Value,
    unverified_official: bool,
    loader: String,
    loader_version: String,
    effective_loader: Option<(String, String, bool)>,
}

fn resolve_local_chain(
    root: &Path,
    id: &str,
    data_dir: Option<&Path>,
    manifests: &[Value],
) -> Result<Value, LocalResolveError> {
    resolve_local_chain_owned(root, id, data_dir, manifests, None)
        .map(|resolution| resolution.metadata)
}

fn resolve_local_chain_owned(
    root: &Path,
    id: &str,
    data_dir: Option<&Path>,
    manifests: &[Value],
    owned_profiles: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<LocalResolution, LocalResolveError> {
    let mut chain = Vec::new();
    let mut minecraft = None;
    let mut visited = HashSet::new();
    let mut current = id.to_owned();
    let mut loader = None;
    let mut build = None;
    let mut parent_loader = None;
    let mut parent_build = None;
    let mut own_loader = None;
    let mut has_parent = false;
    let mut first = true;
    let mut unverified_official = false;
    loop {
        validate_id(&current)?;
        if chain.len() >= 16 || !visited.insert(current.clone()) {
            return Err("版本继承循环或超过 16 层".into());
        }
        let path = safe_join(root, &format!("versions/{current}/{current}.json"))?;
        let local_bytes = read_local_profile(&path, &current);
        let owned = owned_profiles.is_some_and(|owned| {
            local_bytes.as_deref().is_ok_and(|bytes| {
                crate::instances::profile_hash_matches(owned, &path, bytes)
            })
        });
        if matches!(&local_bytes, Err(error) if error == VERSION_PROFILE_TOO_LARGE) {
            return Err(VERSION_PROFILE_TOO_LARGE.into());
        }
        let local = local_bytes
            .as_deref()
            .ok()
            .and_then(|bytes| parse_json(bytes).ok())
            .map(crate::merged_profile::normalized);
        // An official vanilla id listed in an allowed manifest is always a
        // terminal vanilla profile; ignore any local inheritsFrom/jar fields.
        let listed_in_manifest = manifests
            .iter()
            .any(|manifest| manifest_version(manifest, &current).is_ok());
        let parent = if listed_in_manifest {
            None
        } else {
            local
                .as_ref()
                .and_then(|metadata| crate::merged_profile::parent(metadata, &current))
                .map(str::to_owned)
        };
        if parent.is_none() {
            if let Some(verified) = local_bytes
                .as_deref()
                .ok()
                .and_then(|bytes| verify_bytes_against_manifests(bytes, &current, manifests))
                .or_else(|| {
                    data_dir.and_then(|dir| {
                        verified_cached_profile_with_manifests(dir, &current, manifests)
                    })
                })
            {
                chain.push(verified);
                break;
            }
            // Scanning can describe a broken official profile. A shortcut
            // must not rely on its unverified features.
            unverified_official = listed_in_manifest;
        }
        let metadata = match local {
            Some(metadata) => metadata,
            None => {
                // Only an inherited version can be "missing": the scanned
                // folder's own profile was just found.
                if !chain.is_empty()
                    && matches!(
                        fs::symlink_metadata(&path),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound
                    )
                {
                    return Err(LocalResolveError::BaseMissing(current));
                }
                parse_json(&local_bytes?)?
            }
        };
        if metadata["id"].as_str() != Some(current.as_str())
            && (listed_in_manifest || !local_profile_matches(&metadata, root, &current)
                || metadata["id"].as_str().is_some_and(|id| manifests.iter().any(|m| manifest_version(m, id).is_ok())))
        {
            return Err(format!("版本目录与元数据 ID 不匹配：{current}").into());
        }
        if parent.is_none() && !listed_in_manifest {
            minecraft = crate::merged_profile::minecraft_version(&metadata);
        }
        if parent.is_none() && minecraft.is_none() && !supported_main_class(&metadata) {
            // Only a version that would be refused pays for opening its JAR.
            if !listed_in_manifest {
                minecraft = crate::merged_profile::client_version(
                    &metadata,
                    &client_jar_path(root, &current, false)?,
                );
            }
            let trusted_owned = parent.is_none()
                && !listed_in_manifest
                && owned
                && crate::merged_profile::is_complete(&metadata)
                && local_profile_matches(&metadata, root, &current)
                && valid_main_class(&metadata);
            if minecraft.is_none() && !trusted_owned {
                return Err("独立第三方版本缺少可验证的原版继承关系".into());
            }
        }
        if !listed_in_manifest {
            if first {
                own_loader = crate::resources::profile_loader(&metadata);
                has_parent = parent.is_some();
            }
            crate::resources::apply_profile_loader(&metadata, &mut loader, &mut build);
            if !first {
                crate::resources::apply_profile_loader(&metadata, &mut parent_loader, &mut parent_build);
            }
        }
        first = false;
        chain.push(metadata);
        if let Some(parent) = parent {
            current = parent;
        } else {
            break;
        }
    }
    let metadata = merge_chain(chain, minecraft)?;
    let base = metadata["_launcherBaseId"].as_str().unwrap_or(id).to_owned();
    let strip = |build: Option<String>| {
        let build = build.unwrap_or_default();
        build.strip_prefix(&format!("{base}-")).unwrap_or(&build).to_owned()
    };
    let loader = loader.unwrap_or_else(|| "vanilla".into());
    let loader_version = strip(build);
    let effective_loader = if has_parent {
        let parent_loader = parent_loader.unwrap_or_else(|| "vanilla".into());
        let parent_build = strip(parent_build);
        match own_loader {
            Some((kind, version)) => {
                let version = version.strip_prefix(&format!("{base}-")).unwrap_or(&version).to_owned();
                if parent_loader == "vanilla" && !version.is_empty() {
                    Some((kind.to_owned(), version, true))
                } else if kind != parent_loader || (!version.is_empty() && version != parent_build) {
                    None
                } else {
                    Some((parent_loader, parent_build, false))
                }
            }
            None => Some((parent_loader, parent_build, false)),
        }
    } else {
        None
    };
    Ok(LocalResolution { metadata, unverified_official, loader, loader_version, effective_loader })
}

fn local_profile_matches(profile: &Value, root: &Path, folder: &str) -> bool {
    profile["id"].as_str().is_some_and(|id| crate::instances::same_version_folder(root, id, folder))
}

pub(crate) fn read_local_profile(path: &Path, id: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = fs::File::open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("缺少继承版本 {id}，请先安装原版")
        } else {
            format!("读取版本元数据失败：{error}")
        }
    })?;
    #[cfg(test)]
    note_profile_read(path);
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    let mut bytes = Vec::new();
    file.take(VERSION_PROFILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    Ok(bytes)
}

#[cfg(test)]
thread_local! {
    static PROFILE_READ_LOG: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn note_profile_read(path: &Path) {
    PROFILE_READ_LOG.with(|log| log.borrow_mut().push(path.to_path_buf()));
}

#[cfg(test)]
pub(crate) fn reset_profile_reads() {
    PROFILE_READ_LOG.with(|log| log.borrow_mut().clear());
}

#[cfg(test)]
pub(crate) fn take_profile_reads() -> Vec<PathBuf> {
    PROFILE_READ_LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
}

pub(crate) async fn resolve_metadata(
    state: &LauncherState,
    id: &str,
    root: &Path,
) -> Result<Value, String> {
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    resolve_metadata_with_source(state, id, root, &source).await
}

async fn resolve_metadata_with_source(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
) -> Result<Value, String> {
    resolve_metadata_resolved(state, id, root, source, &identity_url).await
}

async fn resolve_metadata_resolved(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    resolve_metadata_at_roots(state, id, root, None, source, resolver).await
}

async fn is_official_id_in_allowed_manifests(
    state: &LauncherState,
    id: &str,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
    prefetched: &mut Option<Vec<(bool, Vec<u8>, Value)>>,
) -> Result<bool, String> {
    let cached = read_cached_manifests(state, source).await?;
    if cached
        .iter()
        .any(|manifest| manifest_version(manifest, id).is_ok())
    {
        return Ok(true);
    }
    if cached.iter().any(|manifest| validate_advertised_versions(manifest).is_ok()) {
        return Ok(false);
    }
    if prefetched.is_none() {
        let mut fetched = Vec::new();
        for candidate in download_url_candidates(MANIFEST_URL, source)? {
            let Ok(bytes) = fetch_manifest_candidate(state, &candidate, resolver, control).await? else {
                continue;
            };
            let Ok(manifest) = parse_json(&bytes) else {
                crate::source_select::invalid_manifest(state, candidate.mirror);
                continue;
            };
            let valid = validate_manifest(&manifest).is_ok();
            if !valid {
                crate::source_select::invalid_manifest(state, candidate.mirror);
                if candidate.mirror {
                    continue;
                }
            }
            // Keep publisher hashes for the terminal parent even if another entry is malformed.
            let listed = valid && manifest_version(&manifest, id).is_ok();
            fetched.push((candidate.mirror, bytes, manifest));
            if listed {
                break;
            }
        }
        *prefetched = Some(fetched);
    }
    Ok(prefetched.as_deref().is_some_and(|list| {
        list.iter()
            .any(|(_, _, manifest)| manifest_digest(manifest, id).is_some())
    }))
}

async fn resolve_metadata_at_roots(
    state: &LauncherState,
    id: &str,
    root: &Path,
    preview_cache: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    let mut current = id.to_owned();
    let mut minecraft = None;
    let mut prefetched_manifests: Option<Vec<(bool, Vec<u8>, Value)>> = None;
    let owned_profiles = state
        .snapshot()
        .map(|data| data.owned_profiles)
        .unwrap_or_default();
    loop {
        validate_id(&current)?;
        if chain.len() >= 16 || !visited.insert(current.clone()) {
            return Err("版本继承循环或超过 16 层".into());
        }
        let path = safe_join(root, &format!("versions/{current}/{current}.json"))?;
        let bytes = read_version_profile(&path).await?;
        let local = match bytes.as_deref().map(parse_json) {
            Some(Ok(metadata)) => Some(crate::merged_profile::normalized(metadata)),
            Some(Err(_)) if known_loader_profile(state, &current)? => {
                return Err(format!(
                    "{}{current}",
                    crate::errors::LOADER_REINSTALL_PREFIX
                ));
            }
            // A corrupt vanilla profile is classified only against the verified
            // metadata at the terminal owner, and must not be replaced by name alone.
            Some(Err(_)) | None => None,
        };
        // A case rename must never turn a publisher id into a custom loader.
        if let Some(declared) = local.as_ref().and_then(|profile| profile["id"].as_str())
            .filter(|id| *id != current && crate::instances::same_version_folder(root, id, &current))
        {
            if is_official_id_in_allowed_manifests(
                state, declared, source, resolver, preview_cache.is_none().then_some(&state.control),
                &mut prefetched_manifests,
            ).await? {
                return Err(format!("版本目录与元数据 ID 不匹配：{current}"));
            }
        }
        let local_parent = local
            .as_ref()
            .and_then(|metadata| crate::merged_profile::parent(metadata, &current))
            .map(str::to_owned);
        // Never allow a tampered vanilla JSON (adding inheritsFrom/jar) to pose
        // as a loader child and inject arguments, mainClass, logging, or libraries.
        let names_parent = local_parent.is_some();
        let parent = match local_parent {
            Some(parent)
                if !is_official_id_in_allowed_manifests(
                    state,
                    &current,
                    source,
                    resolver,
                    preview_cache.is_none().then_some(&state.control),
                    &mut prefetched_manifests,
                )
                .await? =>
            {
                Some(parent)
            }
            _ => None,
        };
        // A recorded hash never stands in for Mojang's: an id listed in an
        // allowed manifest is always verified against its manifest entry, so a
        // profile Voxelight once wrote over an official one is replaced, not
        // trusted. A refused parent above already proved the id is listed.
        let trusted_owned = parent.is_none()
            && !names_parent
            && bytes.as_deref().is_some_and(|bytes| {
                crate::instances::profile_hash_matches(&owned_profiles, &path, bytes)
            })
            && !read_cached_manifests(state, source)
                .await?
                .iter()
                .chain(prefetched_manifests.iter().flatten().map(|(_, _, manifest)| manifest))
                .any(|manifest| manifest_version(manifest, &current).is_ok());
        if let Some(parent) = parent {
            let metadata = local.ok_or("继承元数据丢失")?;
            if !local_profile_matches(&metadata, root, &current)
                || (metadata.get("mainClass").is_some() && !valid_main_class(&metadata))
            {
                if known_loader_profile(state, &current)? {
                    return Err(format!(
                        "{}{current}",
                        crate::errors::LOADER_REINSTALL_PREFIX
                    ));
                }
                return Err("第三方版本 ID 或主类格式无效".into());
            }
            chain.push(metadata);
            current = parent;
        } else if let Some((profile, base)) = complete_profile(
            state,
            local.clone().filter(|_| !names_parent),
            root,
            &current,
            source,
            resolver,
            preview_cache.is_none().then_some(&state.control),
            &mut prefetched_manifests,
        )
        .await
        // A copy we wrote starts as it is when nothing says what it contains.
        .or_else(|error| if trusted_owned { Ok(None) } else { Err(error) })?
        {
            // The folder belongs to another launcher and has no vanilla
            // version beside it, so Mojang's profile of the version it
            // contains is kept in the launcher's own cache.
            let cache = match preview_cache {
                Some(cache) => cache.to_path_buf(),
                None => safe_join(&state.data_dir, "verified-profiles")?,
            };
            let official = official_metadata_at_paths_with_prefetched(
                state,
                &base,
                &cache,
                Some(root),
                source,
                resolver,
                prefetched_manifests.as_deref(),
                preview_cache.is_none().then_some(current.as_str()),
            )
            .await?;
            chain.push(crate::merged_profile::with_official(profile, &official));
            minecraft = Some(base);
            break;
        } else if trusted_owned {
            // Voxelight wrote this profile itself (its hash is recorded), so a
            // named instance profile is trusted without a Mojang manifest entry.
            let metadata = local.ok_or("实例版本配置缺失")?;
            if !local_profile_matches(&metadata, root, &current)
                || (metadata.get("mainClass").is_some() && !valid_main_class(&metadata))
            {
                return Err("实例版本配置无效".into());
            }
            minecraft = crate::merged_profile::minecraft_version(&metadata);
            chain.push(crate::merged_profile::with_newest_libraries(metadata));
            break;
        } else {
            // A mod loader's JSON is custom metadata; only this terminal parent is
            // fetched/checked against the vanilla manifest and its entry SHA-1.
            let leaf = if let Some(cache) = preview_cache {
                official_metadata_at_paths_with_prefetched(
                    state,
                    &current,
                    cache,
                    Some(root),
                    source,
                    resolver,
                    prefetched_manifests.as_deref(),
                    None,
                )
                .await?
            } else {
                official_metadata_at_paths_with_prefetched(
                    state,
                    &current,
                    root,
                    None,
                    source,
                    resolver,
                    prefetched_manifests.as_deref(),
                    None,
                )
                .await?
            };
            chain.push(leaf);
            break;
        }
    }
    merge_chain(chain, minecraft)
}

/// A complete profile that is launched as it is, with the Minecraft version it
/// contains. An id in Mojang's list never counts as one: that profile is
/// always verified against the list instead.
#[allow(clippy::too_many_arguments)]
async fn complete_profile(
    state: &LauncherState,
    local: Option<Value>,
    root: &Path,
    id: &str,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
    prefetched: &mut Option<Vec<(bool, Vec<u8>, Value)>>,
) -> Result<Option<(Value, String)>, String> {
    let Some(profile) = local.filter(|profile| {
        crate::merged_profile::is_complete(profile)
            && local_profile_matches(profile, root, id)
            && valid_main_class(profile)
    }) else {
        return Ok(None);
    };
    if is_official_id_in_allowed_manifests(state, id, source, resolver, control, prefetched).await? {
        return Ok(None);
    }
    let client = client_jar_path(root, id, false)?;
    tokio::task::spawn_blocking(move || {
        let base = crate::merged_profile::minecraft_version(&profile)
            .or_else(|| crate::merged_profile::client_version(&profile, &client));
        base.map(|base| (profile, base))
    })
    .await
    .map_err(|error| error.to_string())
}

/// Resolve only the verified base needed for a character preview. Installed
/// profiles can name their parent, but only the launcher-owned cache may be
/// written here; the game tree may simultaneously be in use by an install.
pub(crate) async fn resolve_preview_metadata(
    state: &LauncherState,
    id: Option<&str>,
    installed: &Path,
    cache: &Path,
    source: &str,
) -> Result<(String, Value), String> {
    let initial = match id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => id.to_owned(),
        None => {
            // The passive preview can reuse a valid cached latest pointer.
            // Refresh fetches on cold start, while ordinary version listing
            // retains its existing online refresh policy.
            let manifest = match cached_catalog(state, source).await? {
                Some(manifest) => manifest,
                None => manifest_with_resolver(state, source, &identity_url).await?,
            };
            manifest["latest"]["release"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("官方版本清单缺少 latest.release")?
                .to_owned()
        }
    };
    let metadata =
        resolve_metadata_at_roots(state, &initial, installed, Some(cache), source, &identity_url)
            .await?;
    let base_id = metadata["_launcherBaseId"].as_str().ok_or("角色预览缺少原版版本 ID")?.to_owned();
    Ok((base_id, metadata))
}


fn known_loader_profile(state: &LauncherState, id: &str) -> Result<bool, String> {
    if state.snapshot()?.instances.iter().any(|instance| {
        instance.version_id == id
            && (!instance.loader_version.is_empty()
                || matches!(
                    instance.loader.as_str(),
                    "fabric" | "quilt" | "forge" | "neoforge" | "optifine"
                ))
    }) {
        return Ok(true);
    }
    let id = id.to_ascii_lowercase();
    Ok(id.starts_with("fabric-loader-")
        || id.starts_with("quilt-loader-")
        || id.starts_with("fabric-")
        || id.starts_with("quilt-")
        || id.contains("-fabric-")
        || id.contains("-fabric ")
        || id.ends_with("-fabric")
        || id.contains("-quilt-")
        || id.contains("-quilt ")
        || id.ends_with("-quilt")
        || id.contains("-forge-")
        || id.contains("-forge ")
        || id.contains("-forge_")
        || id.contains("-neoforge-")
        || id.contains("-neoforge ")
        || id.contains("-neoforge_")
        || id.contains("-optifine")
        || id.contains("_optifine")
        || id.starts_with("forge-")
        || id.starts_with("neoforge-"))
}

pub fn rules_allow(rules: Option<&Value>) -> bool {
    rules_allow_feature(rules, None)
}

fn rules_allow_feature(rules: Option<&Value>, enabled: Option<&str>) -> bool {
    let Some(rules) = rules.and_then(Value::as_array) else {
        return true;
    };
    if rules.is_empty() {
        return true;
    }
    let mut allow = false;
    for rule in rules {
        let os = &rule["os"];
        if let Some(name) = os["name"].as_str() {
            if name != "windows" {
                continue;
            }
        }
        if let Some(arch) = os["arch"].as_str() {
            if !matches!(arch, "x86_64" | "amd64" | "x64") {
                continue;
            }
        }
        if let Some(pattern) = os["version"].as_str() {
            if !regex::Regex::new(pattern).is_ok_and(|re| re.is_match("10.0")) {
                continue;
            }
        }
        if let Some(features) = rule["features"].as_object() {
            if features
                .iter()
                .any(|(name, wanted)| wanted.as_bool() != Some(enabled == Some(name.as_str())))
            {
                continue;
            }
        }
        allow = rule["action"].as_str() == Some("allow");
    }
    allow
}

#[derive(Clone, Debug)]
pub(crate) struct Download {
    pub path: PathBuf,
    pub url: String,
    pub sha1: String,
    pub size: Option<u64>,
}

pub(crate) fn valid_sha1(hash: &str) -> bool {
    hash.len() == 40 && hash.bytes().all(|v| v.is_ascii_hexdigit())
}

pub(crate) fn download_from(
    value: &Value,
    root: &Path,
    destination: Option<&str>,
) -> Result<Download, String> {
    let path = destination
        .or_else(|| value["path"].as_str().filter(|_| root.ends_with("libraries")))
        .ok_or("下载资源缺少路径")?;
    let url = value["url"].as_str().ok_or("下载资源缺少 URL")?.to_owned();
    if !url.is_empty() {
        trusted_url(&url)?;
    }
    let sha1 = value["sha1"]
        .as_str()
        .ok_or("下载资源缺少 SHA-1，已拒绝未校验资源")?
        .to_ascii_lowercase();
    if !valid_sha1(&sha1) {
        return Err("下载资源 SHA-1 格式无效".into());
    }
    Ok(Download {
        path: safe_join(root, path)?,
        url,
        sha1,
        size: value["size"].as_u64(),
    })
}

pub(crate) async fn file_valid(file: &Download) -> Result<bool, String> {
    let metadata = match tokio::fs::symlink_metadata(&file.path).await {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.to_string()),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("下载目标必须是普通文件".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("拒绝通过目录联接访问下载目标".into());
        }
    }
    if file.size.is_some_and(|size| size != metadata.len()) {
        return Ok(false);
    }
    let mut input = tokio::fs::File::open(&file.path)
        .await
        .map_err(|e| e.to_string())?;
    let mut hash = Sha1::new();
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let n = input.read(&mut buffer).await.map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()) == file.sha1)
}

fn validate_mirror_file_redirect(url: &str) -> Result<(), String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| "重定向地址格式错误")?;
    if parsed.scheme() != "https"
        || parsed.port_or_known_default() != Some(443)
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return Err("镜像文件重定向必须使用无凭证、无片段的 HTTPS/443 地址".into());
    }
    Ok(())
}

pub(crate) fn mirror_download_client(data_dir: &Path, config: &Config) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("VoxelightLauncher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(180))
        .redirect(crate::request_pacing::redirect_policy(
            |next, _| validate_mirror_file_redirect(next).is_ok(),
            "too many redirects",
            "unsafe mirror file redirect",
        ));
    crate::network::for_config_builder(data_dir, config, builder)?
        .build()
        .map_err(|_| "proxy.connection".into())
}

#[derive(Clone, Copy)]
enum DownloadPolicy<'a> {
    Uncapped,
    Foreground(&'a crate::downloads::DownloadControl),
    Preview(&'a crate::downloads::DownloadControl),
}

impl DownloadPolicy<'_> {
    async fn cancellable<F: std::future::Future>(self, future: F) -> Result<F::Output, String> {
        let control = match self {
            Self::Foreground(control) => Some(control),
            _ => None,
        };
        crate::download_io::cancellable(control, future).await
    }

    async fn checkpoint(self) -> Result<(), String> {
        match self {
            Self::Foreground(control) => control.checkpoint().await,
            _ => Ok(()),
        }
    }

    async fn throttle(self, bytes: usize) -> Result<(), String> {
        match self {
            Self::Foreground(control) => control.throttle(bytes).await,
            Self::Preview(control) => control.throttle_preview(bytes).await,
            Self::Uncapped => Ok(()),
        }
    }
}

impl crate::parts::Hooks for DownloadPolicy<'_> {
    async fn cancellable<F: std::future::Future>(&self, future: F) -> Result<F::Output, String> {
        DownloadPolicy::cancellable(*self, future).await
    }
    async fn checkpoint(&self) -> Result<(), String> {
        DownloadPolicy::checkpoint(*self).await
    }
    async fn throttle(&self, bytes: usize) -> Result<(), String> {
        DownloadPolicy::throttle(*self, bytes).await
    }
    fn stall_limit(&self) -> Duration {
        match self {
            Self::Foreground(control) | Self::Preview(control) => control.stall_limit(),
            Self::Uncapped => crate::parts::STALL,
        }
    }
    async fn wait_for_stall(&self) {
        match self {
            Self::Foreground(control) => control.wait_for_stall().await,
            _ => tokio::time::sleep(self.stall_limit()).await,
        }
    }
    /// A task's downloads share its connections; a preview (no task) is
    /// left out, so it never waits behind an install.
    fn connections(&self) -> Option<&crate::downloads::Connections> {
        match self {
            Self::Foreground(control) => Some(crate::downloads::DownloadControl::connections(control)),
            Self::Preview(_) | Self::Uncapped => None,
        }
    }
}

#[derive(Debug)]
enum TransferError {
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

async fn download_once(
    client: &reqwest::Client,
    file: &Download,
    url: &str,
    policy: DownloadPolicy<'_>,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<(), TransferError> {
    trusted_url(url)?;
    let request_url = reqwest::Url::parse(&resolve_request_url(url, resolver)?).map_err(|_| "下载地址格式错误")?;
    let parent = file.path.parent().ok_or("下载路径缺少父目录")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| e.to_string())?;
    // A file transfer fails when it stalls, not when it takes long.
    let _connection = crate::parts::connection(&policy).await?;
    // A concurrent request may have started a cooldown while this one waited for a permit.
    let origin = crate::parts::origin(&request_url);
    if let Some(http) = crate::request_pacing::cooldown(&origin) {
        return Err(TransferError::Http(http));
    }
    let request = client.get(request_url).timeout(crate::parts::TRANSFER_TIMEOUT);
    let response = crate::parts::transfer_response(
        crate::parts::within_stall(&policy, request.send()).await?,
    )?;
    if response.status().is_client_error() || response.status().is_server_error() {
        let http = crate::request_pacing::HttpFailure::from_response(&response);
        // Make the deadline visible before releasing the connection permit.
        http.record(&origin, Duration::from_millis(500));
        return Err(TransferError::Http(http));
    }
    if file
        .size
        .zip(response.content_length())
        .is_some_and(|(expected, actual)| expected != actual)
    {
        return Err("下载大小与版本元数据不一致".into());
    }

    let mut part = crate::download_io::DownloadPart::create(
        parent.join(format!(".launcher-{}.part", uuid::Uuid::new_v4())),
    )
    .map_err(|error| error.to_string())?;
    let mut chunks = response.bytes_stream();
    let mut hash = Sha1::new();
    let mut size = 0u64;
    while let Some(chunk) = crate::parts::within_stall(&policy, chunks.next()).await? {
        policy.checkpoint().await?;
        let chunk = chunk.map_err(|error| error.to_string())?;
        size += chunk.len() as u64;
        if size > file.size.unwrap_or(2 * 1024 * 1024 * 1024) {
            return Err("下载文件超出预期大小".into());
        }
        hash.update(&chunk);
        part.file()
            .write_all(&chunk)
            .await
            .map_err(|error| error.to_string())?;
        policy.throttle(chunk.len()).await?;
    }
    part.file()
        .flush()
        .await
        .map_err(|error| error.to_string())?;
    part.file()
        .sync_all()
        .await
        .map_err(|error| error.to_string())?;
    if file.size.is_some_and(|expected| expected != size)
        || format!("{:x}", hash.finalize()) != file.sha1
    {
        return Err("SHA-1 或文件大小校验失败".into());
    }
    policy.checkpoint().await?;
    part.publish(&file.path)
        .map_err(|error| TransferError::Other(format!("保存已校验文件失败：{error}")))
}

/// One attempt that continues this file's part (U0266) instead of starting at
/// byte zero. The whole part is checked against the metadata SHA-1 and size
/// before it replaces the target; a part that fails is discarded.
async fn download_resumable(
    client: &reqwest::Client,
    file: &Download,
    url: &str,
    policy: DownloadPolicy<'_>,
    resolver: &(dyn Fn(&str) -> String + Sync),
    slot: &mut Option<crate::parts::ResumablePart>,
) -> Result<(), String> {
    trusted_url(url)?;
    let size = file.size.ok_or("续传需要已知的文件大小")?;
    let requested = reqwest::Url::parse(&resolve_request_url(url, resolver)?).map_err(|_| "下载地址格式错误")?;
    let parent = file.path.parent().ok_or("下载路径缺少父目录")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| e.to_string())?;
    let mut hash = Sha1::new();
    crate::parts::transfer(client.get(requested.clone()), &requested, slot, size, &policy, &|_| Ok(()), &mut |bytes| hash.update(bytes))
        .await?;
    let part = slot.take().ok_or("下载分片不可用")?;
    if format!("{:x}", hash.finalize()) != file.sha1 {
        part.discard();
        return Err("SHA-1 或文件大小校验失败".into());
    }
    // A cancel here keeps the complete part; the next attempt only checks it.
    policy.checkpoint().await?;
    crate::parts::publish_off_task(part, &file.path)
        .await
        .map_err(|error| format!("保存已校验文件失败：{error}"))
}

/// Where parts for `target` live: under the configured game root or the
/// launcher data directory that holds it, so publishing is a rename on one
/// volume. Other targets keep the one-shot download.
fn part_store_for(state: &LauncherState, file: &Download) -> Option<crate::parts::PartStore> {
    if !file.size.is_some_and(|size| size >= crate::parts::RESUME_MIN) || !valid_sha1(&file.sha1) {
        return None;
    }
    // The canonical root, as the install builds its targets from it.
    let game_root = state
        .snapshot()
        .ok()
        .and_then(|snapshot| crate::processes::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
    let folder = part_root_for(game_root, &state.data_dir, &file.path)?;
    if folder != state.data_dir.join(".launcher-temp").join("parts") {
        // Cleaned at startup even after the game directory setting changes.
        crate::parts::remember(&state.data_dir, &folder);
    }
    Some(crate::parts::PartStore::new(folder))
}

/// The parts folder for `target`: inside the root (the game root first) that
/// holds it.
fn part_root_for(game_root: Option<PathBuf>, data_dir: &Path, target: &Path) -> Option<PathBuf> {
    game_root
        .into_iter()
        .chain(std::iter::once(data_dir.to_path_buf()))
        .find(|root| !root.as_os_str().is_empty() && root.is_absolute() && target.starts_with(root))
        .map(|root| root.join(".launcher-temp").join("parts"))
}

#[cfg(test)]
pub(crate) async fn ensure_download_with_control(
    client: &reqwest::Client,
    file: &Download,
    control: Option<&crate::downloads::DownloadControl>,
) -> Result<bool, String> {
    ensure_download_with_source_and_control_resolved(client, Ok(None), file, "official", control, &identity_url).await
}

/// Uses the original metadata SHA-1 for every candidate. Mirrored files and their
/// checksums remain in the mirror's trust chain; this is not independent official signing.
pub(crate) async fn ensure_download_with_source_and_control(
    state: &LauncherState,
    file: &Download,
    source: &str,
    control: Option<&crate::downloads::DownloadControl>,
) -> Result<bool, String> {
    ensure_download_with_source_and_control_resolved_state(
        state, file, source, control, &identity_url,
    ).await
}

async fn ensure_download_with_source_and_control_resolved_state(
    state: &LauncherState,
    file: &Download,
    source: &str,
    control: Option<&crate::downloads::DownloadControl>,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<bool, String> {
    let policy = control.map_or(DownloadPolicy::Uncapped, DownloadPolicy::Foreground);
    ensure_download_with_policy(
        state.client(), state.mirror_client().map(Some), file, source, policy, resolver,
        Some(&state.data_dir), false, part_store_for(state, file).as_ref(),
    ).await
}

/// A download that is part of a loader install chain (installer jar, its
/// pre-fetched libraries, loader profile libraries). Every candidate, including
/// Mojang-hosted libraries served by a mirror, uses the allowlisted client and
/// its redirect checks, and a rejected mirror is logged before falling back.
pub(crate) async fn ensure_loader_download(
    state: &LauncherState,
    file: &Download,
    source: &str,
    control: Option<&crate::downloads::DownloadControl>,
) -> Result<bool, String> {
    let policy = control.map_or(DownloadPolicy::Uncapped, DownloadPolicy::Foreground);
    ensure_download_with_policy(
        state.client(), state.mirror_client().map(Some), file, source, policy, &identity_url,
        Some(&state.data_dir), true, part_store_for(state, file).as_ref(),
    ).await
}

#[cfg(test)]
async fn ensure_download_with_source_and_control_resolved(
    client: &reqwest::Client,
    mirror: Result<Option<&reqwest::Client>, String>,
    file: &Download,
    source: &str,
    control: Option<&crate::downloads::DownloadControl>,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<bool, String> {
    let policy = control.map_or(DownloadPolicy::Uncapped, DownloadPolicy::Foreground);
    ensure_download_with_policy(Ok(client), mirror, file, source, policy, resolver, None, false, None).await
}

pub(crate) async fn ensure_preview_download(
    client: &reqwest::Client,
    file: &Download,
    control: &crate::downloads::DownloadControl,
) -> Result<bool, String> {
    // As before, default skin bytes are fetched from their verified official
    // client URL, even when official metadata came from an enabled mirror.
    ensure_download_with_policy(Ok(client), Ok(None), file, "official", DownloadPolicy::Preview(control), &identity_url, None, false, None).await
}

/// `client` is only needed when the file is not already in place, so an
/// unusable proxy setting never stops a fully cached launch.
async fn ensure_download_with_policy(
    client: Result<&reqwest::Client, String>,
    mirror: Result<Option<&reqwest::Client>, String>,
    file: &Download,
    source: &str,
    policy: DownloadPolicy<'_>,
    resolver: &(dyn Fn(&str) -> String + Sync),
    fallback_data_dir: Option<&Path>,
    loader_install: bool,
    parts: Option<&crate::parts::PartStore>,
) -> Result<bool, String> {
    policy.checkpoint().await?;
    if file_valid(file).await? {
        return Ok(false);
    }
    // Files of 1 MiB or more continue their part across attempts, cancels and
    // restarts. Without a part (held by another download, or none applies)
    // the file is fetched in one go as before.
    let key = parts
        .and(file.size.filter(|size| *size >= crate::parts::RESUME_MIN))
        .and_then(|size| crate::parts::PartKey::new(crate::parts::Algo::Sha1, &file.sha1, size));
    let open_part = || -> Option<crate::parts::ResumablePart> {
        let (store, key, size) = (parts?, key.as_ref()?, file.size?);
        store.open(key, size).ok().flatten()
    };
    let mut slot = open_part();
    if file.url.is_empty() {
        return Err(format!(
            "{}{}；请重新安装对应加载器",
            crate::errors::LOADER_ARTIFACT_MISSING_PREFIX,
            file.path.display()
        ));
    }
    let client = client?;
    let candidates = download_url_candidates(&file.url, source)?;
    if candidates.iter().any(|candidate| candidate.mirror) && !valid_sha1(&file.sha1) {
        return Err("镜像文件必须具有固定且有效的预期 SHA-1".into());
    }
    // The caller says whether this is a loader install; the host alone would
    // miss Mojang-hosted libraries that an installer profile also lists.
    let strict_loader = strict_loader_download(loader_install, &file.url);
    let mirror_client = if !strict_loader && candidates.iter().any(|candidate| candidate.mirror) {
        Some(mirror?.ok_or("proxy.connection")?)
    } else {
        None
    };
    let attempts = if candidates.len() == 1 { 3 } else { 1 };
    let mut errors = Vec::new();
    let mut tries = 0;
    // Bytes a candidate added during this download are not thrown away by a
    // later candidate from another origin (that one fetches in one go).
    let mut written_here = false;
    let count = candidates.len();
    for (index, candidate) in candidates.into_iter().enumerate() {
        let candidate_client = if candidate.mirror {
            mirror_client.unwrap_or(client)
        } else {
            client
        };
        let origin = resolve_request_url(&candidate.url, resolver)
            .ok()
            .and_then(|url| reqwest::Url::parse(&url).ok())
            .map(|url| crate::parts::origin(&url))
            .unwrap_or_default();
        // One try stays in reserve for each later candidate, so a source that
        // keeps adding bytes never starves the fallback to the next one.
        let reserve = count - index - 1;
        let mut attempt = 0;
        let mut refetched = false;
        while attempt < attempts && tries + reserve < MAX_DOWNLOAD_TRIES {
            policy.checkpoint().await?;
            if slot.is_none() && key.is_some() {
                slot = open_part();
            }
            let protect = written_here && slot.as_ref().is_some_and(|part| part.holds_bytes_from_another(&origin));
            if protect || !slot.as_ref().is_some_and(crate::parts::ResumablePart::complete) {
                // Try a different source immediately instead of waiting for this one.
                let budget = if reserve > 0 { Duration::ZERO } else { crate::request_pacing::RETRY_BUDGET };
                if let Err(http) = policy.cancellable(crate::request_pacing::wait_for_origin(&origin, budget)).await? {
                    errors.push(format!("{}：{}", candidate_label(&candidate.url, candidate.mirror), TransferError::Http(http)));
                    break;
                }
            }
            tries += 1;
            let before = slot.as_ref().map(crate::parts::ResumablePart::mark);
            let result = if slot.is_some() && !protect {
                download_resumable(candidate_client, file, &candidate.url, policy, resolver, &mut slot).await
                    .map_err(|error| match crate::request_pacing::HttpFailure::from_part(&error) {
                        Some(http) => TransferError::Http(http),
                        None => TransferError::Other(error),
                    })
            } else {
                download_once(candidate_client, file, &candidate.url, policy, resolver).await
            };
            if result.is_ok() && protect {
                // The file is in place; the other source's bytes are not needed.
                if let Some(part) = slot.take() {
                    part.discard();
                }
            }
            // An attempt that continued the part and added bytes does not use up
            // the budget, so a long file finishes over several interrupted
            // attempts. One that started over (a server ignoring Range) does.
            let after = slot.as_ref().map(crate::parts::ResumablePart::mark);
            let progressed = crate::parts::progressed(before.as_ref(), after.as_ref());
            written_here = slot.is_some() && (written_here || crate::parts::wrote(before.as_ref(), after.as_ref()));
            // A discarded part (failed check, wrong range) gets one fetch from
            // zero on the same candidate before the next candidate is tried.
            let discarded = before.is_some() && slot.is_none() && result.is_err();
            if !progressed && !(discarded && !refetched) {
                attempt += 1;
            }
            refetched |= discarded;
            let Err(error) = result else { return Ok(true) };
            if matches!(&error, TransferError::Other(message) if message == crate::network::Error::Authentication.code()) {
                return Err(crate::network::Error::Authentication.code().into());
            }
            // No full URL: a signed query string must not reach the log.
            errors.push(format!("{}：{error}", candidate_label(&candidate.url, candidate.mirror)));
            let delay = Duration::from_millis(500 * attempt.max(1) as u64);
            policy.checkpoint().await?;
            if let TransferError::Http(http) = error {
                if http.permanent() || http.over_budget() {
                    break;
                }
                if http.limited() {
                    if http.retry_after.is_none() {
                        http.record(&origin, delay);
                    }
                    continue;
                }
            }
            if attempt < attempts && tries + reserve < MAX_DOWNLOAD_TRIES {
                policy.cancellable(tokio::time::sleep(delay)).await?;
            }
        }
        // One record per rejected mirror, however many tries it took (the
        // reserve gives every candidate at least one).
        if candidate.mirror && strict_loader {
            if let Some(data_dir) = fallback_data_dir {
                record_loader_mirror_fallback(data_dir, LoaderMirrorStage::Artifact);
            }
        }
    }
    Err(format!(
        "资源下载失败（{}）：{}",
        file.path.file_name().unwrap_or_default().to_string_lossy(),
        errors.join("；")
    ))
}

/// Every attempt of one file, over all candidates, including attempts that
/// added bytes to its part (each later candidate keeps one in reserve).
const MAX_DOWNLOAD_TRIES: usize = 12;

/// Whether a download uses the allowlisted client for mirror candidates and logs
/// a rejected mirror: every loader-install download, plus loader hosts anywhere.
fn strict_loader_download(loader_install: bool, url: &str) -> bool {
    loader_install || reqwest::Url::parse(url).ok().is_some_and(|url| {
        loader_mirror_path(url.host_str().unwrap_or_default(), url.path()).is_some()
    })
}

/// Source label and host only, never path or query.
fn candidate_label(url: &str, mirror: bool) -> String {
    let host = reqwest::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
    format!("{}（{host}）", if mirror { "镜像" } else { "官方源" })
}

/// Like ensure_download_with_policy, `client` is only needed on a cache miss.
async fn ensure_json_download_with_source_and_control_resolved(
    client: Result<&reqwest::Client, String>,
    file: &Download,
    source: &str,
    control: Option<&crate::downloads::DownloadControl>,
    resolver: &(dyn Fn(&str) -> String + Sync),
    validate: impl Fn(&Value) -> Result<(), String>,
) -> Result<(Value, bool), String> {
    const JSON_LIMIT: u64 = 64 * 1024 * 1024;
    let limit = file.size.unwrap_or(JSON_LIMIT);
    if limit > JSON_LIMIT {
        return Err("JSON 元数据超出大小限制".into());
    }
    let parse = |bytes: &[u8]| {
        if file
            .size
            .is_some_and(|expected| expected != bytes.len() as u64)
            || format!("{:x}", Sha1::digest(bytes)) != file.sha1
        {
            return Err("SHA-1 或文件大小校验失败".into());
        }
        let value = parse_json(bytes)?;
        validate(&value)?;
        Ok(value)
    };
    if file_valid(file).await? {
        let bytes = tokio::fs::read(&file.path)
            .await
            .map_err(|e| e.to_string())?;
        if let Ok(value) = parse(&bytes) {
            return Ok((value, false));
        }
    }
    if file.url.is_empty() {
        return Err(format!(
            "{}{}；请重新安装对应加载器",
            crate::errors::LOADER_ARTIFACT_MISSING_PREFIX,
            file.path.display()
        ));
    }
    let client = client?;
    if let Some(control) = control {
        control.checkpoint().await?;
    }
    // JSON metadata never uses the dynamic-host mirror file redirect client.
    let (bytes, value, _) = crate::download_io::cancellable(
        control,
        fetch_bytes_candidates_resolved(client, &file.url, limit as usize, source, resolver, control, parse),
    ).await??;
    if let Some(control) = control {
        control.throttle(bytes.len()).await?;
    }
    let parent = file.path.parent().ok_or("下载路径缺少父目录")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| e.to_string())?;
    let mut part = crate::download_io::DownloadPart::create(
        parent.join(format!(".launcher-{}.part", uuid::Uuid::new_v4())),
    ).map_err(|e| e.to_string())?;
    part.file().write_all(&bytes).await.map_err(|e| e.to_string())?;
    part.file().flush().await.map_err(|e| e.to_string())?;
    if let Some(control) = control {
        control.checkpoint().await?;
    }
    part.publish(&file.path)
        .map_err(|e| format!("保存已校验 JSON 元数据失败：{e}"))?;
    Ok((value, true))
}

pub(crate) fn maven_path(name: &str) -> Result<String, String> {
    let (coordinate, extension) = name.split_once('@').unwrap_or((name, "jar"));
    let parts: Vec<_> = coordinate.split(':').collect();
    if !(3..=4).contains(&parts.len()) {
        return Err("无效的 Maven 库坐标".into());
    }
    for part in &parts {
        validate_id(part)?;
    }
    validate_id(extension)?;
    let classifier = parts.get(3).map(|s| format!("-{s}")).unwrap_or_default();
    Ok(format!(
        "{}/{}/{}/{}-{}{classifier}.{extension}",
        parts[0].replace('.', "/"),
        parts[1],
        parts[2],
        parts[1],
        parts[2]
    ))
}

pub(crate) fn native_only(library: &Value) -> bool {
    library.get("natives").and_then(Value::as_object).is_some_and(|entries| !entries.is_empty())
        && library["downloads"].get("artifact").is_none()
        && library.get("sha1").is_none()
}

/// Only publish a sidecar after the matching library has passed verification.
/// Without one the next install asks the publisher again, so a failure here is no error.
pub(crate) async fn cache_verified_library(path: Option<&Path>, hash: &str) {
    let Some(path) = path else { return };
    let write = async {
        tokio::fs::create_dir_all(path.parent().unwrap_or(path)).await?;
        let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut part = crate::download_io::DownloadPart::create(temp)?;
        part.file().write_all(hash.as_bytes()).await?;
        part.file().flush().await?;
        part.publish(path)
    };
    if let Err(error) = write.await {
        eprintln!("[voxelight/minecraft] cannot remember a verified library: {error}");
    }
}

#[cfg(test)]
async fn library_download(
    state: &LauncherState,
    library: &Value,
    root: &Path,
) -> Result<Option<Download>, String> {
    library_download_with_source(state, library, root, "official").await
}

#[cfg(test)]
async fn library_download_with_source(
    state: &LauncherState,
    library: &Value,
    root: &Path,
    source: &str,
) -> Result<Option<Download>, String> {
    library_download_with_source_resolved(state, library, root, source, &identity_url).await
}

#[cfg(test)]
async fn library_download_with_source_resolved(
    state: &LauncherState,
    library: &Value,
    root: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<Download>, String> {
    resolve_library_download(state, library, root, None, source, resolver).await
        .map(|entry| entry.map(|(file, _)| file))
}

/// A library of a version that is about to start. Publishers have no checksum
/// for some: OptiFine's installer makes its JAR on this PC, old Forge keeps
/// its own only in the installer, and some loaders come from a host this
/// launcher downloads nothing from. Such a file is used as the launcher that
/// installed the version left it, like a mod; it is never downloaded.
async fn launch_library(
    state: &LauncherState,
    library: &Value,
    libraries: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<(Download, Option<PathBuf>)>, String> {
    let declared = library["downloads"]["artifact"]["sha1"].as_str().or_else(|| library["sha1"].as_str());
    let name = library["name"].as_str().unwrap_or_default();
    let made_here = declared.is_none() && name.starts_with("optifine:");
    let error = if made_here {
        format!("{}{name}；请重新安装对应加载器", crate::errors::LOADER_ARTIFACT_MISSING_PREFIX)
    } else {
        match resolve_library_download(state, library, libraries, None, source, resolver).await {
            Err(error) if error != crate::downloads::CANCELLED => error,
            resolved => return resolved,
        }
    };
    let path = match library["downloads"]["artifact"]["path"].as_str() {
        Some(path) => path.to_owned(),
        None => maven_path(name)?,
    };
    let path = safe_join(libraries, &path)?;
    let declared = declared.map(str::to_owned);
    let installed = tokio::task::spawn_blocking(move || {
        let bytes = fs::read(&path).ok()?;
        zip::ZipArchive::new(std::io::Cursor::new(&bytes)).ok()?;
        let sha1 = format!("{:x}", Sha1::digest(&bytes));
        declared
            .is_none_or(|declared| declared.eq_ignore_ascii_case(&sha1))
            .then(|| Download { path, url: String::new(), sha1, size: Some(bytes.len() as u64) })
    })
    .await
    .map_err(|error| error.to_string())?;
    match installed {
        Some(file) => {
            eprintln!("[voxelight/minecraft] {name} is used as installed: {error}");
            Ok(Some((file, None)))
        }
        None => Err(error),
    }
}

pub(crate) async fn resolve_library_download(
    state: &LauncherState,
    library: &Value,
    root: &Path,
    existing_libraries: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<(Download, Option<PathBuf>)>, String> {
    if let Some(artifact) = library["downloads"].get("artifact") {
        if artifact["sha1"].as_str().is_some_and(valid_sha1) {
            let fallback_path = if artifact["path"].as_str().is_none() {
                library["name"].as_str().map(maven_path).transpose()?
            } else {
                None
            };
            return Ok(Some((download_from(artifact, root, fallback_path.as_deref())?, None)));
        }
    }
    // Older versions use Maven coordinates and a publisher sidecar checksum.
    if native_only(library) {
        return Ok(None);
    }
    // Only derive the Maven path when the publisher did not provide one. A
    // library name that is not a Maven coordinate must not fail a library
    // whose explicit artifact path is already usable.
    let path = match library["downloads"]["artifact"]["path"].as_str() {
        Some(path) => path.to_owned(),
        None => maven_path(library["name"].as_str().ok_or("依赖库缺少名称")?)?,
    };
    let base = library["url"]
        .as_str()
        .unwrap_or("https://libraries.minecraft.net/");
    let url = library["downloads"]["artifact"]["url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}/{path}", base.trim_end_matches('/')));
    let mut download = Download {
        path: safe_join(root, &path)?,
        url,
        sha1: String::new(),
        size: library["downloads"]["artifact"]["size"].as_u64().or_else(|| library["size"].as_u64()).filter(|n| *n > 0),
    };
    if let Some(hash) = library["sha1"].as_str().filter(|hash| valid_sha1(hash)) {
        download.sha1 = hash.to_ascii_lowercase();
        return Ok(Some((download, None)));
    }
    trusted_url(&download.url)?;
    let key = sha2::Sha256::digest(json!([library["name"].as_str(), path, download.url]).to_string());
    let cache = safe_join(&state.data_dir, &format!("verified-libraries/{key:x}.sha1"))?;
    if let Ok(input) = tokio::fs::File::open(&cache).await {
        let mut hash = String::new();
        if input.take(41).read_to_string(&mut hash).await.is_ok() && valid_sha1(&hash) {
            download.sha1 = hash.to_ascii_lowercase();
            let mut local = download.clone();
            if let Some(live) = existing_libraries.filter(|_| !local.path.exists()) {
                local.path = safe_join(live, &path)?;
            }
            if file_valid(&local).await? {
                return Ok(Some((download, None)));
            }
        }
    }
    let (_, hash, _) = fetch_bytes_candidates_resolved(
        state.client()?,
        &format!("{}.sha1", download.url),
        1024,
        source,
        resolver,
        Some(&state.control),
        |bytes| {
            let checksum = std::str::from_utf8(bytes)
                .map_err(|_| "依赖校验值无效")?
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if !valid_sha1(&checksum) {
                return Err("旧版依赖缺少有效校验值".into());
            }
            Ok(checksum)
        },
    ).await?;
    download.sha1 = hash;
    Ok(Some((download, Some(cache))))
}

pub(crate) fn native_classifier(library: &Value) -> Result<Option<&Value>, String> {
    let Some(native) = library["natives"]["windows"].as_str() else {
        return Ok(None);
    };
    let name = native.replace("${arch}", "64");
    let entry = &library["downloads"]["classifiers"][&name];
    if entry.is_null() {
        return Err(format!("缺少 Windows x64 原生依赖：{name}"));
    }
    Ok(Some(entry))
}

pub(crate) fn native_download(library: &Value, root: &Path) -> Result<Option<Download>, String> {
    native_classifier(library)?.map(|entry| download_from(entry, root, None)).transpose()
}

fn manifest_version<'a>(manifest: &'a Value, id: &str) -> Result<&'a Value, String> {
    manifest["versions"]
        .as_array()
        .and_then(|versions| versions.iter().find(|v| v["id"].as_str() == Some(id)))
        .ok_or("此版本不在 Mojang 官方原版清单中；第三方安装器暂未迁移".into())
}

fn parse_official_metadata(bytes: &[u8], id: &str, expected: &str) -> Result<Value, String> {
    if !valid_sha1(expected)
        || format!("{:x}", Sha1::digest(bytes)) != expected.to_ascii_lowercase()
    {
        return Err("版本元数据 SHA-1 校验失败".into());
    }
    let metadata = parse_json(bytes)?;
    if metadata["id"].as_str() != Some(id)
        || metadata.get("inheritsFrom").is_some()
        || !supported_main_class(&metadata)
    {
        return Err("当前 Rust 核心只支持官方 Java 原版版本".into());
    }
    Ok(metadata)
}

/// A mirrored manifest is not independent official endorsement: both its entry hashes and
/// the files checked against them share the mirror's chain of trust.
pub(crate) async fn official_metadata(
    state: &LauncherState,
    id: &str,
    root: &Path,
) -> Result<Value, String> {
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    official_metadata_with_source(state, id, root, &source).await
}

async fn official_metadata_with_source(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
) -> Result<Value, String> {
    official_metadata_with_resolver(state, id, root, source, &identity_url).await
}

async fn official_metadata_with_resolver(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    official_metadata_at_paths(state, id, root, None, source, resolver).await
}

async fn official_metadata_at_paths(
    state: &LauncherState,
    id: &str,
    root: &Path,
    read_only_installed: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    official_metadata_at_paths_with_prefetched(
        state,
        id,
        root,
        read_only_installed,
        source,
        resolver,
        None,
        None,
    )
    .await
}

/// `needed_by` is the complete profile of another launcher that contains this
/// version: the player knows that name, not the one of the official profile.
#[allow(clippy::too_many_arguments)]
async fn official_metadata_at_paths_with_prefetched(
    state: &LauncherState,
    id: &str,
    root: &Path,
    read_only_installed: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    prefetched: Option<&[(bool, Vec<u8>, Value)]>,
    needed_by: Option<&str>,
) -> Result<Value, String> {
    validate_id(id)?;
    if read_only_installed.is_none() {
        crate::instances::require_version_available(state, root, id)?;
    }
    record_active_data_dir(&state.data_dir);
    let relative = format!("versions/{id}/{id}.json");
    let local_path = safe_join(root, &relative)?;
    let control = (read_only_installed.is_none() || needed_by.is_some()).then_some(&state.control);
    let installed_path = read_only_installed
        .map(|root| safe_join(root, &relative))
        .transpose()?;
    let verified_cache_path = verified_profile_path(&state.data_dir, id)?;
    let local_bytes = read_version_profile(&local_path).await?;
    let installed_bytes = match installed_path.as_ref() {
        // A vanilla sibling is optional for a complete version.
        Some(path) if needed_by.is_some() => read_version_profile(path).await.ok().flatten(),
        Some(path) => read_version_profile(path).await?,
        None => None,
    };
    let verified_cache_bytes = read_version_profile(&verified_cache_path)
        .await
        .ok()
        .flatten();
    let has_unverified_valid_local = needed_by.is_some() || local_bytes
        .as_deref()
        .is_some_and(is_valid_profile_json)
        || installed_bytes
            .as_deref()
            .is_some_and(is_valid_profile_json);
    // Offline checksums must come from a manifest origin allowed by the current source.
    let (mut cached_manifests, publisher) = read_cached_manifests_with_origin(state, source).await?;
    let disk_digest = publisher.and_then(|index| manifest_digest(&cached_manifests[index], id));
    let mut publisher_digest = prefetched.into_iter().flatten()
        .filter(|(mirror, _, manifest)| !*mirror && (disk_digest.is_none() || validate_manifest(manifest).is_ok()))
        .find_map(|(_, _, manifest)| manifest_digest(manifest, id))
        .or(disk_digest)
        .map(str::to_owned);
    if let Some(hash) = publisher_digest.as_deref() {
        cached_manifests.retain(|manifest| manifest_digest(manifest, id).is_some_and(|sha| hash.eq_ignore_ascii_case(sha)));
    }
    for bytes in local_bytes.iter().chain(installed_bytes.iter()) {
        if let Some(metadata) = verify_bytes_against_manifests(bytes, id, &cached_manifests) {
            if needed_by.is_some() {
                keep_for_later_starts(state, id, bytes).await;
            }
            return Ok(metadata);
        }
    }
    if let Some(cached_bytes) = verified_cache_bytes.as_deref() {
        if let Some(metadata) = verify_bytes_against_manifests(cached_bytes, id, &cached_manifests)
        {
            let ownership_manifests = profile_ownership_manifests(state).await;
            let _ = publish_official_profile(id, &local_path, cached_bytes, &ownership_manifests)
                .await?;
            return Ok(metadata);
        }
    }
    let candidates = download_url_candidates(MANIFEST_URL, source)?;
    // Refreshing a manifest may replace the only record of an older verified
    // profile. Preserve that evidence before changing the cache.
    let ownership_manifests = profile_ownership_manifests(state).await;
    let mut errors = Vec::new();
    let mut profile_conflict = None;
    let mut any_manifest_fetched = false;
    let mut any_manifest_had_id = false;
    let mut saw_metadata_validation_error = false;
    for candidate in candidates {
        if let Some(control) = control {
            control.checkpoint().await?;
        }
        let (manifest_bytes, manifest) = if let Some((_, bytes, value)) = prefetched
            .and_then(|list| list.iter().find(|(mirror, _, _)| *mirror == candidate.mirror))
        {
            (bytes.clone(), value.clone())
        } else {
            let bytes = match fetch_manifest_candidate(state, &candidate, resolver, control).await? {
                Ok(bytes) => bytes,
                Err(error) => {
                    errors.push(format!("{}：{error}", candidate.url));
                    continue;
                }
            };
            let value = match parse_json(&bytes) {
                Ok(value) => value,
                Err(error) => {
                    crate::source_select::invalid_manifest(state, candidate.mirror);
                    errors.push(format!("{}：{error}", candidate.url));
                    continue;
                }
            };
            (bytes, value)
        };
        // Only a fully validated publisher response can supersede a disk pin.
        // A malformed response can still pin a digest before mirror fallback.
        let validation = validate_manifest(&manifest);
        if let Some(digest) = manifest_digest(&manifest, id) {
            if !candidate.mirror && validation.is_ok() {
                publisher_digest = Some(digest.to_owned());
            } else if let Err(error) = check_publisher_digest(&mut publisher_digest, candidate.mirror, digest) {
                saw_metadata_validation_error = true;
                errors.push(format!("{}：{error}", candidate.url));
                continue;
            }
        }
        if let Err(error) = validation {
            crate::source_select::invalid_manifest(state, candidate.mirror);
            errors.push(format!("{}：{error}", candidate.url));
            continue;
        }
        any_manifest_fetched = true;
        cache_manifest(state, &manifest_bytes, candidate.mirror).await;
        let version = match manifest_version(&manifest, id) {
            Ok(version) => version,
            Err(error) => {
                errors.push(format!("{}：{error}", candidate.url));
                continue;
            }
        };
        any_manifest_had_id = true;
        let url = version["url"]
            .as_str()
            .ok_or("版本元数据 URL 缺失")?
            .to_owned();
        let expected = version["sha1"]
            .as_str()
            .ok_or("官方版本清单缺少 SHA-1")?
            .to_owned();
        for bytes in local_bytes.iter().chain(installed_bytes.iter()) {
            if let Ok(metadata) = parse_official_metadata(bytes, id, &expected) {
                if needed_by.is_some() {
                    keep_for_later_starts(state, id, bytes).await;
                }
                return Ok(metadata);
            }
        }
        if let Some(cached_bytes) = verified_cache_bytes.as_deref() {
            if let Ok(metadata) = parse_official_metadata(cached_bytes, id, &expected) {
                match publish_official_profile(
                    id,
                    &local_path,
                    cached_bytes,
                    &ownership_manifests,
                )
                .await
                {
                    Ok(PublishOutcome::Published | PublishOutcome::PreservedUnverified) => {
                        return Ok(metadata);
                    }
                    Err(error)
                        if error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX) =>
                    {
                        profile_conflict = Some(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        match fetch_bytes_candidates_resolved(
            state.client()?,
            &url,
            8 * 1024 * 1024,
            source,
            resolver,
            control,
            |bytes| parse_official_metadata(bytes, id, &expected),
        )
        .await
        {
            Ok((bytes, metadata, _)) => {
                match publish_official_profile(id, &local_path, &bytes, &ownership_manifests).await
                {
                    Ok(PublishOutcome::Published) => {}
                    Ok(PublishOutcome::PreservedUnverified) => {
                        cache_verified_profile(state, id, &bytes).await?;
                    }
                    // A concurrent modification conflict during update stops replacement.
                    Err(error)
                        if error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX) =>
                    {
                        profile_conflict = Some(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
                return Ok(metadata);
            }
            Err(error) => {
                if error == crate::downloads::CANCELLED {
                    return Err(error);
                }
                if error.contains("SHA-1")
                    || error.contains("版本元数据无效")
                    || error.contains("官方 Java 原版版本")
                {
                    saw_metadata_validation_error = true;
                }
                errors.push(format!("{} 的版本链：{error}", candidate.url));
            }
        }
    }
    if let Some(conflict) = profile_conflict {
        return Err(conflict);
    }
    // Use the offline-unverified code only when offline with no cached allowed
    // manifest, when a cached allowed manifest lists the id, or when an online
    // manifest listed the id but the metadata transfer failed without a
    // checksum/schema rejection. Unlisted standalone ids keep existing errors.
    let offline_needs_network = (!any_manifest_fetched
        && (cached_manifests.is_empty()
            || cached_manifests
                .iter()
                .any(|manifest| manifest_version(manifest, id).is_ok())))
        || any_manifest_had_id;
    if has_unverified_valid_local && offline_needs_network && !saw_metadata_validation_error {
        return Err(format!(
            "{}{}",
            crate::errors::PROFILE_OFFLINE_UNVERIFIED_PREFIX,
            needed_by.unwrap_or(id)
        ));
    }
    Err(format!("原版元数据候选均失败：{}", errors.join("；")))
}

async fn read_version_profile(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取版本元数据失败：{error}")),
    };
    let metadata = file.metadata().await.map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    let mut bytes = Vec::new();
    file.take(VERSION_PROFILE_BYTES + 1)
        .read_to_end(&mut bytes).await
        .map_err(|error| format!("读取版本元数据失败：{error}"))?;
    if bytes.len() as u64 > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    Ok(Some(bytes))
}

fn previously_verified_profile(manifests: &[Value], id: &str, previous: &[u8]) -> bool {
    // This identifies a cache that we may safely quarantine on a source switch.
    // It never authenticates new data: the caller has already checked the new
    // bytes against the manifest from the currently allowed source.
    manifests.iter().any(|manifest| {
        manifest_version(manifest, id).is_ok_and(|entry| {
            parse_official_metadata(previous, id, entry["sha1"].as_str().unwrap_or("")).is_ok()
        })
    })
}

fn is_valid_profile_json(bytes: &[u8]) -> bool {
    // Only validate syntax here. Valid custom files may have numbers or
    // nesting that the Value parser cannot represent. They are still user
    // content, not corrupt bytes that we can move aside.
    std::str::from_utf8(bytes).is_ok()
        && serde_json::from_slice::<serde::de::IgnoredAny>(bytes).is_ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PublishOutcome {
    Published,
    PreservedUnverified,
}

/// A complete version can find its official profile in a vanilla version beside
/// it. That folder may be deleted later, so the verified bytes are kept. The
/// start goes on without them; the next one then asks Mojang again.
async fn keep_for_later_starts(state: &LauncherState, id: &str, verified: &[u8]) {
    if let Err(error) = cache_verified_profile(state, id, verified).await {
        eprintln!("[voxelight/minecraft] cannot keep the verified profile of {id}: {error}");
    }
}

async fn publish_official_profile(
    id: &str,
    path: &Path,
    verified: &[u8],
    ownership_manifests: &[Value],
) -> Result<PublishOutcome, String> {
    let previous = read_version_profile(path).await?;
    if previous.as_deref() == Some(verified) {
        return Ok(PublishOutcome::Published);
    }
    // The caller verified both this ID's manifest entry and the response's
    // SHA-1. Broken data keeps its original bytes in quarantine. Valid JSON
    // may belong to another launcher or a user customization, so leave it
    // untouched and let the caller keep a verified copy in launcher data.
    let corrupt = previous.as_deref().is_some_and(|bytes| !is_valid_profile_json(bytes));
    if let Some(previous) = previous.as_deref() {
        if !corrupt && !previously_verified_profile(ownership_manifests, id, previous) {
            return Ok(PublishOutcome::PreservedUnverified);
        }
    }
    tokio::fs::create_dir_all(path.parent().ok_or("版本目录无效")?)
        .await
        .map_err(|e| e.to_string())?;

    // Reserve our staging/quarantine name exclusively on the same volume.
    // Nothing from the old profile is removed until the replacement is ready.
    let tag = if corrupt { "corrupt" } else { "previous" };
    let transaction = path.with_extension(format!("json.{tag}-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&transaction)
        .await
        .map_err(|error| format!("无法创建版本元数据隔离目录：{error}"))?;
    let staged = transaction.join("verified.json");
    let original = transaction.join("original.json");
    let mut has_original = false;
    let outcome = async {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .await
            .map_err(|error| error.to_string())?;
        file.write_all(verified)
            .await
            .map_err(|error| error.to_string())?;
        file.sync_all().await.map_err(|error| error.to_string())?;
        drop(file);
        if let Some(previous) = previous.as_deref() {
            let current = read_version_profile(path).await?;
            if current.as_deref() == Some(verified) {
                return Ok(PublishOutcome::Published); // a concurrent resolver already published it
            }
            if current.as_deref().is_some_and(|bytes| bytes != previous) {
                return Err(format!("{}{id}", crate::errors::PROFILE_CONFLICT_PREFIX));
            }
            if current.is_some() {
                // The destination lives in a freshly reserved private directory.
                tokio::fs::rename(path, &original)
                    .await
                    .map_err(|error| error.to_string())?;
                has_original = true;
                if read_version_profile(&original).await?.as_deref() != Some(previous) {
                    return Err(format!("{}{id}", crate::errors::PROFILE_CONFLICT_PREFIX));
                }
            }
        }
        if let Err(error) = move_profile_to_vacant_path(&staged, path).await {
            if read_version_profile(path).await?.as_deref() != Some(verified) {
                return Err(format!("发布版本元数据失败（不会覆盖已存在文件）：{error}"));
            }
        }
        Ok(PublishOutcome::Published)
    }
    .await;
    let _ = tokio::fs::remove_file(&staged).await;
    if outcome.is_err()
        && has_original
        && move_profile_to_vacant_path(&original, path).await.is_ok()
    {
        has_original = false;
    }
    if !has_original {
        let _ = tokio::fs::remove_dir(&transaction).await;
    }
    outcome.map_err(|error| {
        if has_original {
            if error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX) {
                format!("{error}\n原有版本元数据保存在 {}", original.display())
            } else {
                format!("{error}；原有版本元数据保存在 {}", original.display())
            }
        } else {
            error
        }
    })
}

#[cfg(windows)]
async fn move_profile_to_vacant_path(from: &Path, to: &Path) -> std::io::Result<()> {
    let from = from.to_path_buf();
    let to = to.to_path_buf();
    tokio::task::spawn_blocking(move || {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileW(existing: *const u16, new: *const u16) -> i32;
        }
        let to_parent = to.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        let to_filename = to.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
        let from = fs::canonicalize(from)?;
        let to = fs::canonicalize(to_parent)?.join(to_filename);
        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        // Both owned buffers are nul terminated and valid throughout the call.
        // MoveFileW without replacement support also works on Windows volumes
        // that do not support hard links (for example a removable drive).
        if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(not(windows))]
async fn move_profile_to_vacant_path(from: &Path, to: &Path) -> std::io::Result<()> {
    tokio::fs::hard_link(from, to).await?;
    tokio::fs::remove_file(from).await
}

pub async fn install(
    state: &LauncherState,
    app: &AppHandle,
    id: &str,
) -> Result<(InstallResult, Value), String> {
    let config = state.snapshot()?.config;
    require_install_root_stopped(state, &config)?;
    let (result, metadata, _) =
        Box::pin(install_with_config(state, Some(app), id, &config, true, &identity_url)).await?;
    Ok((result, metadata))
}

/// H06 for installs: the configured root, refused while a game launched from
/// it runs. Launch preparation calls install_with_config directly, so starting
/// another instance from the same root stays possible.
pub(crate) fn require_install_root_stopped(state: &LauncherState, config: &Config) -> Result<PathBuf, String> {
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    state.games.require_root_stopped(&root)?;
    Ok(root)
}

#[derive(Clone, Copy, Debug)]
struct InstallCompletion {
    total: usize,
    total_bytes: u64,
    downloaded: usize,
}

fn report_install_complete(
    app: Option<&AppHandle>,
    state: &LauncherState,
    id: &str,
    completion: &InstallCompletion,
) {
    progress_optional(
        app,
        state,
        id,
        "complete",
        completion.total,
        completion.total,
        completion.total_bytes,
        completion.total_bytes,
        "安装完成，全部资源校验通过",
    );
    if app.is_some() {
        log_optional(
            app,
            state,
            None,
            "info",
            format!(
                "{id} 安装完成：下载 {}，复用 {} 个文件",
                completion.downloaded,
                completion.total - completion.downloaded
            ),
        );
    }
}

async fn install_with_config(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    emit_complete: bool,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<(InstallResult, Value, InstallCompletion), String> {
    let effective = crate::source_select::with_effective_source(state, config).await?;
    let config = &effective;
    install_with_effective_source_resolved_inner(
        state,
        app,
        id,
        config,
        &config.download_source,
        resolver,
        emit_complete,
    )
    .await
}

fn client_jar_path(root: &Path, id: &str, private: bool) -> Result<PathBuf, String> {
    // Forge's ignore list relies on the version basename even for a private alias.
    let folder = if private { ".voxelight-client/" } else { "" };
    safe_join(root, &format!("versions/{id}/{folder}{id}.jar"))
}

pub(crate) fn prepared_client_jar(metadata: &Value, root: &Path, id: &str) -> Result<PathBuf, String> {
    let client_id = metadata["_launcherClientId"].as_str().unwrap_or(id);
    client_jar_path(root, client_id, metadata["_launcherPrivateClient"] == true)
}

async fn prepare_client_alias(
    state: &LauncherState,
    root: &Path,
    id: &str,
    client: &Download,
) -> Result<bool, String> {
    use crate::instances::{owned_profile_key, publish_archive_file, sha256};
    let mut alias = Download { path: client_jar_path(root, id, false)?, ..client.clone() };
    if file_valid(&alias).await? {
        return Ok(false);
    }
    let exists = alias.path.try_exists().map_err(|error| error.to_string())?;
    let recorded = state.snapshot()?.owned_profiles.get(&owned_profile_key(&alias.path)).cloned();
    let private = if exists {
        let path = alias.path.clone();
        match recorded.as_ref() {
            Some(expected) => tokio::task::spawn_blocking(move || sha256(&path))
                .await.map_err(|error| error.to_string())?? != *expected,
            None => true,
        }
    } else {
        false
    };
    if private {
        alias.path = client_jar_path(root, id, true)?;
        if alias.path == client.path || file_valid(&alias).await? {
            return Ok(true);
        }
    }
    let folder = alias.path.parent().ok_or("版本目录无效")?;
    tokio::fs::create_dir_all(folder).await.map_err(|error| error.to_string())?;
    let staged = folder.join(format!(".launcher-{}.part", uuid::Uuid::new_v4()));
    let mut part = crate::download_io::DownloadPart::create(staged.clone()).map_err(|e| e.to_string())?;
    let mut source = tokio::fs::File::open(&client.path).await.map_err(|e| e.to_string())?;
    tokio::io::copy(&mut source, part.file()).await.map_err(|e| e.to_string())?;
    part.file().flush().await.map_err(|e| e.to_string())?;
    if !file_valid(&Download { path: staged.clone(), ..client.clone() }).await? {
        return Err("SHA-1 或文件大小校验失败".into());
    }
    let key = owned_profile_key(&alias.path);
    let hash = tokio::task::spawn_blocking(move || {
        let hash = sha256(&staged)?;
        if private {
            part.publish(&alias.path).map_err(|e| e.to_string())?;
        } else if !exists {
            part.publish_new(&alias.path).map_err(|e| e.to_string())?;
        } else {
            // Recheck the displaced file so a concurrent edit cannot be lost during publication.
            let previous = staged.with_extension("previous");
            publish_archive_file(&alias.path, &previous).map_err(|e| e.to_string())?;
            let result = if sha256(&previous).is_ok_and(|hash| recorded.as_ref() == Some(&hash)) {
                part.publish_new(&alias.path).map_err(|e| e.to_string())
            } else {
                Err(crate::instances::COPY_CHANGED.to_owned())
            };
            if let Err(error) = result {
                publish_archive_file(&previous, &alias.path).map_err(|e| format!("{}: {e}", previous.display()))?;
                return Err(error);
            }
            let _ = fs::remove_file(previous);
        }
        Ok::<_, String>(hash)
    }).await.map_err(|e| e.to_string())??;
    state.update(|data| {
        data.owned_profiles.insert(key, hash);
        Ok(private)
    })
}

#[cfg(test)]
async fn install_with_effective_source_resolved(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<(InstallResult, Value), String> {
    let (result, metadata, _) = install_with_effective_source_resolved_inner(
        state, app, id, config, source, resolver, true,
    )
    .await?;
    Ok((result, metadata))
}

async fn install_with_effective_source_resolved_inner(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    emit_complete: bool,
) -> Result<(InstallResult, Value, InstallCompletion), String> {
    validate_id(id)?;
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    let root = root.as_path();
    crate::instances::require_version_available(state, root, id)?;
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    state.control.checkpoint().await?;
    progress_optional(
        app,
        state,
        id,
        "metadata",
        0,
        0,
        0,
        0,
        "解析版本继承链并校验 Mojang 原版元数据",
    );
    if app.is_some() {
        log_optional(
            app,
            state,
            None,
            "info",
            format!("准备安装/修复 {id}；原版及加载器资源分别验证来源与 SHA-1"),
        );
    }
    let mut metadata = resolve_metadata_resolved(state, id, root, source, resolver).await?;
    let client_id = metadata["_launcherClientId"]
        .as_str()
        .unwrap_or(id)
        .to_owned();
    if client_id != id {
        crate::instances::require_version_available(state, root, &client_id)?;
    }
    let mut files = BTreeMap::new();
    let mut client = download_from(
        &metadata["downloads"]["client"],
        root,
        Some(&format!("versions/{client_id}/{client_id}.jar")),
    )?;
    // Only the ownership-checked alias publisher may replace a public client.
    let public_valid = file_valid(&client).await?;
    let stage;
    if !public_valid {
        client.path = client_jar_path(root, &client_id, true)?;
        if !client.path.try_exists().map_err(|e| e.to_string())? {
            // A normal install should leave only one copy in the version folder.
            stage = crate::instances::StagingDirectory::create(
                crate::storage::runtime_temp_directory(root)?.join(format!("client-{}", uuid::Uuid::new_v4())),
            )?;
            client.path = stage.path().join("client.jar");
        }
        files.insert(client.path.clone(), (client.clone(), None));
    }
    let libraries = safe_join(root, "libraries")?;
    for library in metadata["libraries"]
        .as_array()
        .ok_or("版本未提供依赖库列表")?
    {
        state.control.checkpoint().await?;
        if !rules_allow(library.get("rules")) {
            continue;
        }
        if let Some((file, sidecar)) =
            launch_library(state, library, &libraries, source, resolver).await?
        {
            files.insert(file.path.clone(), (file, sidecar));
        }
        if let Some(file) = native_download(library, &libraries)? {
            files.insert(file.path.clone(), (file, None));
        }
    }
    if !metadata["assetIndex"].is_null() {
        let asset_id = metadata["assetIndex"]["id"]
            .as_str()
            .ok_or("资源索引缺少 ID")?;
        validate_id(asset_id)?;
        let index = download_from(
            &metadata["assetIndex"],
            root,
            Some(&format!("assets/indexes/{asset_id}.json")),
        )?;
        let (assets, _) = ensure_json_download_with_source_and_control_resolved(
            state.client(),
            &index,
            source,
            Some(&state.control),
            resolver,
            |value| {
                let objects = value["objects"].as_object().ok_or("资源索引无效")?;
                for object in objects.values() {
                    if !object["hash"].as_str().is_some_and(valid_sha1) {
                        return Err("资源哈希无效".into());
                    }
                }
                Ok(())
            },
        )
        .await?;
        for (_, object) in assets["objects"].as_object().ok_or("资源索引无效")? {
            let hash = object["hash"]
                .as_str()
                .ok_or("资源缺少 SHA-1")?
                .to_ascii_lowercase();
            if !valid_sha1(&hash) {
                return Err("资源哈希无效".into());
            }
            let prefix = &hash[..2];
            let file = Download {
                path: safe_join(root, &format!("assets/objects/{prefix}/{hash}"))?,
                url: format!("https://resources.download.minecraft.net/{prefix}/{hash}"),
                sha1: hash,
                size: object["size"].as_u64(),
            };
            files.insert(file.path.clone(), (file, None));
        }
    }
    let files: Vec<_> = files.into_values().collect();
    let reused_bytes = if public_valid { client.size.unwrap_or(0) } else { 0 };
    let total = files.len() + usize::from(public_valid);
    let total_bytes = files.iter().filter_map(|(file, _)| file.size).sum::<u64>() + reused_bytes;
    let completed = AtomicUsize::new(usize::from(public_valid));
    let downloaded = AtomicUsize::new(0);
    let completed_bytes = AtomicU64::new(reused_bytes);
    progress_optional(
        app,
        state,
        id,
        "download",
        0,
        total,
        0,
        total_bytes,
        format!("检查并下载 {total} 个文件"),
    );
    stream::iter(files.into_iter().map(|(file, sidecar)| {
        let completed = &completed;
        let downloaded = &downloaded;
        let completed_bytes = &completed_bytes;
        async move {
            let was_downloaded = ensure_download_with_policy(
                state.client(),
                state.mirror_client().map(Some),
                &file,
                source,
                DownloadPolicy::Foreground(&state.control),
                resolver,
                Some(&state.data_dir),
                false,
                part_store_for(state, &file).as_ref(),
            )
            .await?;
            cache_verified_library(sidecar.as_deref(), &file.sha1).await;
            if was_downloaded {
                downloaded.fetch_add(1, Ordering::Relaxed);
            }
            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
            let bytes = completed_bytes.fetch_add(file.size.unwrap_or(0), Ordering::Relaxed)
                + file.size.unwrap_or(0);
            let report = if emit_complete {
                done == 1 || done % 10 == 0 || done == total
            } else {
                // A launch reports 100% only on its final `complete` stage,
                // after Java is ready.
                done < total && (done == 1 || done % 10 == 0)
            };
            if report {
                progress_optional(
                    app,
                    state,
                    id,
                    "download",
                    done,
                    total,
                    bytes,
                    total_bytes,
                    format!("已校验 {done}/{total} 个文件"),
                );
            }
            Ok::<_, String>(())
        }
    }))
    .buffer_unordered(config.download_concurrency.clamp(1, 16))
    .try_collect::<Vec<_>>()
    .await?;
    let private_base = !public_valid && prepare_client_alias(state, root, &client_id, &client).await?;
    let private = if client_id == id {
        private_base
    } else {
        prepare_client_alias(state, root, id, &client).await?
    };
    metadata["_launcherPrivateClient"] = private.into();
    metadata["_launcherClientId"] = id.into();
    let count = downloaded.load(Ordering::Relaxed);
    let completion = InstallCompletion {
        total,
        total_bytes,
        downloaded: count,
    };
    if emit_complete {
        report_install_complete(app, state, id, &completion);
    }
    Ok((
        InstallResult {
            version_id: id.into(),
            downloaded: count,
            reused: total - count,
        },
        metadata,
        completion,
    ))
}

fn java_major(version: &str) -> Option<u32> {
    let mut parts = version.split(['.', '-', '_', '+']);
    let first = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

fn parse_java_version_output(text: &str) -> Option<(String, u32, bool)> {
    let regex = regex::Regex::new(r#"(?:java|openjdk) version "([^"]+)""#).ok()?;
    let version = regex.captures(text)?.get(1)?.as_str().to_owned();
    let major = java_major(&version)?;
    // Require a VM descriptor, rather than matching 64-Bit in an unrelated stderr line.
    let is_64bit = text.lines().any(|line| {
        line.contains("64-Bit") && (line.contains(" VM") || line.contains("J9"))
    });
    Some((version, major, is_64bit))
}

#[cfg(windows)]
const JAVA_EXECUTABLE: &str = "java.exe";
#[cfg(not(windows))]
const JAVA_EXECUTABLE: &str = "java";

fn java_executable_name(name: &std::ffi::OsStr) -> bool {
    #[cfg(windows)]
    { name.eq_ignore_ascii_case(JAVA_EXECUTABLE) || name.eq_ignore_ascii_case("javaw.exe") }
    #[cfg(not(windows))]
    { name == JAVA_EXECUTABLE }
}

fn java_probe_command(path: &Path) -> Option<tokio::process::Command> {
    if !java_executable_name(path.file_name()?) {
        return None;
    }
    let mut command = tokio::process::Command::new(path);
    crate::processes::restrict_java_environment(&mut command);
    command
        .arg("-version")
        .kill_on_drop(true)
        .stdin(Stdio::null());
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    Some(command)
}

async fn inspect_java(path: PathBuf) -> Option<JavaRuntime> {
    let path = to_process_path(&path).ok()?;
    let mut command = java_probe_command(&path)?;
    let output = tokio::time::timeout(Duration::from_secs(7), command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let (version, major, is_64bit) = parse_java_version_output(&text)?;
    Some(JavaRuntime {
        path: path.to_string_lossy().into_owned(),
        version,
        major,
        is_64bit,
    })
}

fn find_java(directory: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    if depth == 0 || output.len() > 80 {
        return;
    }
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten().take(100) {
            let path = entry.path();
            if entry.file_name() == JAVA_EXECUTABLE {
                output.push(path);
            } else if entry
                .file_type()
                .is_ok_and(|t| t.is_dir() && !t.is_symlink())
            {
                find_java(&path, depth - 1, output);
            }
        }
    }
}

fn java_candidates(config: &Config, data_dir: &Path) -> Vec<PathBuf> {
    java_candidates_with_path(config, data_dir, std::env::var_os("PATH"))
}

fn java_candidates_with_path(config: &Config, data_dir: &Path, paths: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if !config.java_path.trim().is_empty() {
        candidates.push(PathBuf::from(&config.java_path));
    }
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        candidates.push(PathBuf::from(home).join("bin").join(JAVA_EXECUTABLE));
    }
    if let Some(paths) = paths {
        for directory in std::env::split_paths(&paths) {
            candidates.push(directory.join(JAVA_EXECUTABLE));
        }
    }
    let mut unique = HashSet::new();
    let mut keep = |p: &PathBuf| p.is_file() && crate::instances::checked_absolute(p).is_ok()
        && unique.insert(p.canonicalize().unwrap_or_else(|_| p.clone()));
    candidates.retain(&mut keep);
    let mut discovered = Vec::new();
    for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(key) {
            for directory in [
                "Java",
                "Eclipse Adoptium",
                "Microsoft",
                "Zulu",
                "BellSoft",
                "Programs/Eclipse Adoptium",
            ] {
                find_java(&PathBuf::from(&base).join(directory), 4, &mut discovered);
            }
        }
    }
    // Choosing a game-data directory never authorizes arbitrary executables in it.
    let mut managed = Vec::new();
    find_java(&data_dir.join("runtimes"), 5, &mut managed);
    candidates.extend(discovered.into_iter().chain(managed).filter(keep));
    candidates
}

pub async fn detect_java(config: &Config, data_dir: &Path) -> Vec<JavaRuntime> {
    record_active_data_dir(data_dir);
    let mut runtimes: Vec<_> = stream::iter(java_candidates(config, data_dir).into_iter().map(inspect_java))
        .buffer_unordered(4)
        .filter_map(|runtime| async { runtime })
        .collect()
        .await;
    runtimes.sort_by(|a, b| b.major.cmp(&a.major).then(a.path.cmp(&b.path)));
    runtimes
}

#[derive(Debug)]
pub(crate) enum JavaUse {
    Game,
    Server(u32),
    Installer,
}

#[derive(Debug)]
struct JavaConstraint {
    usage: JavaUse,
    required: u32,
    min: u32,
    hard_max: Option<u32>,
    preferred_max: Option<u32>,
    reason: &'static str,
}

impl JavaConstraint {
    fn check_architecture(&self, java: &JavaRuntime) -> Result<(), JavaMismatch> {
        match self.usage {
            // The game only prepares 64-bit native libraries.
            JavaUse::Game if !java.is_64bit => Err(JavaMismatch(format!(
                "{}，当前选择的是 32 位 Java。请清空 Java 路径以自动选择，或改用 64 位 Java",
                crate::errors::GAME_JAVA_64BIT_PREFIX,
            ))),
            JavaUse::Server(heap) => validate_java_heap(java, heap).map_err(JavaMismatch),
            _ => Ok(()),
        }
    }

    fn allows(&self, major: u32) -> bool {
        major >= self.min && self.hard_max.is_none_or(|max| major <= max)
    }

    fn range(&self) -> String {
        match self.hard_max {
            Some(max) if self.min == max => max.to_string(),
            Some(max) => format!("{}–{max}", self.min),
            None => format!("{}{}", self.min, crate::errors::JAVA_OR_NEWER),
        }
    }

    fn validate(&self) -> Result<(), JavaMismatch> {
        if let Some(max) = self.hard_max.filter(|max| *max < self.min) {
            return Err(JavaMismatch(format!(
                "{}，但版本元数据要求 Java {}，最高只能使用 Java {max}。请检查游戏版本元数据",
                self.reason, self.min
            )));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct JavaMismatch(String);

impl std::fmt::Display for JavaMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

fn numeric_release(id: &str) -> Option<(u32, u32, u32)> {
    let mut parts = id.split('.');
    fn part(text: &str) -> Option<u32> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    }
    let major = part(parts.next()?)?;
    let minor = part(parts.next()?)?;
    let patch = part(parts.next().unwrap_or("0"))?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub(crate) fn required_java_major(metadata: &Value) -> u32 {
    metadata["javaVersion"]["majorVersion"]
        .as_u64()
        .and_then(|major| u32::try_from(major).ok())
        .filter(|major| *major != 0)
        .unwrap_or(8)
}

fn java_constraint(metadata: &Value, loader: Option<&str>) -> JavaConstraint {
    let required = required_java_major(metadata);
    let legacy_wrapper = metadata["mainClass"].as_str() == Some("net.minecraft.launchwrapper.Launch")
        && metadata["libraries"].as_array().is_some_and(|libraries| {
            libraries.iter().any(|library| {
                library["name"]
                    .as_str()
                    // group:artifact:version[:classifier][@extension], as maven_path reads it.
                    .and_then(|name| name.split('@').next())
                    .and_then(|name| name.strip_prefix("net.minecraft:launchwrapper:"))
                    .and_then(|coordinate| numeric_release(coordinate.split(':').next()?))
                    .is_some_and(|version| version < (1, 13, 0))
            })
        });
    let preferred_max = match loader {
        Some("forge" | "neoforge") => metadata["_launcherBaseId"]
            .as_str()
            .and_then(numeric_release)
            .and_then(|release| match release {
                (1, 7, 10..) | (1, 8..=16, _) => Some(8),
                (1, 17, _) => Some(16),
                (1, 18..=19, _) | (1, 20, 0..=4) => Some(17),
                // Only the 1.x line; 26.x and later declare their own Java.
                (1, 20, 5..) | (1, 21.., _) => Some(21),
                _ => None,
            }),
        _ => None,
    };
    let reason = if legacy_wrapper {
        "使用旧版 LaunchWrapper 的版本"
    } else {
        match (loader, preferred_max) {
            (Some("forge"), Some(_)) => "此版本的 Forge 加载器",
            (Some("neoforge"), Some(_)) => "此版本的 NeoForge 加载器",
            _ => "此游戏版本",
        }
    };
    JavaConstraint {
        usage: JavaUse::Game,
        required,
        min: required,
        hard_max: legacy_wrapper.then_some(8),
        preferred_max,
        reason,
    }
}

fn pick_java(runtimes: &[JavaRuntime], constraint: &JavaConstraint) -> Result<JavaRuntime, JavaMismatch> {
    constraint.validate()?;
    runtimes
        .iter()
        .filter(|java| constraint.allows(java.major) && constraint.check_architecture(java).is_ok())
        // Soft loader ranges only warn: every allowed runtime is at least `min`,
        // so lowest-major-first already prefers the newest runtime they accept.
        .min_by_key(|java| (
            java.major != constraint.required,
            java.major,
            !java.is_64bit,
            java.path.as_str(),
        ))
        .cloned()
        .ok_or_else(|| {
            let mut found: Vec<_> = runtimes.iter().map(|java| java.major).collect();
            found.sort_unstable();
            found.dedup();
            let found = if found.is_empty() {
                "无".to_owned()
            } else {
                found.iter().map(u32::to_string).collect::<Vec<_>>().join("、")
            };
            JavaMismatch(format!(
                "{}{}{}{}{found}。请在设置中启用“自动准备 Java”，或安装兼容的 64 位 Java",
                constraint.reason,
                crate::errors::JAVA_NEEDED,
                constraint.range(),
                crate::errors::JAVA_FOUND,
            ))
        })
}

/// Names which Java path setting a pinned-Java error is about. An instance
/// path overrides the global one, so clearing the global field cannot help.
fn name_java_pin_source(error: String, instance_pin: bool) -> String {
    let (field, invalid) = if instance_pin {
        ("请清空实例设置中的 Java 路径", "实例设置中的 Java 路径无效")
    } else {
        ("请在“设置 › Java”中清空 Java 路径", "“设置 › Java”中的 Java 路径无效")
    };
    error
        .replace("设置中的 Java 路径无效", invalid)
        .replace("请清空 Java 路径", field)
}

fn pick_configured_java(
    runtimes: &[JavaRuntime],
    configured_path: &str,
    constraint: &JavaConstraint,
) -> Result<JavaRuntime, JavaMismatch> {
    if configured_path.trim().is_empty() {
        return pick_java(runtimes, constraint);
    }
    constraint.validate()?;
    let process_path = to_process_path(Path::new(configured_path)).map_err(JavaMismatch)?;
    let runtime = runtimes
        .iter()
        .find(|runtime| runtime.path.eq_ignore_ascii_case(&process_path.to_string_lossy()))
        .ok_or_else(|| JavaMismatch(format!("设置中的 {}；请重新扫描 Java", crate::errors::JAVA_PATH_INVALID)))?;
    constraint.check_architecture(runtime)?;
    if !constraint.allows(runtime.major) {
        return Err(JavaMismatch(format!(
            "{}{}{}{}{}。请清空 Java 路径以自动选择，或安装兼容的 Java",
            constraint.reason,
            crate::errors::JAVA_NEEDED,
            constraint.range(),
            crate::errors::JAVA_SELECTED,
            runtime.major,
        )));
    }
    Ok(runtime.clone())
}

fn validate_java_heap(java: &JavaRuntime, max_mb: u32) -> Result<(), String> {
    let limit = crate::memory::MAX_32BIT_CHOSEN_HEAP_MB;
    if !java.is_64bit && max_mb > limit {
        return Err(format!("{}{limit} MiB，请改用 64 位 Java 或降低最大内存", crate::errors::JAVA_HEAP_32BIT_PREFIX));
    }
    Ok(())
}

fn java_preference_warning(java: &JavaRuntime, constraint: &JavaConstraint) -> Option<String> {
    let max = constraint.preferred_max.filter(|max| java.major > *max)?;
    if constraint.min > max {
        return Some(format!(
            "{}建议使用不高于 Java {max} 的运行时，但版本元数据至少要求 Java {}，正在使用 Java {}",
            constraint.reason, constraint.min, java.major
        ));
    }
    Some(format!(
        "{}建议使用不高于 Java {max} 的运行时，正在使用 Java {}；如果加载器报错，请改用匹配的 Java",
        constraint.reason, java.major
    ))
}

fn needs_official_install(
    config: &Config,
    selected: &Result<JavaRuntime, JavaMismatch>,
    constraint: &JavaConstraint,
) -> bool {
    config.java_path.trim().is_empty()
        && config.java_auto_download
        && constraint.allows(constraint.required)
        && !selected
            .as_ref()
            .is_ok_and(|java| java.major == constraint.required)
}

async fn select_java(
    config: &Config,
    data_dir: &Path,
    constraint: &JavaConstraint,
) -> Result<JavaRuntime, JavaMismatch> {
    constraint.validate()?;
    let runtimes = detect_java(config, data_dir).await;
    let picked = pick_intact_java(runtimes, config, data_dir, constraint).await;
    if let Ok(java) = &picked {
        if let Some(root) = managed_runtime_root(data_dir, &java.path) {
            touch_runtime_marker(&root);
        }
    }
    picked
}

/// Verify launcher-managed runtimes even when pinned. A failed automatic
/// choice can be repaired, but a pin must never be silently replaced.
async fn pick_intact_java(
    mut runtimes: Vec<JavaRuntime>,
    config: &Config,
    data_dir: &Path,
    constraint: &JavaConstraint,
) -> Result<JavaRuntime, JavaMismatch> {
    loop {
        let picked = pick_configured_java(&runtimes, &config.java_path, constraint);
        let Ok(java) = &picked else { return picked };
        let Some(root) = managed_runtime_root(data_dir, &java.path) else { return picked };
        if managed_runtime_intact(&root).await {
            touch_runtime_marker(&root);
            return picked;
        }
        if !config.java_path.trim().is_empty() {
            return Err(JavaMismatch(crate::errors::JAVA_MANAGED_DAMAGED.into()));
        }
        let damaged = java.path.clone();
        runtimes.retain(|runtime| runtime.path != damaged);
    }
}

/// The folder of a runtime install_official_java published, which is
/// runtimes/<component>/<version> with Java at bin/java.exe.
fn managed_runtime_root(data_dir: &Path, java: &str) -> Option<PathBuf> {
    use std::path::Component::Normal;
    let java = Path::new(java);
    if !java_executable_name(java.file_name()?) {
        return None;
    }
    // Resolve the directories so aliases still match if Java disappears after probing.
    let runtimes = data_dir.join("runtimes");
    let bin = java.parent()?;
    let (runtimes, bin) = match (runtimes.canonicalize(), crate::processes::canonical_existing_ancestor(bin)) {
        (Ok(root), Ok(directory)) => (root, directory),
        _ => (to_process_path(&runtimes).ok()?, bin.to_owned()),
    };
    let rest: Vec<_> = crate::processes::directory_tail(&bin, &runtimes)?.components().collect();
    let [Normal(_), Normal(_), Normal(name)] = rest[..] else { return None };
    if !name.eq_ignore_ascii_case("bin") {
        return None;
    }
    bin.parent().map(Path::to_owned)
}

/// Automatic reuse requires a readable manifest and verified regular files.
async fn managed_runtime_intact(root: &Path) -> bool {
    let Ok(bytes) = tokio::fs::read(root.join("runtime-manifest.json")).await else { return false };
    let Ok(manifest) = serde_json::from_slice::<Value>(&bytes) else { return false };
    let Some(files) = manifest["files"].as_object() else { return false };
    let mut listed = Vec::new();
    for (path, entry) in files {
        match entry["type"].as_str() {
            Some("directory") => {}
            Some("file") => match download_from(&entry["downloads"]["raw"], root, Some(path)) {
                Ok(file) => listed.push(file),
                Err(_) => return false,
            },
            _ => return false,
        }
    }
    if listed.is_empty() {
        return false;
    }
    stream::iter(listed.iter().map(file_valid))
        .buffer_unordered(8)
        .all(|valid| async move { matches!(valid, Ok(true)) })
        .await
}

const JAVA_RUNTIME_INDEX:&str="https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

async fn java_runtime_index(
    state: &LauncherState,
    component: &str,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    let mut publisher_digest = None;
    let (_, runtime, _) = fetch_bytes_candidates_prefer_resolved(
        state.client()?, JAVA_RUNTIME_INDEX, 4 * 1024 * 1024, source, resolver, Some(&state.control),
        |bytes, candidate| {
            let index = parse_json(bytes)?;
            let runtime = index["windows-x64"][component]
                .as_array()
                .and_then(|entries| entries.first())
                .ok_or("Mojang 未提供该组件的 Windows x64 运行时")?;
            let manifest = &runtime["manifest"];
            let digest = manifest["sha1"].as_str().filter(|hash| valid_sha1(hash))
                .ok_or("Java运行时清单缺少有效 SHA-1")?;
            check_publisher_digest(&mut publisher_digest, candidate.mirror, digest)?;
            validate_id(runtime["version"]["name"].as_str().ok_or("Java运行时版本信息缺失")?)?;
            trusted_url(manifest["url"].as_str().ok_or("Java运行时清单缺少 URL")?)?;
            Ok(runtime.clone())
        },
        |_, _| true,
        None,
    ).await?;
    Ok(runtime)
}

fn create_runtime_stage(data_dir: &Path) -> Result<crate::instances::StagingDirectory, String> {
    // Discovery scans only runtimes. The sibling lock protects long-running installs.
    let staging = safe_join(data_dir, "runtime-staging")?;
    clean_runtime_stages(&staging, std::time::SystemTime::now());
    crate::instances::StagingDirectory::create_locked(staging.join(uuid::Uuid::new_v4().to_string()))
}

fn clean_runtime_stages(staging: &Path, now: std::time::SystemTime) {
    if let Ok(entries) = fs::read_dir(staging) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if uuid::Uuid::parse_str(name).is_err() {
                continue;
            }
            let Ok(path) = safe_join(staging, name) else { continue };
            let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
            if !metadata.is_dir() || !metadata.modified().ok().and_then(|time| now.duration_since(time).ok())
                .is_some_and(|age| age > Duration::from_secs(24 * 60 * 60))
            {
                continue;
            }
            let Ok(lock_path) = safe_join(staging, &format!("{name}.lock")) else { continue };
            let Ok(lock) = fs::OpenOptions::new().read(true).write(true).open(&lock_path) else { continue };
            if lock.try_lock().is_ok() && remove_runtime_tree(&path).is_ok() {
                drop(lock);
                let _ = fs::remove_file(lock_path);
            }
        }
    }
}

const RUNTIME_MARKER: &str = ".voxelight-last-used";
const RUNTIME_KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Refreshes the last-used marker of a managed runtime. Its modified time is
/// the only state; the file itself stays empty.
fn touch_runtime_marker(root: &Path) {
    let marker = root.join(RUNTIME_MARKER);
    match fs::symlink_metadata(&marker) {
        Ok(metadata) => {
            if crate::resources::linked(&metadata) || !metadata.is_file() {
                return;
            }
            let mut options = fs::OpenOptions::new();
            options.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.access_mode(0x100); // FILE_WRITE_ATTRIBUTES
            }
            #[cfg(not(windows))]
            options.write(true);
            match options.open(&marker) {
                Ok(file) => {
                    if let Err(error) = file.set_modified(std::time::SystemTime::now()) {
                        eprintln!("[voxelight/runtimes] cannot refresh {}: {error}", marker.display());
                    }
                }
                Err(error) => eprintln!("[voxelight/runtimes] cannot open {}: {error}", marker.display()),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match fs::OpenOptions::new().write(true).create_new(true).open(&marker) {
                Ok(file) => {
                    if let Err(error) = file.set_modified(std::time::SystemTime::now()) {
                        eprintln!("[voxelight/runtimes] cannot stamp {}: {error}", marker.display());
                    }
                }
                Err(error) => eprintln!("[voxelight/runtimes] cannot create {}: {error}", marker.display()),
            }
        }
        Err(error) => eprintln!("[voxelight/runtimes] cannot read {}: {error}", marker.display()),
    }
}

fn known_runtime_component_major(component: &str) -> Option<u32> {
    match component {
        "jre-legacy" => Some(8),
        "java-runtime-alpha" => Some(16),
        "java-runtime-beta" | "java-runtime-gamma" => Some(17),
        "java-runtime-delta" => Some(21),
        "java-runtime-epsilon" => Some(25),
        _ => None,
    }
}

fn runtime_release_major(root: &Path) -> Option<u32> {
    let path = root.join("release");
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || crate::resources::linked(&metadata) || metadata.len() > 64 * 1024 {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    text.lines().find_map(|line| {
        let (key, value) = line.trim().split_once('=')?;
        if key.trim() != "JAVA_VERSION" {
            return None;
        }
        java_major(value.trim().trim_matches('"'))
    })
}

fn runtime_version_order(left: &str, right: &str) -> std::cmp::Ordering {
    fn key(version: &str) -> Vec<u64> {
        version
            .split(|character: char| !character.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    }
    key(left).cmp(&key(right)).then_with(|| left.cmp(right))
}

/// Removes a tree without following symbolic links or junction points.
fn remove_runtime_tree(path: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if crate::resources::linked(&metadata) {
        return fs::remove_dir(path).or_else(|_| fs::remove_file(path));
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            remove_runtime_tree(&entry?.path())?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

fn runtime_tree_size(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else { return 0 };
    if crate::resources::linked(&metadata) {
        return 0;
    }
    if metadata.is_dir() {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                total = total.saturating_add(runtime_tree_size(&entry.path()));
            }
        }
        total
    } else if metadata.is_file() {
        metadata.len()
    } else {
        0
    }
}

fn runtime_components(runtimes: &Path) -> Vec<(String, Vec<(String, PathBuf, PathBuf)>)> {
    let Ok(root_metadata) = fs::symlink_metadata(runtimes) else { return Vec::new() };
    if !root_metadata.is_dir() || crate::resources::linked(&root_metadata) {
        return Vec::new();
    }
    let Some(canonical_root) = canonical_runtime_path(runtimes) else { return Vec::new() };
    let Ok(entries) = fs::read_dir(runtimes) else { return Vec::new() };
    let mut components = Vec::new();
    for entry in entries.flatten() {
        let Some(component) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if validate_id(&component).is_err() {
            continue;
        }
        let component_path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&component_path) else { continue };
        if !metadata.is_dir() || crate::resources::linked(&metadata) {
            continue;
        }
        let Some(canonical_component) = canonical_runtime_path(&component_path) else { continue };
        let Some(tail) = crate::processes::directory_tail(&canonical_component, &canonical_root) else { continue };
        let mut parts = tail.components();
        if !matches!(parts.next(), Some(std::path::Component::Normal(_))) || parts.next().is_some() {
            continue;
        }
        let Ok(versions) = fs::read_dir(&component_path) else { continue };
        let mut candidates = Vec::new();
        for version_entry in versions.flatten() {
            let Some(version) = version_entry.file_name().to_str().map(str::to_owned) else { continue };
            if validate_id(&version).is_err() {
                continue;
            }
            let version_path = version_entry.path();
            let Ok(metadata) = fs::symlink_metadata(&version_path) else { continue };
            if !metadata.is_dir() || crate::resources::linked(&metadata) {
                continue;
            }
            let Some(canonical_version) = canonical_runtime_path(&version_path) else { continue };
            let Some(tail) = crate::processes::directory_tail(&canonical_version, &canonical_root) else { continue };
            let parts: Vec<_> = tail.components().collect();
            let [std::path::Component::Normal(_), std::path::Component::Normal(_)] = parts[..] else { continue };
            candidates.push((version, version_path, canonical_version));
        }
        if !candidates.is_empty() {
            components.push((component, candidates));
        }
    }
    components
}

fn canonical_runtime_path(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    Some(comparable_path(&canonical))
}

fn comparable_path(path: &Path) -> PathBuf {
    if let Ok(processed) = to_process_path(path) {
        return processed;
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
        if units.starts_with(&prefix) {
            let rest = &units[prefix.len()..];
            let unc: Vec<u16> = r"UNC\".encode_utf16().collect();
            if rest.starts_with(&unc) {
                let mut output: Vec<u16> = r"\\".encode_utf16().collect();
                output.extend_from_slice(&rest[unc.len()..]);
                return PathBuf::from(OsString::from_wide(&output));
            }
            if rest.len() >= 2 && rest[1] == b':' as u16 {
                return PathBuf::from(OsString::from_wide(rest));
            }
        }
    }
    path.to_path_buf()
}

fn normalize_java_pin(path: &str) -> Option<PathBuf> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw = Path::new(trimmed);
    if let Ok(canonical) = raw.canonicalize() {
        return Some(comparable_path(&canonical));
    }
    let cleaned = comparable_path(raw);
    if let Ok(canonical) = cleaned.canonicalize() {
        return Some(comparable_path(&canonical));
    }
    if let (Some(parent), Some(name)) = (cleaned.parent(), cleaned.file_name()) {
        if let Ok(parent) = parent.canonicalize() {
            return Some(comparable_path(&parent.join(name)));
        }
    }
    Some(cleaned)
}

fn runtime_pinned(root: &Path, canonical_root: &Path, pins: &[PathBuf]) -> bool {
    pins.iter().any(|pin| {
        crate::processes::directory_tail(pin, canonical_root).is_some()
            || crate::processes::directory_tail(pin, root).is_some()
    })
}

fn runtime_pins(data: &Persisted) -> Vec<PathBuf> {
    let mut raw = Vec::new();
    if !data.config.java_path.trim().is_empty() {
        raw.push(data.config.java_path.clone());
    }
    for instance in &data.instances {
        if let Some(path) = instance.java_path.as_deref() {
            raw.push(path.to_owned());
        }
    }
    raw.iter().filter_map(|path| normalize_java_pin(path)).collect()
}

fn runtime_staging_directory(data_dir: &Path, create: bool) -> Option<PathBuf> {
    let staging = safe_join(data_dir, "runtime-staging").ok()?;
    match fs::symlink_metadata(&staging) {
        Ok(metadata) => (metadata.is_dir() && !crate::resources::linked(&metadata)).then_some(staging),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
            fs::create_dir_all(&staging).ok()?;
            let metadata = fs::symlink_metadata(&staging).ok()?;
            (metadata.is_dir() && !crate::resources::linked(&metadata)).then_some(staging)
        }
        Err(_) => None,
    }
}

fn clean_removing_runtime_stages(staging: &Path) -> Vec<(String, u64)> {
    let mut removed = Vec::new();
    let Ok(entries) = fs::read_dir(staging) else { return removed };
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else { continue };
        if crate::instances::stage_token(name, "removing-").is_none() {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
        if !metadata.is_dir() || crate::resources::linked(&metadata) {
            continue;
        }
        let size = runtime_tree_size(&path);
        match remove_runtime_tree(&path) {
            Ok(()) => removed.push((name.to_owned(), size)),
            Err(error) => eprintln!("[voxelight/runtimes] cannot finish removing {name}: {error}"),
        }
    }
    removed
}

/// Startup sweep for launcher-managed Java runtimes. The caller holds the
/// operation lock. Only real `<data>/runtimes/<component>/<version>` folders
/// unused for 30 days, unpinned and not needed by an installed version or a
/// managed server are retired through `runtime-staging/removing-<uuid>`.
pub(crate) fn sweep_unused_runtimes(state: &LauncherState) {
    let Ok(data) = state.snapshot() else { return };
    if !data.config.java_auto_download {
        return;
    }
    let now = std::time::SystemTime::now();
    let mut removed_stages = Vec::new();
    if let Some(staging) = runtime_staging_directory(&state.data_dir, false) {
        removed_stages = clean_removing_runtime_stages(&staging);
    }
    let runtimes = state.data_dir.join("runtimes");
    let mut components = runtime_components(&runtimes);
    let mut removed_live: Vec<(String, u64)> = Vec::new();
    if !components.is_empty() {
        let required_majors = crate::instances::installed_java_majors(state, &data)
            .zip(crate::server_manager::managed_server_java_majors(state))
            .map(|(mut installed, servers)| {
                installed.extend(servers);
                installed
            });
        let pins = runtime_pins(&data);
        for (component, mut candidates) in components.drain(..) {
            // If any installed version or managed server cannot be resolved,
            // keep every runtime rather than guess what it needs.
            let Some(required_majors) = &required_majors else { continue };
            candidates.sort_by(|left, right| runtime_version_order(&right.0, &left.0));
            let major = known_runtime_component_major(&component)
                .or_else(|| candidates.iter().find_map(|(_, root, _)| runtime_release_major(root)));
            let needed = major.is_some_and(|major| required_majors.contains(&major));
            for (index, (version, root, canonical_root)) in candidates.into_iter().enumerate() {
                let marker = root.join(RUNTIME_MARKER);
                match fs::symlink_metadata(&marker) {
                    Ok(metadata) => {
                        if crate::resources::linked(&metadata) || !metadata.is_file() {
                            continue;
                        }
                        let Ok(modified) = metadata.modified() else { continue };
                        if !now.duration_since(modified).is_ok_and(|age| age >= RUNTIME_KEEP) {
                            continue;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        touch_runtime_marker(&root);
                        continue;
                    }
                    Err(_) => continue,
                }
                if major.is_none() || (needed && index == 0) {
                    continue;
                }
                if runtime_pinned(&root, &canonical_root, &pins) {
                    continue;
                }
                let size = runtime_tree_size(&root);
                let Some(staging) = runtime_staging_directory(&state.data_dir, true) else {
                    eprintln!("[voxelight/runtimes] cannot prepare the runtime staging directory");
                    continue;
                };
                let target = staging.join(format!("removing-{}", uuid::Uuid::new_v4()));
                if let Err(error) = crate::instances::rename_owned_directory(&root, &target) {
                    eprintln!("[voxelight/runtimes] cannot retire {component}/{version}: {error}");
                    continue;
                }
                match remove_runtime_tree(&target) {
                    Ok(()) => removed_live.push((format!("runtimes/{component}/{version}"), size)),
                    Err(error) => {
                        eprintln!("[voxelight/runtimes] cannot finish removing {component}/{version}: {error}");
                    }
                }
            }
        }
    }
    if removed_live.is_empty() && removed_stages.is_empty() {
        return;
    }
    let total = removed_live
        .iter()
        .chain(removed_stages.iter())
        .fold(0u64, |sum, (_, size)| sum.saturating_add(*size));
    let mut parts = Vec::new();
    if !removed_live.is_empty() {
        let names: Vec<_> = removed_live.iter().map(|(name, _)| name.as_str()).collect();
        parts.push(format!("已清理 30 天未使用的 Java 运行时：{}", names.join("、")));
    }
    if !removed_stages.is_empty() {
        let names: Vec<_> = removed_stages.iter().map(|(name, _)| name.as_str()).collect();
        parts.push(format!("已清理上次未删完的 Java 运行时：{}", names.join("、")));
    }
    let message = format!("{}；释放 {:.1} MB（{total} 字节）", parts.join("；"), total as f64 / (1024.0 * 1024.0));
    log_optional(None, state, None, "info", message);
}

async fn verify_runtime_files(
    control: &crate::downloads::DownloadControl,
    manifest: &Download,
    files: &[Download],
) -> Result<(), String> {
    for file in std::iter::once(manifest).chain(files) {
        control.checkpoint().await?;
        if !control.during_cancellable_io(file_valid(file)).await?? {
            return Err("SHA-1 或文件大小校验失败".into());
        }
    }
    Ok(())
}

fn publish_runtime(
    stage: &mut crate::instances::StagingDirectory,
    target: &Path,
) -> Result<(), String> {
    use crate::instances::rename_owned_directory;
    fs::create_dir_all(target.parent().ok_or("下载路径缺少父目录")?).map_err(|e| e.to_string())?;
    let previous = stage.path().with_file_name(format!("previous-{}", uuid::Uuid::new_v4()));
    let replacing = target.is_dir();
    if replacing {
        rename_owned_directory(target, &previous).map_err(|e| e.to_string())?;
    }
    if let Err(error) = stage.publish(target) {
        if replacing {
            crate::storage::retry_transient_io(|| rename_owned_directory(&previous, target)).map_err(|e| e.to_string())?;
        }
        return Err(error.to_string());
    }
    if replacing {
        let _ = remove_runtime_tree(&previous);
    }
    Ok(())
}

async fn install_official_java(
    state: &LauncherState,
    app: Option<&AppHandle>,
    metadata: &Value,
    config: &Config,
    constraint: &JavaConstraint,
    resolver: &(dyn Fn(&str) -> String + Sync),
    emit_final_progress: bool,
) -> Result<JavaRuntime, String> {
    constraint.validate().map_err(|error| error.to_string())?;
    let effective = crate::source_select::with_effective_source(state, config).await?;
    let config = &effective;
    let required = constraint.required;
    let component = metadata["javaVersion"]["component"]
        .as_str()
        .or_else(|| match required {
            8 => Some("jre-legacy"),
            16 => Some("java-runtime-alpha"),
            17 => Some("java-runtime-gamma"),
            21 => Some("java-runtime-delta"),
            25 => Some("java-runtime-epsilon"),
            _ => None,
        })
        .ok_or("Mojang 未提供此 Java 主版本的运行时组件")?;
    validate_id(component)?;
    state.control.checkpoint().await?;
    let mut stage = create_runtime_stage(&state.data_dir)?;
    let runtime = java_runtime_index(state, component, &config.download_source, resolver).await?;
    let vendor_version = runtime["version"]["name"]
        .as_str()
        .ok_or("Java运行时版本信息缺失")?;
    validate_id(vendor_version)?;
    let target = safe_join(
        &state.data_dir,
        &format!("runtimes/{component}/{vendor_version}"),
    )?;
    let root = stage.path();
    let manifest_download =
        download_from(&runtime["manifest"], root, Some("runtime-manifest.json"))?;
    let (runtime_manifest, _) = ensure_json_download_with_source_and_control_resolved(
        state.client(),
        &manifest_download,
        &config.download_source,
        Some(&state.control),
        resolver,
        |value| {
            let files = value["files"].as_object().ok_or("Java运行时文件清单无效")?;
            for (path, entry) in files {
                match entry["type"].as_str() {
                    Some("directory") => {
                        safe_join(root, path)?;
                    }
                    Some("file") => {
                        download_from(&entry["downloads"]["raw"], root, Some(path))?;
                    }
                    Some("link") => {
                        return Err(
                            "Windows运行时清单包含符号链接，当前安装器拒绝不安全的链接条目".into(),
                        )
                    }
                    _ => return Err("Java运行时清单包含未知文件类型".into()),
                }
            }
            Ok(())
        },
    )
    .await?;
    let mut files = Vec::new();
    for (path, entry) in runtime_manifest["files"]
        .as_object()
        .ok_or("Java运行时文件清单无效")?
    {
        state.control.checkpoint().await?;
        match entry["type"].as_str() {
            Some("directory") => {
                tokio::fs::create_dir_all(safe_join(root, path)?)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Some("file") => files.push(download_from(
                &entry["downloads"]["raw"],
                root,
                Some(path),
            )?),
            Some("link") => {
                return Err("Windows运行时清单包含符号链接，当前安装器拒绝不安全的链接条目".into())
            }
            _ => return Err("Java运行时清单包含未知文件类型".into()),
        }
    }
    let total = files.len();
    if total > 20_000 {
        return Err("Java运行时文件数量超出限制".into());
    }
    let total_bytes = files.iter().filter_map(|file| file.size).sum::<u64>();
    if total_bytes > 2 * 1024 * 1024 * 1024 {
        return Err("Java运行时总体积超出限制".into());
    }
    let done = AtomicUsize::new(0);
    let bytes = AtomicU64::new(0);
    let version_id = metadata["id"].as_str().unwrap_or(component);
    log_optional(app,state,None,"info",format!("安装Mojang Windows x64 Java {required} ({vendor_version})，共{total}个文件，逐文件SHA-1校验"));
    progress_optional(
        app,
        state,
        version_id,
        "java-runtime",
        0,
        total,
        0,
        total_bytes,
        format!("下载官方Java {required}"),
    );
    let download_source = config.download_source.as_str();
    let files = stream::iter(files.into_iter().map(|file| {
        let done = &done;
        let bytes = &bytes;
        async move {
            ensure_download_with_source_and_control_resolved_state(
                state,
                &file,
                download_source,
                Some(&state.control),
                resolver,
            )
            .await?;
            let completed = done.fetch_add(1, Ordering::Relaxed) + 1;
            let completed_bytes =
                bytes.fetch_add(file.size.unwrap_or(0), Ordering::Relaxed) + file.size.unwrap_or(0);
            let report = if emit_final_progress {
                completed == 1 || completed % 10 == 0 || completed == total
            } else {
                completed < total && (completed == 1 || completed % 10 == 0)
            };
            if report {
                progress_optional(
                    app,
                    state,
                    version_id,
                    "java-runtime",
                    completed,
                    total,
                    completed_bytes,
                    total_bytes,
                    format!("官方Java已校验{completed}/{total}个文件"),
                );
            }
            Ok::<_, String>(file)
        }
    }))
    .buffer_unordered(config.download_concurrency.clamp(1, 16))
    .try_collect::<Vec<_>>()
    .await?;
    verify_runtime_files(&state.control, &manifest_download, &files).await?;
    let java_path = safe_join(root, "bin/java.exe")?;
    let mut java = state.control.during_cancellable_io(inspect_java(java_path))
        .await?
        .ok_or("官方Java文件校验通过，但java -version无法运行；请检查系统兼容性和文件权限")?;
    constraint.check_architecture(&java).map_err(|error| error.to_string())?;
    if java.major != required || !constraint.allows(java.major) {
        return Err(format!(
            "官方Java实际主版本{}与游戏要求{required}不一致",
            java.major
        ));
    }
    java.path = process_path_text(&safe_join(&target, "bin/java.exe")?)?;
    state.control.checkpoint().await?;
    publish_runtime(&mut stage, &target)?;
    touch_runtime_marker(&target);
    log_optional(
        app,
        state,
        None,
        "info",
        format!("官方Java {} 已安装并通过实际运行检测", java.version),
    );
    Ok(java)
}

pub(crate) async fn select_or_install_java(
    state: &LauncherState,
    app: &AppHandle,
    config: &Config,
    metadata: &Value,
    usage: JavaUse,
) -> Result<JavaRuntime, String> {
    // The managed vanilla server and loader installers pass Mojang metadata.
    let constraint = JavaConstraint { usage, ..java_constraint(metadata, None) };
    select_or_install_java_constrained(state, Some(app), config, metadata, constraint, &identity_url, true).await
}

fn java_download_unavailable(error: &str) -> bool {
    if error.contains("SHA-1") || error.contains(crate::downloads::CANCELLED) {
        return false;
    }
    // An unusable session client returns its proxy error before the first request.
    if crate::network::Error::is_code(error) || error == "Mojang 未提供此 Java 主版本的运行时组件" {
        return true;
    }
    // The download helpers aggregate all attempts. A later timeout must never
    // hide a failed validation or a local write error from an earlier source.
    let attempts = error.strip_prefix("元数据候选均失败：").or_else(|| {
        error.strip_prefix("资源下载失败（")?.split_once("）：").map(|(_, details)| details)
    });
    attempts.is_some_and(|attempts| attempts.split('；').all(|attempt| {
        let Some((_, reason)) = attempt.split_once('：') else { return false; };
        matches!(reason, crate::parts::STALLED | "下载在预期大小之前结束" | "Mojang 未提供该组件的 Windows x64 运行时")
            || [
                "元数据请求失败：", "下载服务返回错误：", "下载失败（HTTP ",
                "error sending request", "HTTP status client error", "HTTP status server error",
                "request or response body error", "error decoding response body", "operation timed out",
            ].iter().any(|prefix| reason.starts_with(prefix))
    }))
}

fn java_install_result(
    installed: Result<JavaRuntime, String>,
    selected: Result<JavaRuntime, JavaMismatch>,
    constraint: &JavaConstraint,
    warn: impl FnOnce(String),
) -> Result<JavaRuntime, String> {
    match (installed, selected) {
        (Err(error), Ok(java)) if constraint.allows(java.major) && java_download_unavailable(&error) => {
            warn(format!("无法下载首选的 Java {}，改用已安装的 Java {}", constraint.required, java.major));
            Ok(java)
        }
        (result, _) => result,
    }
}

async fn select_or_install_java_constrained(
    state: &LauncherState,
    app: Option<&AppHandle>,
    config: &Config,
    metadata: &Value,
    constraint: JavaConstraint,
    resolver: &(dyn Fn(&str) -> String + Sync),
    emit_final_progress: bool,
) -> Result<JavaRuntime, String> {
    // Probing installed runtimes can take seconds each; a cancel ends the wait.
    let selected = state.control.during_cancellable_io(select_java(config, &state.data_dir, &constraint)).await?;
    let java = if needs_official_install(config, &selected, &constraint) {
        let installed = install_official_java(
            state,
            app,
            metadata,
            config,
            &constraint,
            resolver,
            emit_final_progress,
        )
        .await;
        state.control.checkpoint().await?;
        java_install_result(installed, selected, &constraint, |message| log_optional(app, state, None, "warn", message))?
    } else {
        selected.map_err(|error| error.to_string())?
    };
    if let Some(root) = managed_runtime_root(&state.data_dir, &java.path) {
        touch_runtime_marker(&root);
    }
    if let Some(warning) = java_preference_warning(&java, &constraint) {
        log_optional(app, state, None, "warn", warning);
    }
    Ok(java)
}

#[tauri::command]
pub async fn install_java(
    app: AppHandle,
    state: tauri::State<'_, Arc<LauncherState>>,
    game_version: String,
    request_id: Option<String>,
) -> Result<JavaRuntime, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            validate_id(&game_version)?;
            let _guard = state
                .operation
                .try_lock()
                .map_err(|_| "已有安装或启动准备任务运行")?;
            let task = state
                .control
                .begin("java", &game_version, "安装Mojang官方Java")?;
            let result = async {
                let config = state.snapshot()?.config;
                let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
                let metadata = resolve_metadata(&state, &game_version, &root).await?;
                let constraint = java_constraint(&metadata, crate::resources::detect_loader(&metadata));
                install_official_java(&state, Some(&app), &metadata, &config, &constraint, &identity_url, true).await
            }
            .await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result
        })
        .await
}

/// Native libraries that no start used for this long are removed.
const UNUSED_NATIVES: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Unpacks the native libraries where the last start with the same libraries left them.
///
/// `lwjgl.dll` in LWJGL 3.1.6 through 3.3.4 can crash when a thread ends while Windows
/// still loads the file, and a virus scanner makes that time long for a file it has not
/// seen before. With a new folder for every start, about 4 in 100 starts of a test pack
/// crashed on such a PC; with the same folder, under 1 in 100 did. The threads that ended
/// there were a mod's (log readers of a helper process). A folder that cannot be used, or
/// a file that another game holds and that differs, gives this start a folder of its own.
fn prepare_natives(
    metadata: &Value,
    root: &Path,
    scratch: &crate::process_output::LaunchScratch,
) -> Result<PathBuf, String> {
    let kept = native_set(metadata, root).and_then(|(set, mut known)| {
        let folder = scratch.beside(&format!("natives-{set}"))?;
        known.extend(extract_natives(metadata, root, &folder)?);
        // Another game of this folder may hold any file in it.
        if scratch.alone() {
            tidy_natives(&folder, &known);
        }
        let _ = crate::instances::set_directory_time(&folder, std::time::SystemTime::now());
        Ok(folder)
    });
    match kept {
        Ok(folder) => Ok(folder),
        Err(error) => {
            eprintln!("[voxelight/natives] the kept libraries cannot be used: {error}");
            let natives = scratch.natives()?;
            extract_natives(metadata, root, &natives)?;
            Ok(natives)
        }
    }
}

/// In LWJGL 3.1.6, 3.2.x and 3.3.0 through 3.3.4, a thread exiting during load can make
/// `DllMain` query the JVM before `JNI_OnLoad` sets its pointer. Since 3.3.5, LWJGL
/// only queries the JVM on detach for threads it attached itself (upstream 9a485c1).
fn lwjgl_load_race(metadata: &Value) -> bool {
    let Some(libraries) = metadata["libraries"].as_array() else { return false };
    let (mut core, mut native) = (HashSet::new(), HashSet::new());
    for library in libraries {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        let Some(name) = library["name"].as_str().and_then(|name| name.strip_prefix("org.lwjgl:lwjgl:")) else {
            continue;
        };
        let name = name.strip_suffix("@jar").unwrap_or(name);
        let (version, classifier) = name.split_once(':').unwrap_or((name, ""));
        if matches!(classifier, "natives-windows-x86" | "natives-windows-arm64") {
            continue;
        }
        let Ok(artifact) = classpath_artifact_path(library) else { return false };
        if let Some(path) = artifact {
            let slot = match classifier {
                "" => &mut core,
                "natives-windows" => &mut native,
                _ => return false,
            };
            slot.insert((version, PathBuf::from(path)));
        }
        match native_classifier(library) {
            Ok(Some(download)) => {
                let Some(path) = download["path"].as_str() else { return false };
                native.insert((version, PathBuf::from(path)));
            }
            Err(_) => return false,
            Ok(None) => {}
        }
    }
    if core.len() != 1 || native.len() != 1 {
        return false;
    }
    let (version, _) = core.into_iter().next().unwrap();
    let (dll, _) = native.into_iter().next().unwrap();
    let Some((series, patch)) = version.rsplit_once('.') else { return false };
    version == dll && matches!((series, patch.parse::<u32>()),
        ("3.1", Ok(6)) | ("3.2", Ok(_)) | ("3.3", Ok(0..=4)))
}

/// The game's own line that its graphics backend is up, so `lwjgl.dll` has loaded.
pub(crate) fn graphics_backend_line(line: &str) -> bool {
    line.contains("Backend library:") || line.contains("LWJGL Version:")
}

/// What tells one set of native libraries from another, and the names of the files that
/// the game unpacks itself from libraries such as `lwjgl-3.3.1-natives-windows.jar`.
fn native_set(metadata: &Value, root: &Path) -> Result<(uuid::Uuid, HashSet<String>), String> {
    let libraries = safe_join(root, "libraries")?;
    let mut hash = sha2::Sha256::new();
    let mut known = HashSet::new();
    for library in metadata["libraries"].as_array().ok_or("依赖列表无效")? {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        let name = library["name"].as_str().unwrap_or_default();
        if let Some(entry) = native_classifier(library)? {
            hash.update(format!("{name}\0{}\0", entry["sha1"].as_str().unwrap_or_default()));
            continue;
        }
        let artifact = &library["downloads"]["artifact"];
        let Some(path) = artifact["path"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| maven_path(name).ok())
            .filter(|path| path.contains("natives-windows") || name.contains(":natives-windows"))
        else {
            continue;
        };
        hash.update(format!("{name}\0{}\0", artifact["sha1"].as_str().unwrap_or_default()));
        let archive = safe_join(&libraries, &path)
            .ok()
            .and_then(|path| fs::File::open(path).ok())
            .and_then(|file| zip::ZipArchive::new(file).ok());
        for entry in archive.iter().flat_map(|archive| archive.file_names()).flatten() {
            if let Some(file) = entry.rsplit('/').next().filter(|file| !file.is_empty()) {
                known.insert(file.to_lowercase());
            }
        }
    }
    let digest = hash.finalize();
    let set = uuid::Uuid::from_slice(&digest[..16]).map_err(|error| error.to_string())?;
    Ok((set, known))
}

/// Removes what earlier games left in the kept folder, and the libraries that no start
/// used for a month.
fn tidy_natives(folder: &Path, known: &HashSet<String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if known.contains(&entry.file_name().to_string_lossy().to_lowercase()) {
            continue;
        }
        let path = entry.path();
        let _ = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&path),
            _ => fs::remove_file(&path),
        };
    }
    let Some(scratch) = folder.parent() else {
        return;
    };
    for entry in fs::read_dir(scratch).into_iter().flatten().flatten() {
        let path = entry.path();
        let named = entry
            .file_name()
            .to_str()
            .is_some_and(|name| crate::instances::stage_token(name, "natives-").is_some());
        let unused = fs::symlink_metadata(&path).is_ok_and(|metadata| {
            metadata.is_dir()
                && metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.elapsed().ok())
                    .is_some_and(|age| age > UNUSED_NATIVES)
        });
        if named && unused && path != folder {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Unpacks the native libraries into `natives` and returns the names it holds them under.
/// A file that is already there with the same content is left as it is.
fn extract_natives(metadata: &Value, root: &Path, natives: &Path) -> Result<HashSet<String>, String> {
    use std::io::Read;
    let native_libraries = metadata["libraries"].as_array().ok_or("依赖列表无效")?;
    fs::create_dir_all(natives).map_err(|e| e.to_string())?;
    let libraries = safe_join(root, "libraries")?;
    let mut expanded = 0u64;
    let mut names = HashSet::new();
    for library in native_libraries {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        let Some(file) = native_download(library, &libraries)? else {
            continue;
        };
        let input = fs::File::open(file.path).map_err(|e| e.to_string())?;
        let mut archive =
            zip::ZipArchive::new(input).map_err(|e| format!("原生依赖 ZIP 无效：{e}"))?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.into_owned();
            if entry.is_dir() || name.starts_with("META-INF/") {
                continue;
            }
            if library["extract"]["exclude"]
                .as_array()
                .is_some_and(|excludes| {
                    excludes
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|prefix| name.starts_with(prefix))
                })
            {
                continue;
            }
            // A native jar cannot create links, overwrite anything outside this fresh directory,
            // or expand to an unreasonable size.
            if entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
            {
                return Err("原生依赖包含不允许的符号链接".into());
            }
            expanded = expanded
                .checked_add(entry.size())
                .ok_or("ZIP 解压大小溢出")?;
            if expanded > 512 * 1024 * 1024 || entry.size() > 128 * 1024 * 1024 {
                return Err("原生依赖解压超出大小限制".into());
            }
            let path = safe_join(natives, &name)?;
            let size = entry.size();
            let mut bytes = Vec::new();
            (&mut entry)
                .take(size + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 != size {
                return Err("原生依赖的大小与记录不符".into());
            }
            if let Some(first) = name.split('/').next() {
                names.insert(first.to_lowercase());
            }
            // Writing a file again makes it new to a virus scanner: see prepare_natives.
            let same = fs::metadata(&path).is_ok_and(|metadata| metadata.len() == size)
                && fs::read(&path).is_ok_and(|current| current == bytes);
            if same {
                continue;
            }
            fs::create_dir_all(path.parent().ok_or("解压路径无效")?).map_err(|e| e.to_string())?;
            // A game that runs from the same folder never sees half a file.
            let part = safe_join(natives, &format!("{}.part", uuid::Uuid::new_v4()))?;
            let written = fs::write(&part, &bytes)
                .and_then(|()| crate::storage::retry_transient_io(|| fs::rename(&part, &path)));
            if let Err(error) = written {
                let _ = fs::remove_file(&part);
                return Err(error.to_string());
            }
        }
    }
    Ok(names)
}

fn expand(text: &str, variables: &HashMap<String, String>) -> Result<String, String> {
    let unsupported = || format!("此版本的启动参数包含尚未支持的变量：{text}");
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((prefix, placeholder)) = rest.split_once("${") {
        let (key, tail) = placeholder.split_once('}').ok_or_else(unsupported)?;
        result.push_str(prefix);
        result.push_str(variables.get(key).ok_or_else(unsupported)?);
        rest = tail;
    }
    result.push_str(rest);
    Ok(result)
}

fn read_arguments(
    values: &Value,
    variables: &HashMap<String, String>,
) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for argument in values.as_array().ok_or("启动参数列表无效")? {
        if let Some(text) = argument.as_str() {
            result.push(expand(text, variables)?);
        } else if rules_allow(argument.get("rules")) {
            match &argument["value"] {
                Value::String(text) => result.push(expand(text, variables)?),
                Value::Array(values) => {
                    for text in values {
                        result.push(expand(text.as_str().ok_or("启动参数类型无效")?, variables)?);
                    }
                }
                _ => return Err("条件启动参数无效".into()),
            }
        }
    }
    Ok(result)
}

fn classpath_artifact_path(library: &Value) -> Result<Option<String>, String> {
    if let Some(path) = library["downloads"]["artifact"]["path"].as_str() {
        Ok(Some(path.to_owned()))
    } else if !native_only(library) {
        maven_path(library["name"].as_str().ok_or("库名称缺失")?).map(Some)
    } else {
        Ok(None)
    }
}

fn classpath_artifact(library: &Value, libraries: &Path) -> Result<Option<PathBuf>, String> {
    classpath_artifact_path(library)?.map(|path| safe_join(libraries, &path)).transpose()
}

fn build_classpath(metadata: &Value, root: &Path, id: &str) -> Result<String, String> {
    let libraries = safe_join(root, "libraries")?;
    let mut paths = Vec::new();
    for library in metadata["libraries"].as_array().ok_or("依赖列表无效")? {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        if let Some(path) = classpath_artifact(library, &libraries)? {
            if !path.is_file() {
                return Err(format!("依赖库缺失：{}", path.display()));
            }
            // Older profiles list a JAR again for its natives.
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths.push(prepared_client_jar(metadata, root, id)?);
    let entries = paths.iter().map(|p| process_path_text(p)).collect::<Result<Vec<_>, _>>()?;
    if let Some(path) = entries.iter().find(|path| path.contains(';')) {
        return Err(format!("{}{path}", crate::errors::CLASSPATH_SEPARATOR_PREFIX));
    }
    Ok(entries.join(";"))
}

fn materialize_legacy_assets(
    metadata: &Value,
    root: &Path,
    game_dir: &Path,
) -> Result<PathBuf, String> {
    fn digest(path: &Path, limit: u64) -> Result<String, String> {
        use std::io::Read;
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut hash = Sha1::new();
        std::io::copy(&mut file.take(limit), &mut hash).map_err(|e| e.to_string())?;
        Ok(format!("{:x}", hash.finalize()))
    }

    let Some(id) = metadata["assetIndex"]["id"].as_str() else {
        return safe_join(root, "assets");
    };
    validate_id(id)?;
    let index = parse_json(
        &fs::read(safe_join(root, &format!("assets/indexes/{id}.json"))?)
            .map_err(|e| e.to_string())?,
    )?;
    let virtual_assets = index["virtual"].as_bool().unwrap_or(false);
    let map_resources = index["map_to_resources"].as_bool().unwrap_or(false);
    let directory = safe_join(root, &format!("assets/virtual/{id}"))?;
    if virtual_assets || map_resources {
        for (name, object) in index["objects"].as_object().ok_or("资源索引无效")? {
            let hash = object["hash"]
                .as_str()
                .filter(|s| valid_sha1(s))
                .ok_or("资源哈希无效")?
                .to_ascii_lowercase();
            let source = safe_join(root, &format!("assets/objects/{}/{hash}", &hash[..2]))?;
            let size = match object["size"].as_u64() {
                Some(size) => size,
                None => fs::metadata(&source).map_err(|e| e.to_string())?.len(),
            };
            for (enabled, resource) in [(virtual_assets, false), (map_resources, true)] {
                if !enabled {
                    continue;
                }
                let target = if resource {
                    safe_join(&safe_join(game_dir, "resources")?, name)?
                } else {
                    safe_join(&directory, name)?
                };
                let exists = target.try_exists().map_err(|e| e.to_string())?;
                if exists {
                    let len = fs::metadata(&target).map_err(|e| e.to_string())?.len();
                    if resource && len >= size {
                        continue;
                    }
                    if len == size && digest(&target, u64::MAX)? == hash {
                        continue;
                    }
                }
                let parent = target.parent().ok_or("资源路径无效")?;
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                let temp = parent.join(format!(".launcher-{}.part", uuid::Uuid::new_v4()));
                let part = crate::download_io::DownloadPart::create(temp.clone()).map_err(|e| e.to_string())?;
                let copied = fs::copy(&source, &temp).map_err(|e| e.to_string())?;
                if copied != size || digest(&temp, u64::MAX)? != hash {
                    return Err("SHA-1 或文件大小校验失败".into());
                }
                if resource && exists {
                    // An interrupted copy is a strict prefix. Other resources belong to the user.
                    let len = fs::metadata(&target).map_err(|e| e.to_string())?.len();
                    if len >= size || digest(&target, u64::MAX)? != digest(&temp, len)? {
                        continue;
                    }
                }
                if exists { part.publish(&target) } else { part.publish_new(&target) }
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(if virtual_assets {
        directory
    } else {
        safe_join(root, "assets")?
    })
}

fn server_parts(address: &str) -> Result<(String, u16), String> {
    let (host, port) = crate::servers::split_address(address)?;
    if host.starts_with('-') || host.contains(['"', '\'']) {
        return Err("服务器地址格式无效".into());
    }
    Ok((host, port))
}

fn append_direct_connect(
    arguments: &mut Vec<String>,
    metadata: &Value,
    address: &str,
) -> Result<(), String> {
    let (host, port) = server_parts(address)?;
    let quick_play = metadata["arguments"]["game"]
        .as_array()
        .is_some_and(|values| {
            values.iter().any(|v| {
                v["rules"].as_array().is_some_and(|rules| {
                    rules.iter().any(|rule| {
                        rule["features"]["is_quick_play_multiplayer"].as_bool() == Some(true)
                    })
                })
            })
        });
    if quick_play {
        let endpoint = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        arguments.extend(["--quickPlayMultiplayer".into(), endpoint]);
    } else {
        arguments.extend(["--server".into(), host, "--port".into(), port.to_string()]);
    }
    Ok(())
}

/// Launch preparation installs the official base and client jar. These scan
/// states are exactly what that step repairs; blocking them would turn a
/// formerly working launch into a dead end. A damaged loader profile or an
/// impossible main class cannot be fixed by the generic launch installer.
fn launch_issue_is_repairable(reason: &str) -> bool {
    matches!(reason, "baseMissing" | "clientJarMissing")
}

pub(crate) async fn with_launch_preparation<T, F>(
    state: &LauncherState,
    task_id: &str,
    id: &str,
    instance_id: Option<&str>,
    prepare: impl FnOnce(Persisted) -> F,
) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    validate_id(id)?;
    state.control.claim_launch(task_id, id, instance_id)?;
    let _guard = state
        .control
        .wait_for_turn(&state.operation, task_id)
        .await?;
    if !state.control.activate(task_id) {
        return Err(crate::downloads::CANCELLED.into());
    }

    let result = async {
        let snapshot = state.snapshot()?;
        let instance = target_instance(&snapshot, id, instance_id)?;
        if let Some(row) = instance {
            let folder = if row.game_folder.is_empty() { &snapshot.config.game_directory } else { &row.game_folder };
            if crate::instances::game_folder_missing(folder) {
                return Err(format!("{}{}", crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX, crate::errors::GAME_FOLDER_DRIVE_MISSING));
            }
        }
        let instance_id = instance.map(|row| row.id.as_str());
        if let Some(reason) = instance
            .and_then(|value| value.issue.as_deref())
            .filter(|reason| !launch_issue_is_repairable(reason))
        {
            return Err(format!(
                "{}{reason}",
                crate::errors::INSTANCE_LAUNCH_BLOCKED_PREFIX
            ));
        }
        let directory = game_directory(&snapshot.config, id, instance)?;
        state.games.require_directory_stopped(&directory, instance_id, true)?;
        // A launch writes the launch time and changes the files that an
        // unfinished restore or pack update still has to check.
        if let Some(id) = instance_id {
            crate::instances::require_no_pending_restore(state, id)?;
        } else {
            crate::instances::require_version_available(state, Path::new(&snapshot.config.game_directory), id)?;
        }
        crate::resources::resource_transactions::require_launch_ready(&directory)?;

        state.control.checkpoint().await?;
        prepare(snapshot).await
    }
    .await;
    if state.control.finish(task_id, result.as_ref().err().map(String::as_str)) {
        return Err(crate::downloads::CANCELLED.into());
    }
    result
}

/// A backend caller that names only a version (a shortcut, Lumen or MCP) uses
/// the matching version-folder instance of the active game folder, so its
/// stored isolation and settings apply.
pub(crate) fn version_instance_for_launch(data: &Persisted, version_id: &str) -> Option<String> {
    data.instances
        .iter()
        .find(|instance| {
            instance.is_version_folder()
                && instance.version_id == version_id
                && !instance.hidden
                && instance.folder_missing_since.is_none()
                && (instance.game_folder.is_empty()
                    || crate::models::same_game_folder_path(
                        &instance.game_folder,
                        &data.config.game_directory,
                    ))
        })
        .map(|instance| instance.id.clone())
}

/// The game folder whose `versions/` holds this instance's profile. A managed
/// legacy record lives under the active folder; a version instance belongs to
/// the folder it was scanned from.
pub(crate) fn metadata_root(data: &Persisted, instance: Option<&Instance>) -> Result<PathBuf, String> {
    match instance.filter(|instance| !instance.game_folder.trim().is_empty()) {
        Some(instance) => crate::processes::configured_game_root(Path::new(&instance.game_folder)),
        None => crate::processes::configured_game_root(Path::new(&data.config.game_directory)),
    }
}

/// The instance a resource, log, server or diagnosis request targets. A caller
/// that names only a version gets the version-folder instance of the active
/// game folder, exactly as `launch` does, so the stored isolation applies.
pub(crate) fn target_instance<'a>(
    data: &'a Persisted,
    version_id: &str,
    instance_id: Option<&str>,
) -> Result<Option<&'a Instance>, String> {
    if let Some(id) = instance_id {
        let instance = data
            .instances
            .iter()
            .find(|instance| instance.id == id)
            .ok_or("实例不存在")?;
        return Ok(Some(instance));
    }
    let id = version_instance_for_launch(data, version_id)
        .or_else(|| {
            // A just-created version folder can exist before the next scan has
            // registered it; resolve it by folder name in the active folder.
            data.instances
                .iter()
                .find(|instance| {
                    instance.is_version_folder()
                        && instance.version_id == version_id
                        && !instance.hidden
                        && instance.folder_missing_since.is_none()
                        && crate::models::same_game_folder_path(
                            &instance.game_folder,
                            &data.config.game_directory,
                        )
                })
                .map(|instance| instance.id.clone())
        });
    Ok(id.and_then(|id| {
        data.instances
            .iter()
            .find(|instance| instance.id == id)
    }))
}

pub async fn launch(
    state: Arc<LauncherState>,
    app: AppHandle,
    task_id: String,
    id: String,
    instance_id: Option<String>,
    account_id: Option<String>,
    server_address: Option<String>,
    world_folder: Option<String>,
    world_snapshot: Option<String>,
    graphics_retry: bool,
) -> Result<LaunchResult, String> {
    let shared = state.clone();
    let target = id.clone();
    let requested_instance = instance_id.clone();
    let requested_task = task_id.clone();
    with_launch_preparation(
        &state,
        &requested_task,
        &target,
        requested_instance.as_deref(),
        move |snapshot| {
            launch_prepared(
                shared,
                app,
                task_id,
                id,
                instance_id,
                account_id,
                server_address,
                world_folder,
                world_snapshot,
                graphics_retry,
                snapshot,
            )
        },
    )
    .await
}

/// Stop the launch wait immediately. The check can cancel validation itself
/// while finishing any token rotation already in progress.
pub(crate) async fn cancellable_account_check<T: Send + 'static, F>(
    control: &crate::downloads::DownloadControl,
    check: impl FnOnce(crate::downloads::TaskCancellation) -> F,
) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>> + Send + 'static,
{
    let check = tauri::async_runtime::spawn(check(control.task_cancellation()));
    let result = control.during_cancellable_io(check).await?;
    control.checkpoint().await?;
    result.map_err(|error| error.to_string())?
}

/// The game's proxy flags: the instance's game proxy mode wins over the global
/// one. Built from the saved settings only; credentials are never passed to Java.
fn launch_proxy_args(config: &Config, instance: Option<&Instance>, custom: &[String]) -> Result<Vec<String>, String> {
    let game_proxy_mode = instance
        .and_then(|value| value.game_proxy_mode.as_deref())
        .unwrap_or(&config.game_proxy_mode);
    crate::network::Settings::from_config(config)
        .and_then(|settings| settings.game_args(game_proxy_mode, custom))
        .map_err(|error| error.code().to_owned())
}

pub(crate) fn custom_jvm_arguments(text: &str) -> Result<Vec<String>, String> {
    let mut chars = text.chars().peekable();
    let mut args = Vec::new();
    let mut quote = None;
    let mut current = String::new();
    let mut started = false;
    while let Some(ch) = chars.next() {
        if ch.is_whitespace() && quote.is_none() {
            if started {
                args.push(std::mem::take(&mut current));
                started = false;
            }
            continue;
        }
        started = true;
        // Backslashes are literal unless a double quote follows: then each
        // pair is one backslash, and an odd one left over escapes the quote.
        if ch == '\\' {
            let mut run = 1;
            while chars.next_if_eq(&'\\').is_some() {
                run += 1;
            }
            let before_quote = chars.peek() == Some(&'"');
            current.extend(std::iter::repeat_n('\\', if before_quote { run / 2 } else { run }));
            if before_quote && run % 2 == 1 {
                chars.next();
                current.push('"');
            }
            continue;
        }
        // Single quotes group values, path components and path-list entries.
        // An apostrophe inside a word such as O'Brien remains literal.
        let group_start = current.is_empty() || current.ends_with(['=', ':', '\\', '/', ';']);
        match ch {
            '"' | '\'' if quote == Some(ch) => quote = None,
            '"' if quote.is_none() => quote = Some(ch),
            '\'' if quote.is_none() && group_start => quote = Some(ch),
            _ => current.push(ch),
        }
    }
    if quote.is_some() {
        return Err("JVM 参数引号不匹配".into());
    }
    if started {
        args.push(current);
    }
    for argument in &args {
        let name = argument.split_once('=').map_or(argument.as_str(), |(name, _)| name);
        if !name.starts_with('-')
            || matches!(name, "-jar" | "-cp" | "-classpath" | "--class-path" | "--module-path" | "-p" | "--module" | "-m")
        {
            return Err("自定义 JVM 参数不能覆盖主类、classpath 或响应文件".into());
        }
    }
    Ok(args)
}

/// The launcher-controlled JVM options that come before the version's own
/// arguments: heap, encoding, managed proxy flags, the user's custom options
/// (never heap, main class, classpath or response files) and the temp folder.
fn launcher_jvm_options(
    memory: Vec<String>,
    managed_proxy_args: Vec<String>,
    custom: &[String],
    java_temp: impl FnOnce() -> Result<String, String>,
) -> Result<Vec<String>, String> {
    let mut arguments = memory;
    arguments.push("-Dfile.encoding=UTF-8".into());
    arguments.extend(managed_proxy_args);
    for argument in custom {
        if crate::memory::is_memory_argument(argument) {
            continue;
        }
        arguments.push(argument.clone());
    }
    if !custom
        .iter()
        .any(|argument| argument.starts_with("-Djava.io.tmpdir="))
    {
        arguments.push(format!("-Djava.io.tmpdir={}", java_temp()?));
    }
    Ok(arguments)
}

fn legacy_session(access_token: &str, player_uuid: &str) -> String {
    format!("token:{access_token}:{}", player_uuid.replace('-', ""))
}

fn metadata_jvm_arguments(
    metadata: &Value,
    variables: &HashMap<String, String>,
    natives: &Path,
    classpath: &str,
) -> Result<Vec<String>, String> {
    if let Some(values) = metadata["arguments"].get("jvm") {
        // Only these substitutions may be persisted in the Java response file.
        let mut jvm = HashMap::new();
        for key in [
            "auth_player_name", "auth_uuid", "user_type", "version_name", "version_type",
            "assets_index_name", "launcher_name", "launcher_version", "classpath_separator",
            "classpath", "game_directory", "assets_root", "game_assets", "natives_directory",
            "library_directory",
        ] {
            if let Some(value) = variables.get(key) {
                jvm.insert(key.to_owned(), value.clone());
            }
        }
        let mut arguments = read_arguments(values, &jvm)?;
        arguments.retain(|arg| !crate::memory::is_memory_argument(arg));
        Ok(arguments)
    } else {
        Ok(vec![
            format!("-Djava.library.path={}", process_path_text(natives)?),
            "-cp".into(),
            classpath.to_owned(),
        ])
    }
}

async fn logging_argument(
    state: &LauncherState,
    root: &Path,
    logging_source: Option<&str>,
    metadata: &Value,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<String>, String> {
    // Log4j config is part of official metadata and must be verified before passing to Java.
    if let Some(file) = metadata["logging"]["client"].get("file") {
        let file_id = file["id"].as_str().ok_or("日志配置缺少文件名")?;
        validate_id(file_id)?;
        let download = download_from(file, root, Some(&format!("assets/log_configs/{file_id}")))?;
        let source = logging_source.ok_or("日志配置缺少下载源")?;
        ensure_download_with_policy(
            state.client(),
            state.mirror_client().map(Some),
            &download,
            source,
            DownloadPolicy::Foreground(&state.control),
            resolver,
            Some(&state.data_dir),
            false,
            part_store_for(state, &download).as_ref(),
        )
        .await?;
        let template = metadata["logging"]["client"]["argument"]
            .as_str()
            .ok_or("日志配置参数缺失")?;
        let paths = HashMap::from([("path".into(), process_path_text(&download.path)?)]);
        return expand(template, &paths).map(Some);
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
fn append_version_launch_arguments(
    config: &Config,
    logging: Option<String>,
    metadata: &Value,
    variables: &HashMap<String, String>,
    natives: &Path,
    classpath: &str,
    authlib: Option<(&Path, &str)>,
    target: Option<&quick_play::Target>,
    arguments: &mut Vec<String>,
) -> Result<usize, String> {
    arguments.extend(metadata_jvm_arguments(
        metadata, variables, natives, classpath,
    )?);
    arguments.extend(logging);
    if let Some((injector, server)) = authlib {
        arguments.push(javaagent_argument(injector, server)?);
        arguments.push("-Dauthlibinjector.side=client".into());
    }
    let jvm_argument_count = arguments.len();
    arguments.push(metadata["mainClass"].as_str().ok_or("启动主类缺失")?.into());
    if let Some(legacy) = metadata["_launcherLegacyGameArguments"].as_str() {
        for argument in shell_words::split(legacy).map_err(|e| e.to_string())? {
            arguments.push(expand(&argument, variables)?);
        }
    } else if let Some(values) = metadata["arguments"].get("game") {
        arguments.extend(read_arguments(values, variables)?);
    } else {
        let legacy = metadata["minecraftArguments"]
            .as_str()
            .ok_or("版本不含游戏启动参数")?;
        for argument in shell_words::split(legacy).map_err(|e| e.to_string())? {
            arguments.push(expand(&argument, variables)?);
        }
    }
    // Clients that expose the version type in the debug overlay may also
    // show it on the title screen. Preserve the actual version and loader.
    let game = &mut arguments[jvm_argument_count + 1..];
    if let Some(index) = game.iter().position(|arg| arg == "--versionType") {
        if let Some(label) = game.get_mut(index + 1) {
            if label == "release" || label.is_empty() {
                *label = "Voxelight".into();
            } else if !label.starts_with('-') && !label.contains("Voxelight") {
                label.push_str(" / Voxelight");
            }
        }
    }
    arguments.extend([
        "--width".into(),
        config.screen_width.clamp(320, 16384).to_string(),
        "--height".into(),
        config.screen_height.clamp(240, 16384).to_string(),
    ]);
    if let Some(target) = target {
        target.append(arguments, jvm_argument_count + 1, metadata, variables)?;
    }
    Ok(jvm_argument_count)
}

/// Java's response file text for the JVM options (one quoted option per line).
fn jvm_response_file(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|arg| format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn prepare_launch_install_and_java<'a>(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    instance: Option<&'a crate::models::Instance>,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<(Value, JavaRuntime, Option<&'a str>, InstallCompletion), String> {
    let (_, metadata, completion) =
        install_with_config(state, app, id, config, false, resolver).await?;
    let loader = instance
        .map(|instance| instance.loader.as_str())
        .filter(|loader| matches!(*loader, "forge" | "neoforge" | "fabric" | "quilt"))
        .or_else(|| crate::resources::detect_loader(&metadata));
    let instance_pin = instance.is_some_and(|row| {
        row.java_path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty())
    });
    let constraint = java_constraint(&metadata, loader);
    // A pinned or locally installed runtime never emits a java-runtime download.
    progress_optional(app, state, id, "java-check", 0, 0, 0, 0, "检查 Java 版本和路径");
    let java = select_or_install_java_constrained(state, app, config, &metadata, constraint, resolver, false)
        .await
        .map_err(|error| name_java_pin_source(error, instance_pin))?;
    Ok((metadata, java, loader, completion))
}

async fn launch_prepared(
    state: Arc<LauncherState>,
    app: AppHandle,
    task_id: String,
    id: String,
    instance_id: Option<String>,
    account_id: Option<String>,
    server_address: Option<String>,
    world_folder: Option<String>,
    world_snapshot: Option<String>,
    graphics_retry: bool,
    snapshot: Persisted,
) -> Result<LaunchResult, String> {
    let account = snapshot
        .accounts
        .iter()
        .find(|account| {
            account_id
                .as_ref()
                .map(|id| id == &account.id)
                .unwrap_or(account.is_selected)
        })
        .ok_or("请先添加并选择一个账号")?
        .clone();
    let instance = target_instance(&snapshot, &id, instance_id.as_deref())?;
    let mut config = snapshot.config.clone();
    if let Some(instance) = instance {
        // The heap comes from memory::launch_heap, not config.max_memory_mb.
        if let Some(java) = instance.java_path.as_ref() {
            config.java_path = java.clone();
        }
        if let Some(jvm) = instance.jvm_arguments.as_ref() {
            config.jvm_arguments = jvm.clone();
        }
        if let Some(width) = instance.screen_width {
            config.screen_width = width;
        }
        if let Some(height) = instance.screen_height {
            config.screen_height = height;
        }
    }
    // A version-folder instance reads versions, libraries and assets from its
    // own game folder, not from whichever folder happens to be active.
    if let Some(folder) = instance
        .map(|instance| instance.game_folder.as_str())
        .filter(|folder| !folder.trim().is_empty())
    {
        config.game_directory = folder.to_owned();
        config.normalize_game_folders();
    }
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    let custom = custom_jvm_arguments(&config.jvm_arguments)?;
    let managed_proxy_args = launch_proxy_args(&config, instance, &custom)?;
    let game_dir = game_directory(&config, &id, instance)?;
    let target = quick_play::resolve(
        &state, &snapshot, &id, instance, &game_dir, server_address, world_folder, world_snapshot,
    )?;
    let (metadata, java, loader, completion) =
        prepare_launch_install_and_java(&state, Some(&app), &id, &config, instance, &identity_url)
            .await?;
    if let Some(target) = &target {
        target.verify_client(&metadata, &root, &id)?;
    }
    progress_optional(Some(&app), &state, &id, "natives", 0, 0, 0, 0, "准备原生库和游戏运行环境");
    fs::create_dir_all(&game_dir).map_err(|e| e.to_string())?;
    let mut launch_scratch = crate::process_output::LaunchScratch::create(&game_dir)?;
    let natives = prepare_natives(&metadata, &root, &launch_scratch)?;
    let game_assets = materialize_legacy_assets(&metadata, &root, &game_dir)?;
    let classpath = build_classpath(&metadata, &root, &id)?;
    let assets = safe_join(&root, "assets")?;
    let libraries = safe_join(&root, "libraries")?;
    let logging_source = if metadata["logging"]["client"].get("file").is_some() {
        Some(crate::source_select::effective_download_source(&state, &config.download_source).await?)
    } else {
        None
    };
    let logging = logging_argument(&state, &root, logging_source.as_deref(), &metadata, &identity_url).await?;
    let authlib_injector_path = if account.account_type == "authlib" {
        Some(crate::loaders::authlib_injector(&state).await?)
    } else {
        None
    };
    // Refresh after dependency downloads, immediately before constructing game arguments.
    let (credentials, refresh_guard) = if account.account_type != "offline" {
        progress_optional(Some(&app), &state, &id, "account-check", 0, 0, 0, 0, "检查游戏账号登录状态");
        let auth = app
            .try_state::<Arc<crate::auth::AuthService>>()
            .ok_or("认证服务未初始化")?;
        let (auth, saved, refreshed, id) = (auth.inner().clone(), state.clone(), app.clone(), account.id.clone());
        let (credentials, guard) = cancellable_account_check(&state.control, |cancel| async move {
            let save = crate::auth_commands::SaveRefresh(&saved, Some(&refreshed));
            auth.game_credentials_until_cancelled(&id, save, cancel).await
        }).await?;
        (Some(credentials), Some(guard))
    } else {
        (None, None)
    };
    // Home switches to Starting on complete. A failed account refresh must
    // still belong to preparation, even when every game file was cached.
    report_install_complete(Some(&app), &state, &id, &completion);
    let username = credentials
        .as_ref()
        .map(|c| c.username.as_str())
        .unwrap_or(&account.username);
    let player_uuid = credentials
        .as_ref()
        .map(|c| c.uuid.as_str())
        .unwrap_or(&account.uuid);
    let access_token = credentials
        .as_ref()
        .map(|c| c.access_token.as_str())
        .unwrap_or("0");
    let client_id = credentials
        .as_ref()
        .and_then(|c| c.client_id.as_deref())
        .unwrap_or("");
    let xuid = credentials
        .as_ref()
        .and_then(|c| c.xuid.as_deref())
        .unwrap_or("");
    crate::processes::register_launch_credentials(access_token, player_uuid);
    let session = legacy_session(access_token, player_uuid);
    let variables: HashMap<String, String> = [
        ("auth_player_name", username),
        ("auth_uuid", player_uuid),
        ("auth_access_token", access_token),
        ("auth_session", session.as_str()),
        (
            "user_type",
            if credentials.is_some() {
                "mojang"
            } else {
                "legacy"
            },
        ),
        ("version_name", id.as_str()),
        (
            "version_type",
            metadata["type"].as_str().unwrap_or("release"),
        ),
        (
            "assets_index_name",
            metadata["assetIndex"]["id"].as_str().unwrap_or("legacy"),
        ),
        ("user_properties", "{}"),
        ("clientid", client_id),
        ("auth_xuid", xuid),
        ("launcher_name", "VoxelightLauncher"),
        ("launcher_version", env!("CARGO_PKG_VERSION")),
        ("classpath_separator", ";"),
        ("classpath", classpath.as_str()),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .chain(java_path_variables(&game_dir, &assets, &game_assets, &natives, &libraries)?)
    .collect();
    let auto = crate::memory::effective_mode(&snapshot.config, instance) == "auto";
    let heap = crate::memory::launch_heap(
        &snapshot.config,
        instance,
        loader,
        if auto { crate::resources::count_enabled_mods(&game_dir.join("mods")) } else { Ok(0) },
        crate::memory::system_memory,
        java.is_64bit,
    );
    for (level, message) in &heap.logs {
        log(&app, &state, level, message);
    }
    let max_memory_mb = heap.max_mb;
    validate_java_heap(&java, max_memory_mb)?;
    let (memory, clamped_minimum) = crate::memory::memory_arguments(
        max_memory_mb, crate::memory::effective_min(&snapshot.config, instance),
    );
    if clamped_minimum {
        log(&app, &state, "warn", "初始游戏内存已降到本次启动的最大内存");
    }
    if custom.iter().any(|arg| crate::memory::is_memory_argument(arg)) {
        log(&app, &state, "warn", "已忽略旧自定义 JVM 参数中的内存选项，请在内存设置中调整");
    }
    let mut arguments = launcher_jvm_options(memory, managed_proxy_args, &custom, || {
        process_path_text(&launch_scratch.java_temp()?)
    })?;
    let authlib = authlib_injector_path.as_deref().zip(
        credentials
            .as_ref()
            .and_then(|c| c.authlib_server.as_deref()),
    );
    let jvm_argument_count = append_version_launch_arguments(
        &config,
        logging,
        &metadata,
        &variables,
        &natives,
        &classpath,
        authlib,
        target.as_ref(),
        &mut arguments,
    )?;
    let mut command = tokio::process::Command::new(to_process_path(Path::new(&java.path))?);
    crate::processes::restrict_java_environment(&mut command);
    // Use the direct command line when Java cannot read a path in the ANSI code page.
    let argument_file = if java.major >= 9 {
        launch_scratch.write_args(&jvm_response_file(&arguments[..jvm_argument_count]))?
    } else {
        None
    };
    if let Some(argument_file) = argument_file {
        command.arg(format!("@{}", process_path_text(&argument_file)?));
    } else {
        command.args(&arguments[..jvm_argument_count]);
    }
    command
        .current_dir(to_process_path(&game_dir)?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let lwjgl = lwjgl::Launch {
        enabled: config.use_patched_lwjgl,
        windows_x64: lwjgl::windows_x64(),
        java: &java,
        instance,
        global_jvm: &snapshot.config.jvm_arguments,
        environment_override: lwjgl::environment_override(|name| std::env::var_os(name)),
        metadata: &metadata,
        libraries: &libraries,
        classpath: &classpath,
        natives: &natives,
    };
    let (mut child, choice, skipped, files, started, launch_time) = state.control.start_game_checked(&task_id, |claim| {
        let mut choice = lwjgl.prepare(
            &arguments[..jvm_argument_count],
            crate::patched_lwjgl::BUILDS,
            &state,
            &command,
            &arguments[jvm_argument_count..],
        );
        let mut skipped = lwjgl.race_warning(&arguments[..jvm_argument_count], &choice);
        let files = crate::processes::LaunchFiles::capture(&game_dir, std::time::SystemTime::now());
        let start = || {
            if let Ok(patch) = &choice {
                if !patch.still_valid(&state) {
                    // The original providers passed verification before the patch changed.
                    let reason = "patch changed during launch preparation";
                    skipped = Some(lwjgl::skipped_message(reason));
                    choice = Err(reason.into());
                }
            }
            if graphics_retry && app.get_webview_window("main").is_none() {
                return Err(crate::downloads::CANCELLED.into());
            }
            if let Some(target) = &target {
                target.recheck()?;
            }
            claim()?;
            lwjgl::append_game(
                &mut command,
                &arguments[jvm_argument_count..],
                choice.as_ref().ok().map(|patch| patch.path.as_str()),
            );
            let launch_time = chrono::Utc::now();
            let started = std::time::Instant::now();
            let child = command.spawn().map_err(|e| format!("启动 Java 失败：{e}"))?;
            Ok((child, choice, skipped, files, started, launch_time))
        };
        match &credentials {
            Some(credentials) => app
                .try_state::<Arc<crate::auth::AuthService>>()
                .ok_or("认证服务未初始化")?
                .start_signed_in(&account.id, credentials, start),
            None => start(),
        }
    }).await?;
    drop(refresh_guard);
    launch_scratch.started();
    let game_id = uuid::Uuid::new_v4().to_string();
    let load_race_risk = skipped.is_some();
    let patch = choice.ok().map(Arc::new);
    let Some(pid) = child.id() else {
        if child.wait().await.is_ok() {
            launch_scratch.finished();
        }
        return Err("Java 进程未提供 PID".into());
    };
    // Let the game take the foreground while the launcher is in front, and
    // raise its first visible window once if it still opened behind.
    crate::game_window::allow_game_foreground(pid);
    crate::game_window::watch_game_window(pid);
    let previous_log = files.latest.clone();
    let (game, mut child) = crate::processes::record_game(
        Some(&app), &state, &game_id, child, pid, &id, instance, &game_dir, &root,
        patch.as_ref().map(|value| value.info.clone()), files, launch_time,
    ).await.inspect_err(|_| launch_scratch.finished())?;
    if let Some(message) = skipped {
        log_optional(Some(&app), &state, Some(&game_id), "info", message);
    }
    if graphics_retry {
        log_optional(Some(&app), &state, Some(&game_id), "info", "graphicsLibraryRace: 游戏加载图形库时退出，已自动重新启动一次");
    }
    #[cfg(windows)]
    if let Err(error) = launch_scratch.record_owner(&child, pid) {
        // The spawned Java remains usable. A run without a valid marker
        // is deliberately never reclaimed by the startup sweep.
        eprintln!("[voxelight/scratch] unable to record Java ownership: {error}");
    }
    log_optional(
        Some(&app),
        &state,
        Some(&game_id),
        "info",
        format!(
            "已启动 {id}，Java {}，PID {pid}，游戏目录 {}",
            java.version,
            game_dir.display()
        ),
    );
    // Whether the game said its graphics backend is up, and when both readers are done.
    let graphics_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (readers, mut readers_done) = tokio::sync::mpsc::channel::<()>(1);
    let code_page = crate::process_output::ansi_code_page();
    if let Some(stdout) = child.stdout.take() {
        let app = app.clone();
        let state = state.clone();
        let game_id = game_id.clone();
        let sensitive = access_token.to_owned();
        let graphics_started = graphics_started.clone();
        let reader = readers.clone();
        let patch = patch.clone();
        tauri::async_runtime::spawn(async move {
            let _reader = reader;
            let mut lines = BufReader::new(stdout);
            while let Ok(Some(line)) = lwjgl::next_game_line(&mut lines, patch.as_deref(), code_page).await {
                if graphics_backend_line(&line) {
                    graphics_started.store(true, std::sync::atomic::Ordering::Release);
                }
                let line = if sensitive.len() > 8 {
                    line.replace(&sensitive, "[已隐藏]")
                } else {
                    line
                };
                log_optional(Some(&app), &state, Some(&game_id), "game", line);
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        let app = app.clone();
        let state = state.clone();
        let game_id = game_id.clone();
        let sensitive = access_token.to_owned();
        let graphics_started = graphics_started.clone();
        let reader = readers.clone();
        let patch = patch.clone();
        tauri::async_runtime::spawn(async move {
            let _reader = reader;
            let mut lines = BufReader::new(stderr);
            while let Ok(Some(line)) = lwjgl::next_game_line(&mut lines, patch.as_deref(), code_page).await {
                if graphics_backend_line(&line) {
                    graphics_started.store(true, std::sync::atomic::Ordering::Release);
                }
                let line = if sensitive.len() > 8 {
                    line.replace(&sensitive, "[已隐藏]")
                } else {
                    line
                };
                log_optional(Some(&app), &state, Some(&game_id), "warn", line);
            }
        });
    }
    drop(readers);
    let (mut process, owner) = crate::game_process::GameProcess::new(child);
    if load_race_risk {
        process.graphics_watch = Some((started, graphics_started.clone()));
    }
    crate::processes::register(&app, &state, game, owner);
    let app_for_exit = app.clone();
    let state_for_exit = state.clone();
    let id_for_exit = game_id.clone();
    let directory_for_exit = game_dir.clone();
    tauri::async_runtime::spawn(async move {
        let exit = process.wait().await;
        let exited_at = std::time::Instant::now();
        state_for_exit.games.mark_exited(&id_for_exit, exited_at);
        let elapsed = exited_at.saturating_duration_since(started);
        launch_scratch.finished();
        drop(launch_scratch);
        // Read the game's last lines first. A helper process that kept the pipes open must
        // not hold the exit back for long.
        let _ = tokio::time::timeout(Duration::from_secs(2), readers_done.recv()).await;
        let graphics_started = graphics_started.load(std::sync::atomic::Ordering::Acquire);
        let hint = exit.graphics_load_hint(load_race_risk, graphics_started, elapsed)
            .filter(|_| !crate::processes::logged_graphics_start(&directory_for_exit, previous_log.as_ref()));
        let notice = patch.and_then(|patch| {
            patch.failure_notice(&state_for_exit, exit.success(), exit.requested_stop, graphics_started)
        });
        crate::processes::finish_game(&app_for_exit, &state_for_exit, &id_for_exit, pid, exit, hint, notice);
    });
    Ok(LaunchResult {
        game_id,
        pid,
        version_id: id,
        game_directory: game_dir.to_string_lossy().into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_jvm_paths_keep_backslashes_and_group_quotes() {
        let args = custom_jvm_arguments(
            r#"-Dfoo=C:\a\b -Dconfig="a b" '-Dother=c d' -Dquote=\"hi\""#,
        ).unwrap();
        assert_eq!(args, [r"-Dfoo=C:\a\b", "-Dconfig=a b", "-Dother=c d", r#"-Dquote="hi""#]);
        // Older entries used doubled separators, quoted or unquoted, or quoted single separators.
        for old in [r"-Dfoo=C:\\a\\b", r#""-Dfoo=C:\\a\\b""#, r#""-Dfoo=C:\a\b""#, r"'-Dfoo=C:\a\b'"] {
            let args = custom_jvm_arguments(old).unwrap();
            assert_eq!(args[0].replace(r"\\", r"\"), r"-Dfoo=C:\a\b");
        }
        assert!(custom_jvm_arguments("-Dkey='unfinished").is_err());
        assert!(custom_jvm_arguments("-Dkey=\"unfinished").is_err());
    }

    #[test]
    fn custom_jvm_quotes_follow_backslash_runs_and_keep_apostrophes_in_words() {
        // An even run of backslashes before a quote is literal backslashes; the quote still closes.
        let args = custom_jvm_arguments(r#"-Ddir="C:\My Files\\" -Dnext=1"#).unwrap();
        assert_eq!(args, [r"-Ddir=C:\My Files\", "-Dnext=1"]);
        // An odd run keeps a literal quote.
        assert_eq!(custom_jvm_arguments(r#"-Dq="a\\\"b""#).unwrap(), [r#"-Dq=a\"b"#]);
        // An apostrophe inside a word is part of it.
        assert_eq!(custom_jvm_arguments(r"-Ddir=C:\O'Brien\mods").unwrap(), [r"-Ddir=C:\O'Brien\mods"]);
        assert_eq!(custom_jvm_arguments("-Dmsg=it's -Dx=1").unwrap(), ["-Dmsg=it's", "-Dx=1"]);
        // Grouping still works where a value starts.
        assert_eq!(custom_jvm_arguments("-Dkey='a b' '-Dother=c d'").unwrap(), ["-Dkey=a b", "-Dother=c d"]);
        assert_eq!(custom_jvm_arguments(r"-javaagent:'C:\a b\agent.jar'").unwrap(), [r"-javaagent:C:\a b\agent.jar"]);
    }

    #[test]
    fn single_quoted_jvm_path_components_and_path_lists_keep_word_apostrophes() {
        let args = custom_jvm_arguments(
            r"-Ddir=C:\'My Files'\mods -Dlist=C:/O'Brien/'Game Files';'D:\More Mods' -Dname=it's",
        ).unwrap();
        assert_eq!(args, [
            r"-Ddir=C:\My Files\mods", r"-Dlist=C:/O'Brien/Game Files;D:\More Mods", "-Dname=it's",
        ]);
    }

    #[test]
    fn custom_jvm_selectors_are_rejected_on_save_and_launch() {
        for option in ["-jar", "-cp", "-classpath", "--class-path", "--module-path", "-p", "--module", "-m"] {
            for text in [format!("{option}=target"), option.to_owned()] {
                assert!(crate::memory::validate_changed_heap_arguments("", &text).is_err(), "{text}");
                assert!(custom_jvm_arguments(&text).is_err(), "{text}");
            }
        }
        assert!(custom_jvm_arguments("-Dkey=--module=target --add-opens=a/b=c").is_ok());
    }

    #[test]
    fn jvm_templates_reject_game_credentials() {
        for key in ["auth_access_token", "auth_session", "clientid", "auth_xuid", "user_properties"] {
            let variables = HashMap::from([(key.to_owned(), "game-only".to_owned())]);
            let template = format!("-Dproperty=${{{key}}}");
            let metadata = json!({"arguments":{"jvm":[{"value":[template]}]}});
            let result = metadata_jvm_arguments(&metadata, &variables, Path::new("natives"), "");
            assert!(result.unwrap_err().contains("尚未支持的变量"), "{key}");
        }
    }

    #[test]
    fn version_jvm_arguments_cannot_override_the_selected_heap() {
        let parent = json!({"arguments":{"jvm":["-Xmx8192M", "-Dkeep=true"]}});
        let child = json!({"arguments":{"jvm":[
            {"value":["-Xms1G", "-XX:MaxHeapSize=4G", "-XX:InitialHeapSize=2G", "-XX:MinHeapSize=1G"]},
            "${version_name}", "-Dchild=true"
        ]}});
        let metadata = merge_metadata(&parent, &child).unwrap();
        let variables = HashMap::from([("version_name".into(), "-Xmx16G".into())]);
        let args = metadata_jvm_arguments(&metadata, &variables, Path::new("natives"), "").unwrap();
        assert_eq!(args, ["-Dkeep=true", "-Dchild=true"]);
    }

    #[test]
    fn aurora_display_name_only_changes_an_existing_game_version_type() {
        let variables = HashMap::from([
            ("version_name".into(), "Aurora".into()),
            ("version_type".into(), "release".into()),
        ]);
        for (game, expected) in [
            (json!({"arguments":{"game":["--version","${version_name}","--versionType","${version_type}"]}}), Some("Voxelight")),
            (json!({"minecraftArguments":"--version Aurora --versionType snapshot"}), Some("snapshot / Voxelight")),
            (json!({"minecraftArguments":"--version Aurora --versionType Voxelight"}), Some("Voxelight")),
            (json!({"arguments":{"game":["--version","Aurora"]}}), None),
        ] {
            let mut metadata = game;
            metadata["mainClass"] = json!("example.Main");
            let mut args = Vec::new();
            let count = append_version_launch_arguments(
                &crate::models::Config::default(), None, &metadata, &variables, Path::new("natives"),
                "client.jar", None, None, &mut args,
            ).unwrap();
            let actual = &args[count..args.len() - 4];
            assert_eq!(&actual[..3], ["example.Main", "--version", "Aurora"]);
            if let Some(label) = expected {
                assert_eq!(&actual[3..], ["--versionType", label]);
            } else {
                assert_eq!(actual.len(), 3);
            }
        }
    }

    #[test]
    fn modern_extensions_keep_legacy_game_and_jvm_arguments() {
        block_on(async {
            let directory = source_test_directory("legacy-extensions");
            let state = source_test_state(&directory);
            let config = state.snapshot().unwrap().config;
            let parent = json!({
                "mainClass": "example.Main",
                "minecraftArguments": "--username ${auth_player_name} --version 'old game'"
            });
            let variables = HashMap::from([
                ("auth_player_name".into(), "Aurora".into()),
                ("classpath".into(), "client.jar".into()),
                ("natives_directory".into(), "natives".into()),
            ]);
            for (child, jvm, game) in [
                (json!({"arguments":{"jvm":[],"game":[]}}), vec![], vec![]),
                (json!({"arguments":{"jvm":["-Dextra=true"],"game":["--extra"]}}),
                    vec!["-Dextra=true"], vec!["--extra"]),
            ] {
                let metadata = merge_metadata(&parent, &child).unwrap();
                let mut args = Vec::new();
                let count = append_version_launch_arguments(
                    &config, None, &metadata, &variables, Path::new("natives"),
                    "client.jar", None, None, &mut args,
                ).unwrap();
                let mut expected = vec!["-Djava.library.path=natives", "-cp", "client.jar"];
                expected.extend(jvm);
                assert_eq!(&args[..count], expected);
                let mut expected = vec!["example.Main", "--username", "Aurora", "--version", "old game"];
                expected.extend(game);
                assert_eq!(&args[count..args.len() - 4], expected);
            }
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn legacy_game_session_includes_token_and_undashed_uuid() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("legacy-session");
            let state = source_test_state(&directory);
            let config = state.snapshot().unwrap().config;
            let metadata = json!({
                "id": "1.6.4", "mainClass": "net.minecraft.client.main.Main",
                "minecraftArguments": "--username ${auth_player_name} --session ${auth_session}"
            });
            for token in ["online", "0"] {
                let variables = HashMap::from([
                    ("auth_player_name".into(), "Aurora".into()),
                    ("auth_session".into(), legacy_session(token, "00112233-4455-6677-8899-aabbccddeeff")),
                ]);
                let mut args = Vec::new();
                let count = append_version_launch_arguments(
                    &config, None, &metadata, &variables, &directory, "client.jar",
                    None, None, &mut args,
                ).unwrap();
                assert_eq!(&args[count + 1..count + 4], ["--username", "Aurora", "--session"]);
                assert_eq!(args[count + 4], format!("token:{token}:00112233445566778899aabbccddeeff"));
            }
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn template_values_are_inserted_once() {
        let variables = HashMap::from([
            ("game_directory".into(), "Pack ${old} ${other}".into()),
            ("other".into(), "value".into()),
        ]);
        assert_eq!(expand("${game_directory}${other}", &variables).unwrap(), "Pack ${old} ${other}value");
        for template in ["${old}", "${game_directory}${old}", "${other"] {
            assert!(expand(template, &variables).is_err());
        }
    }

    #[test]
    fn legacy_assets_repair_partial_copies_without_replacing_custom_resources() {
        let root = source_test_directory("legacy-assets");
        let game = root.join("instance");
        let virtual_dir = root.join("assets/virtual/legacy");
        let resources = game.join("resources");
        let bytes = b"original";
        let hash = format!("{:x}", Sha1::digest(bytes));
        let source = root.join(format!("assets/objects/{}/{hash}", &hash[..2]));
        let index = root.join("assets/indexes/legacy.json");
        let metadata = json!({"assetIndex":{"id":"legacy"}});
        for dir in [source.parent().unwrap(), index.parent().unwrap(), &virtual_dir, &resources] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(&source, bytes).unwrap();
        fs::write(&index, json!({"virtual":true,"map_to_resources":true,
            "objects":{"sound":{"hash":hash,"size":bytes.len()}}
        }).to_string()).unwrap();
        let asset = virtual_dir.join("sound");
        let resource = resources.join("sound");
        fs::write(&asset, b"damaged!").unwrap();
        fs::write(&resource, b"orig").unwrap();
        fs::hard_link(&resource, root.join("old")).unwrap();
        assert_eq!(materialize_legacy_assets(&metadata, &root, &game).unwrap(), virtual_dir);
        assert_eq!(fs::read(&asset).unwrap(), bytes);
        assert_eq!(fs::read(&resource).unwrap(), bytes);
        assert_eq!(fs::read(root.join("old")).unwrap(), b"orig");
        for custom in ["different", "personal", "mine"] {
            fs::write(&resource, custom).unwrap();
            fs::write(&asset, []).unwrap();
            materialize_legacy_assets(&metadata, &root, &game).unwrap();
            assert_eq!(fs::read(&resource).unwrap(), custom.as_bytes());
            assert_eq!(fs::read(&asset).unwrap(), bytes);
        }
        fs::write(&resource, []).unwrap();
        fs::write(&source, b"changed!").unwrap();
        assert!(materialize_legacy_assets(&metadata, &root, &game).is_err());
        assert!(fs::read(&resource).unwrap().is_empty());
        assert_eq!(fs::read_dir(&resources).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn semicolons_cannot_split_classpath_entries() {
        let directory = source_test_directory("classpath");
        let result = build_classpath(&json!({"libraries":[]}), &directory, "Pack;Old");
        let error = crate::errors::expected(result.unwrap_err());
        assert_eq!(error.code, "launch.classpathSeparator");
        assert!(error.params["path"].as_str().unwrap().ends_with("Pack;Old.jar"));
        assert_eq!(crate::commands::validate_version_folder_name("Pack;Old").unwrap_err(),
            crate::errors::INSTANCE_FOLDER_NAME_INVALID);
    }

    #[test]
    fn quick_play_and_legacy_accept_bracketed_ipv6_with_default_port() {
        let metadata = json!({"arguments":{"game":[{"rules":[{"features":{"is_quick_play_multiplayer":true}}]}]}});
        for endpoint in ["[::1]", "[::1]:25565"] {
            let mut args = Vec::new();
            append_direct_connect(&mut args, &metadata, endpoint).unwrap();
            assert_eq!(args, ["--quickPlayMultiplayer", "[::1]:25565"]);
            args.clear();
            append_direct_connect(&mut args, &json!({}), endpoint).unwrap();
            assert_eq!(args, ["--server", "::1", "--port", "25565"]);
        }
    }

    #[test]
    fn version_only_reservation_applies_matching_instance_guards() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("reservation");
            fs::create_dir_all(directory.join("game")).unwrap();
            let state = source_test_state(&directory);
            state.update(|data| {
                data.instances.push(Instance {
                    id: "version-instance".into(), kind: "version".into(), version_id: "Pack".into(),
                    game_directory: data.config.game_directory.clone(),
                    issue: Some("metadataInvalid".into()), ..Default::default()
                });
                Ok(())
            }).unwrap();
            let task = state.control.reserve_launch("Pack", None).unwrap();
            let blocked = with_launch_preparation(&state, &task, "Pack", None, |_| async { Ok(()) }).await;
            assert_eq!(blocked.unwrap_err(), format!("{}metadataInvalid", crate::errors::INSTANCE_LAUNCH_BLOCKED_PREFIX));
            state.update(|data| { data.instances[0].issue = None; Ok(()) }).unwrap();
            let task = state.control.reserve_launch("Pack", None).unwrap();
            with_launch_preparation(&state, &task, "Pack", None, |_| async { Ok(()) }).await.unwrap();
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    fn stalled_m04_response(
        write_headers_and_prefix: bool,
    ) -> (
        String,
        tokio::sync::oneshot::Receiver<()>,
        std::sync::mpsc::Sender<()>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (seen_request, request) = tokio::sync::oneshot::channel();
        let (release, released) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut request = [0u8; 1024];
            assert!(socket.read(&mut request).unwrap() > 0);
            if write_headers_and_prefix {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\na").unwrap();
            }
            seen_request.send(()).unwrap();
            released.recv_timeout(Duration::from_secs(3)).unwrap();
        });
        (address, request, release, server)
    }

    fn m04_part_exists(path: &Path) -> bool {
        fs::read_dir(path).is_ok_and(|dir| dir.flatten().any(|entry| {
            entry.path().extension().is_some_and(|extension| extension == "part")
        }))
    }

    #[test]
    fn m04_cancellation_interrupts_stalled_headers_and_body() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut observations = Vec::new();
            for (label, partial) in [("headers", false), ("body", true)] {
                let directory = source_test_directory(&format!("m04-{label}"));
                let (address, request, release, server) = stalled_m04_response(partial);
                let client = crate::storage::test_client();
                let fixture = Download {
                    path: directory.join("fixture.jar"),
                    url: "https://piston-data.mojang.com/v1/objects/fixture/client.jar".into(),
                    sha1: format!("{:x}", Sha1::digest(b"abc")),
                    size: Some(3),
                };
                let control = crate::downloads::DownloadControl::default();
                let task = control.begin("install", "fixture", "Fixture").unwrap();
                let resolve = |url: &str| TestServer::resolve(&address, url);
                let download = download_once(&client, &fixture, &fixture.url, DownloadPolicy::Foreground(&control), &resolve);
                tokio::pin!(download);
                let cancellation = async {
                    tokio::time::timeout(Duration::from_secs(2), request).await.unwrap().unwrap();
                    if partial {
                        tokio::time::timeout(Duration::from_secs(2), async {
                            while !m04_part_exists(&directory) {
                                tokio::time::sleep(Duration::from_millis(5)).await;
                            }
                        }).await.unwrap();
                    }
                    control.cancel(&task);
                };
                use futures_util::future::{select, Either};
                match select(download.as_mut(), Box::pin(cancellation)).await {
                    Either::Left((result, _)) => panic!("transfer completed before cancellation: {result:?}"),
                    Either::Right(((), _)) => {}
                };
                let result = tokio::time::timeout(Duration::from_millis(250), &mut download).await;
                let timed_out = result.is_err();
                let promptly_cancelled = result.is_ok_and(|result| result.is_err_and(|error| error.to_string().contains("任务已取消")));
                let part_left = m04_part_exists(&directory);
                eprintln!("M04_STALL {label} promptly_cancelled={promptly_cancelled} part_left={part_left}");
                release.send(()).unwrap();
                server.join().unwrap();
                // Baseline completes when the peer eventually closes; drain it before cleaning.
                if timed_out {
                    let _ = download.await;
                }
                fs::remove_dir_all(directory).unwrap();
                observations.push((label, promptly_cancelled, part_left));
            }
            assert_eq!(observations, [("headers", true, false), ("body", true, false)]);
        });
    }

    #[test]
    fn foreground_manifest_and_sidecar_cancel_before_fallback() {
        block_on(async {
            for request in ["manifest", "sidecar", "java"] {
                let directory = source_test_directory("cancel-metadata");
                let state = source_test_state(&directory);
                let (address, requested, release, server) = stalled_m04_response(request != "manifest");
                let requests = AtomicUsize::new(0);
                let resolve = |url: &str| {
                    requests.fetch_add(1, Ordering::Relaxed);
                    TestServer::resolve(&address, url)
                };
                let id = state.control.begin("install", "fixture", "Fixture").unwrap();
                let fetch = async {
                    if request == "java" {
                        java_runtime_index(&state, "java-runtime-gamma", "auto", &resolve).await.map(|_| ())
                    } else if request == "sidecar" {
                        let library = json!({"name": "org.example:demo:1"});
                        library_download_with_source_resolved(&state, &library, &directory, "auto", &resolve).await.map(|_| ())
                    } else {
                        resolve_metadata_resolved(&state, "fixture", &directory, "auto", &resolve).await.map(|_| ())
                    }
                };
                let cancel = async {
                    requested.await.unwrap();
                    state.control.cancel(&id);
                };
                let result = tokio::time::timeout(Duration::from_secs(1), futures_util::future::join(fetch, cancel)).await;
                release.send(()).unwrap();
                server.join().unwrap();
                assert_eq!(result.unwrap().0.unwrap_err(), crate::downloads::CANCELLED);
                assert_eq!(requests.load(Ordering::Relaxed), 1);
                drop(state);
                fs::remove_dir_all(directory).unwrap();
            }
        });
    }

    #[test]
    fn cancelling_a_stalled_account_check_ends_the_launch_but_lets_the_check_finish() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("account-check");
            let state = source_test_state(&directory);
            let id = state.control.begin("launch", "fixture", "Fixture").unwrap();
            let (started, stalled) = tokio::sync::oneshot::channel();
            let (release, answer) = tokio::sync::oneshot::channel::<()>();
            let (finished, saved) = tokio::sync::oneshot::channel();
            let check = async move {
                started.send(()).unwrap();
                let _ = answer.await;
                // Stands in for a rotated token that must still be saved.
                finished.send(()).unwrap();
                Err::<(), String>("无法验证账号会话，请检查网络或重新登录".into())
            };
            let cancel = async {
                stalled.await.unwrap();
                state.control.cancel(&id);
            };
            let launch = cancellable_account_check(&state.control, |_| check);
            let result = tokio::time::timeout(Duration::from_secs(2), futures_util::future::join(launch, cancel)).await;
            assert_eq!(result.expect("cancel did not end the wait").0.unwrap_err(), crate::downloads::CANCELLED);
            release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(2), saved).await.unwrap().unwrap();
            state.control.finish(&id, Some("cancelled"));
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn m04_cancelling_a_stalled_checked_metadata_fetch_leaves_no_new_profile() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("m04-json");
            let (address, requested, release, server) = stalled_m04_response(false);
            let client = crate::storage::test_client();
            let fixture = Download {
                path: directory.join("metadata.json"),
                url: "https://piston-meta.mojang.com/v1/packages/fixture/metadata.json".into(),
                sha1: format!("{:x}", Sha1::digest(b"{}")),
                size: Some(2),
            };
            let control = crate::downloads::DownloadControl::default();
            let task = control.begin("install", "fixture", "Fixture").unwrap();
            let resolve = |url: &str| TestServer::resolve(&address, url);
            let fetch = ensure_json_download_with_source_and_control_resolved(
                Ok(&client), &fixture, "official", Some(&control), &resolve, |_| Ok(()),
            );
            tokio::pin!(fetch);
            let cancel = async {
                tokio::time::timeout(Duration::from_secs(2), requested).await.unwrap().unwrap();
                control.cancel(&task);
            };
            use futures_util::future::{select, Either};
            match select(fetch.as_mut(), Box::pin(cancel)).await {
                Either::Left((result, _)) => panic!("transfer completed before cancellation: {result:?}"),
                Either::Right(((), _)) => {}
            };
            let result = tokio::time::timeout(Duration::from_millis(500), &mut fetch).await;
            let timed_out = result.is_err();
            let promptly_cancelled = result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")));
            release.send(()).unwrap();
            server.join().unwrap();
            if timed_out {
                let _ = fetch.await;
            }
            let installed = fixture.path.exists();
            eprintln!("M04_JSON promptly_cancelled={promptly_cancelled} installed={installed}");
            assert!(promptly_cancelled);
            assert!(!installed);
        });
    }

    #[test]
    fn m04_fail_fast_drops_its_open_sibling_and_removes_the_part_file() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("m04-sibling");
            let (address, request, release, server) = stalled_m04_response(true);
            let client = crate::storage::test_client();
            let fixture = Download {
                path: directory.join("fixture.jar"),
                url: "https://piston-data.mojang.com/v1/objects/fixture/client.jar".into(),
                sha1: format!("{:x}", Sha1::digest(b"abc")),
                size: Some(3),
            };
            let resolve = |url: &str| TestServer::resolve(&address, url);
            let in_flight = download_once(&client, &fixture, &fixture.url, DownloadPolicy::Uncapped, &resolve);
            let sibling = async {
                tokio::time::timeout(Duration::from_secs(2), request).await.unwrap().unwrap();
                tokio::time::timeout(Duration::from_secs(2), async {
                    while !m04_part_exists(&directory) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                }).await.unwrap();
                Err::<(), TransferError>("synthetic sibling verification failure".into())
            };
            let result = futures_util::future::try_join(in_flight, sibling).await;
            assert_eq!(result.unwrap_err().to_string(), "synthetic sibling verification failure");
            let part_left = m04_part_exists(&directory);
            let installed = fixture.path.exists();
            eprintln!("M04_SIBLING part_left={part_left} installed={installed}");
            release.send(()).unwrap();
            server.join().unwrap();
            fs::remove_dir_all(directory).unwrap();
            assert!(!part_left);
            assert!(!installed);
        });
    }

    #[test]
    fn m07_child_reader_drops_an_oversized_record_without_losing_the_next_line() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut source = Vec::from([b'x'; 64 * 1024 + 19]);
            source.extend_from_slice(b"\r\nfollowing valid line\r\n");
            let mut reader = tokio::io::BufReader::with_capacity(13, source.as_slice());
            let first = next_process_line(&mut reader).await.unwrap().unwrap();
            assert!(first.len() < 256 && !first.contains("xxxxxxxx"));
            assert_eq!(next_process_line(&mut reader).await.unwrap().as_deref(), Some("following valid line"));
            assert_eq!(next_process_line(&mut reader).await.unwrap(), None);
        });
    }

    #[test]
    fn m07_unusable_native_metadata_does_not_create_an_extraction_directory() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let root = fixture.path();
        let natives = root.join("owned-new-run");
        let failure = extract_natives(&serde_json::json!({}), root, &natives);
        let scratch_exists = natives.exists();
        assert!(failure.is_err());
        assert!(!scratch_exists, "aborted native preparation left an extraction directory");
    }

    #[test]
    fn m07_native_extraction_rejects_links_traversal_and_expansion_before_writing() {
        use std::io::Write;
        use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

        for (case, expected) in [
            ("link", "符号链接"),
            ("relative", "越界"),
            ("declared-size", "解压超出大小限制"),
        ] {
            let fixture = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                    .join(uuid::Uuid::new_v4().to_string()),
            ).unwrap();
            let root = fixture.path();
            let payload = root.join("libraries/fixture");
            fs::create_dir_all(&payload).unwrap();
            let mut archive = ZipWriter::new(fs::File::create(payload.join("natives.jar")).unwrap());
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            match case {
                "link" => archive.add_symlink("native.dll", "other-fixture.dll", options).unwrap(),
                "relative" => {
                    archive.start_file("../owned-outside-marker.dll", options).unwrap();
                    archive.write_all(b"fixture").unwrap();
                }
                "declared-size" => {
                    archive.start_file("native.dll", options).unwrap();
                    let block = vec![0; 1024 * 1024];
                    for _ in 0..128 {
                        archive.write_all(&block).unwrap();
                    }
                    archive.write_all(&[0]).unwrap();
                }
                _ => unreachable!(),
            }
            drop(archive.finish().unwrap());
            let metadata = json!({"libraries":[{
                "natives":{"windows":"test-native"},
                "downloads":{"classifiers":{"test-native":{
                    "url":"https://libraries.minecraft.net/fixture/natives.jar",
                    "path":"fixture/natives.jar",
                    "sha1":"1111111111111111111111111111111111111111",
                    "size":1,
                }}}
            }]});
            let natives = root.join("owned-native-destination");
            let error = extract_natives(&metadata, root, &natives).unwrap_err();
            assert!(error.contains(expected), "{case}: {error}");
            assert_eq!(fs::read_dir(&natives).unwrap().count(), 0, "{case}");
            assert!(!root.join("owned-outside-marker.dll").exists(), "{case}");
        }
    }

    /// A game folder with one library to unpack and one that the game unpacks itself.
    fn native_fixture() -> (crate::instances::StagingDirectory, PathBuf, PathBuf, Value) {
        use std::io::Write;
        use zip::{write::SimpleFileOptions, ZipWriter};
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let root = fixture.path().to_owned();
        let libraries = root.join("libraries/fixture");
        fs::create_dir_all(&libraries).unwrap();
        for (jar, entry) in [("old.jar", "native.dll"), ("own.jar", "windows/x64/org/fixture/own.dll")] {
            let mut archive = ZipWriter::new(fs::File::create(libraries.join(jar)).unwrap());
            archive.start_file(entry, SimpleFileOptions::default()).unwrap();
            archive.write_all(b"library").unwrap();
            archive.finish().unwrap();
        }
        let file = |jar: &str| json!({
            "url": format!("https://libraries.minecraft.net/fixture/{jar}"),
            "path": format!("fixture/{jar}"),
            "sha1": "1111111111111111111111111111111111111111",
            "size": 1,
        });
        let metadata = json!({"libraries": [
            {"name": "fixture:old:1", "natives": {"windows": "test"}, "downloads": {"classifiers": {"test": file("old.jar")}}},
            {"name": "fixture:own:1:natives-windows", "downloads": {"artifact": file("own.jar")}},
        ]});
        let game = root.join("versions/game");
        fs::create_dir_all(&game).unwrap();
        (fixture, root, game, metadata)
    }

    #[test]
    fn a_start_uses_the_library_files_of_the_one_before() {
        let (_fixture, root, game, metadata) = native_fixture();
        let start = || crate::process_output::LaunchScratch::create(&game).unwrap();
        let first = {
            let scratch = start();
            let natives = prepare_natives(&metadata, &root, &scratch).unwrap();
            assert_eq!(fs::read(natives.join("native.dll")).unwrap(), b"library");
            // What the game and its mods unpack while they run.
            for name in ["own.dll", "jna123.dll", "jna123.dll.x"] {
                fs::write(natives.join(name), b"unpacked").unwrap();
            }
            fs::create_dir(natives.join("mod")).unwrap();
            fs::write(natives.join("mod/native.dll"), b"unpacked").unwrap();
            natives
        };
        assert!(first.join("own.dll").is_file(), "the folder stays after the game");
        let scratch = start();
        // Nothing may write a library that has not changed: a file that is new to a virus
        // scanner takes longer to load, and LWJGL crashes when a thread ends meanwhile.
        #[cfg(windows)]
        let _loaded = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::File::options().read(true).share_mode(1).open(first.join("native.dll")).unwrap()
        };
        assert_eq!(prepare_natives(&metadata, &root, &scratch).unwrap(), first);
        let mut names: Vec<_> = fs::read_dir(&first).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["native.dll", "own.dll"], "other files go, as they did before");
    }

    #[test]
    fn a_changed_library_file_is_put_right_or_left_for_the_game_that_holds_it() {
        let (_fixture, root, game, metadata) = native_fixture();
        let start = || crate::process_output::LaunchScratch::create(&game).unwrap();
        let running = start();
        let kept = prepare_natives(&metadata, &root, &running).unwrap();
        fs::write(kept.join("native.dll"), b"changed").unwrap();
        fs::write(kept.join("mod.dll"), b"in use by the other game").unwrap();
        let second = start();
        assert_eq!(prepare_natives(&metadata, &root, &second).unwrap(), kept);
        assert_eq!(fs::read(kept.join("native.dll")).unwrap(), b"library");
        assert!(kept.join("mod.dll").is_file(), "another game may need it");
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            fs::write(kept.join("native.dll"), b"changed").unwrap();
            let _loaded = fs::File::options().read(true).share_mode(1).open(kept.join("native.dll")).unwrap();
            let third = start();
            let own = prepare_natives(&metadata, &root, &third).unwrap();
            assert_ne!(own, kept);
            assert_eq!(fs::read(own.join("native.dll")).unwrap(), b"library");
            drop(third);
            assert!(!own.exists(), "a folder of its own goes with the start");
        }
    }

    #[test]
    fn other_libraries_get_a_folder_of_their_own() {
        let (_fixture, root, game, metadata) = native_fixture();
        let prepare = |metadata: &Value| {
            let scratch = crate::process_output::LaunchScratch::create(&game).unwrap();
            prepare_natives(metadata, &root, &scratch).unwrap()
        };
        let first = prepare(&metadata);
        let mut updated = metadata.clone();
        updated["libraries"][1]["name"] = json!("fixture:own:2:natives-windows");
        let second = prepare(&updated);
        assert_ne!(first, second);
        // Two versions can share one game folder and take turns.
        assert!(first.join("native.dll").is_file());
        let custom = first.with_file_name("natives-custom");
        fs::create_dir(&custom).unwrap();
        for folder in [&first, &custom] {
            crate::instances::age_directory(folder, std::time::Duration::from_secs(31 * 24 * 60 * 60));
        }
        prepare(&updated);
        assert!(!first.exists(), "unused for a month");
        assert!(custom.is_dir() && second.is_dir());
    }

    #[test]
    fn m08_scan_rejects_oversized_version_profile_before_parsing_it() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let root = fixture.path();
        let profile = root.join("versions/test-release");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("test-release.jar"), []).unwrap();
        let json = profile.join("test-release.json");
        let mut bytes = br#"{"id":"test-release","mainClass":"net.minecraft.client.main.Main"}"#.to_vec();
        bytes.resize(8 * 1024 * 1024 + 1, b' ');
        std::fs::write(&json, &bytes).unwrap();
        let versions = scan_versions(&Config { game_directory: root.to_string_lossy().into_owned(), ..Config::default() });
        assert_eq!(versions.len(), 1);
        assert!(!versions[0].launchable);
        assert!(versions[0].reason.as_deref().unwrap().contains("8 MiB"));
    }


    struct TestServer {
        address: String,
        requests: Arc<std::sync::Mutex<Vec<String>>>,
        stop: Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl TestServer {
        fn new(routes: &[(&str, u16, &[u8])]) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap().to_string();
            listener.set_nonblocking(true).unwrap();
            let routes = Arc::new(std::sync::Mutex::new(
                routes
                    .iter()
                    .map(|(path, status, body)| ((*path).to_owned(), (*status, body.to_vec())))
                    .collect::<HashMap<_, _>>(),
            ));
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let thread = {
                let routes = routes.clone();
                let requests = requests.clone();
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((mut stream, _)) => {
                                stream.set_nonblocking(false).unwrap();
                                stream
                                    .set_read_timeout(Some(Duration::from_secs(2)))
                                    .unwrap();
                                let mut request = Vec::new();
                                let mut buffer = [0u8; 2048];
                                while request.len() < 16 * 1024
                                    && !request.windows(4).any(|bytes| bytes == b"\r\n\r\n")
                                {
                                    match std::io::Read::read(&mut stream, &mut buffer) {
                                        Ok(0) | Err(_) => break,
                                        Ok(count) => request.extend_from_slice(&buffer[..count]),
                                    }
                                }
                                let request = String::from_utf8_lossy(&request);
                                let target = request
                                    .lines()
                                    .next()
                                    .and_then(|line| line.split_whitespace().nth(1))
                                    .unwrap_or("/")
                                    .to_owned();
                                requests.lock().unwrap().push(target.clone());
                                let (status, body) = routes
                                    .lock()
                                    .unwrap()
                                    .get(&target)
                                    .cloned()
                                    .unwrap_or((404, b"not found".to_vec()));
                                let reason = if status == 200 { "OK" } else { "Error" };
                                let location = if status == 302 {
                                    format!("Location: {}\r\n", std::str::from_utf8(&body).unwrap())
                                } else {
                                    String::new()
                                };
                                let header = format!(
                                    "HTTP/1.1 {status} {reason}\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                std::io::Write::write_all(&mut stream, header.as_bytes()).unwrap();
                                std::io::Write::write_all(&mut stream, &body).unwrap();
                                std::io::Write::flush(&mut stream).unwrap();
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(2));
                            }
                            Err(_) => break,
                        }
                    }
                })
            };
            Self {
                address,
                requests,
                stop,
                thread: Some(thread),
            }
        }

        fn resolve(address: &str, url: &str) -> String {
            let parsed = reqwest::Url::parse(url).unwrap();
            let query = parsed
                .query()
                .map(|query| format!("?{query}"))
                .unwrap_or_default();
            format!(
                "http://{address}/{}{}{query}",
                parsed.host_str().unwrap(),
                parsed.path()
            )
        }

        fn resolver(&self) -> impl Fn(&str) -> String + '_ {
            |url| Self::resolve(&self.address, url)
        }

        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                thread.join().unwrap();
            }
        }
    }

    fn source_test_state(directory: &Path) -> LauncherState {
        fs::create_dir_all(directory).unwrap();
        LauncherState::test_fixture(
            directory.to_path_buf(),
            Persisted {
                config: Config {
                    game_directory: directory.join("game").to_string_lossy().into_owned(),
                    ..Config::default()
                },
                ..Persisted::default()
            },
            reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap(),
        )
    }

    fn source_test_directory(label: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("{label}-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn c7_default_jvm_options_match_the_pre_c7_baseline() {
        let config = Config::default();
        assert_eq!(config.game_proxy_mode, "system");
        let proxy = launch_proxy_args(&config, None, &[]).unwrap();
        assert_eq!(proxy, ["-Djava.net.useSystemProxies=true"]);
        let off = Config { game_proxy_mode: "off".into(), ..Config::default() };
        let off_proxy = launch_proxy_args(&off, None, &[]).unwrap();
        assert!(off_proxy.is_empty(), "explicit off adds no proxy flags: {off_proxy:?}");
        let memory = vec!["-Xmx4096M".to_string(), "-Xms1024M".to_string()];
        let options = launcher_jvm_options(memory, off_proxy, &[], || Ok("T:\\tmp".into())).unwrap();
        assert_eq!(options, ["-Xmx4096M", "-Xms1024M", "-Dfile.encoding=UTF-8", "-Djava.io.tmpdir=T:\\tmp"]);
        assert_eq!(
            jvm_response_file(&options),
            "\"-Xmx4096M\"\n\"-Xms1024M\"\n\"-Dfile.encoding=UTF-8\"\n\"-Djava.io.tmpdir=T:\\\\tmp\""
        );
        assert_eq!(jvm_response_file(&["say \"hi\"".into()]), "\"say \\\"hi\\\"\"");
    }

    #[test]
    fn c7_instance_launcher_proxy_mode_reaches_the_response_file() {
        let config = Config {
            proxy_mode: "custom".into(),
            proxy_scheme: "http".into(),
            proxy_host: "proxy.example.invalid".into(),
            proxy_port: 8080,
            game_proxy_mode: "off".into(),
            ..Config::default()
        };
        let launcher = Instance { game_proxy_mode: Some("launcher".into()), ..Instance::default() };
        let expected = crate::network::Settings::from_config(&config).unwrap().installer_args().unwrap();
        assert!(!expected.is_empty());
        assert!(launch_proxy_args(&config, None, &[]).unwrap().is_empty(), "global off stays off");
        let proxy = launch_proxy_args(&config, Some(&launcher), &[]).unwrap();
        assert_eq!(proxy, expected, "the instance mode wins over the global one");
        let custom = vec!["-Dhttp.proxyHost=mine.invalid".to_string()];
        assert!(
            launch_proxy_args(&config, Some(&launcher), &custom).unwrap().is_empty(),
            "a user's own proxy option keeps precedence"
        );
        let options = launcher_jvm_options(vec![], proxy, &["-Dcustom=1".into()], || Ok("T".into())).unwrap();
        let text = jvm_response_file(&options);
        for flag in &expected {
            assert!(text.contains(&format!("\"{flag}\"")), "{flag} reaches the response file");
        }
        assert!(text.find("-Dfile.encoding").unwrap() < text.find(&expected[0]).unwrap());
        assert!(text.find(&expected[expected.len() - 1]).unwrap() < text.find("-Dcustom=1").unwrap());
        assert!(!text.to_ascii_lowercase().contains("password") && !text.contains('@'));
        let https = Config { proxy_scheme: "https".into(), ..config.clone() };
        assert_eq!(
            launch_proxy_args(&https, Some(&launcher), &[]),
            Err(crate::network::Error::TlsInheritance.code().to_owned())
        );
    }

    #[test]
    fn c7_launch_uses_the_extracted_jvm_option_builders() {
        let source = crate::storage::executable_source(include_str!("minecraft.rs"));
        let (_, launch) = source.split_once("async fn launch_prepared(").unwrap();
        let (launch, _) = launch.split_once("\n}").unwrap();
        assert!(launch.contains("let managed_proxy_args = launch_proxy_args(&config, instance, &custom)?;"));
        assert!(launch.contains("let mut arguments = launcher_jvm_options(memory, managed_proxy_args, &custom,"));
        assert!(launch.contains("jvm_response_file(&arguments[..jvm_argument_count])"));
        assert!(!launch.contains("-Dfile.encoding"), "the options are built in one place");
    }

    #[test]
    fn launch_progress_emits_java_before_complete_and_standalone_install_keeps_complete() {
        block_on(async {
            let directory = source_test_directory("launch-java-stage-order");
            let state = source_test_state(&directory.join("data"));
            let config = state.snapshot().unwrap().config;
            let sha1 = |bytes: &[u8]| format!("{:x}", Sha1::digest(bytes));
            let client = b"client".as_slice();
            let profile = serde_json::to_vec(&json!({
                "id": "fixture",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "majorVersion": 999, "component": "java-runtime-fixture" },
                "downloads": { "client": {
                    "url": "https://piston-data.mojang.com/v1/objects/client/fixture.jar",
                    "sha1": sha1(client),
                    "size": client.len(),
                }},
                "libraries": []
            }))
            .unwrap();
            let manifest = manifest_fixture(vec![json!({
                "id": "fixture",
                "url": "https://piston-meta.mojang.com/v1/packages/fixture.json",
                "sha1": sha1(&profile),
            })]);
            let runtime_manifest = br#"{"files":{}}"#;
            let runtime_index = serde_json::to_vec(&json!({
                "windows-x64": { "java-runtime-fixture": [{
                    "version": { "name": "999.0.1" },
                    "manifest": {
                        "url": "https://piston-meta.mojang.com/runtime/fixture.json",
                        "sha1": sha1(runtime_manifest),
                    }
                }]}
            }))
            .unwrap();
            let runtime_index_path = format!(
                "/piston-meta.mojang.com{}",
                reqwest::Url::parse(JAVA_RUNTIME_INDEX).unwrap().path()
            );
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/fixture.json", 200, &profile),
                ("/piston-data.mojang.com/v1/objects/client/fixture.jar", 200, client),
                (&runtime_index_path, 200, &runtime_index),
                ("/piston-meta.mojang.com/runtime/fixture.json", 200, runtime_manifest),
            ]);
            let task = state.control.begin("launch", "fixture", "Fixture").unwrap();
            let error = prepare_launch_install_and_java(
                &state,
                None,
                "fixture",
                &config,
                None,
                &server.resolver(),
            )
            .await
            .unwrap_err();
            assert!(error.contains("java -version"), "{error}");
            let stages = state.control.take_progress_stages();
            assert_eq!(stages.first().map(String::as_str), Some("metadata"), "{stages:?}");
            let download = stages
                .iter()
                .position(|stage| stage == "download")
                .expect("the install reports its download stage");
            let java = stages
                .iter()
                .position(|stage| stage == "java-runtime")
                .expect("the Java download reports its stage");
            let check = stages
                .iter()
                .position(|stage| stage == "java-check")
                .expect("the Java check must precede a possible runtime download");
            assert!(download < check && check < java, "{stages:?}");
            assert!(
                !stages.iter().any(|stage| stage == "complete"),
                "a launch must not emit complete before Java is ready: {stages:?}"
            );
            state.control.finish(&task, Some("test"));

            // A standalone version install keeps its own complete event.
            let task = state.control.begin("install", "fixture", "Fixture").unwrap();
            install_with_effective_source_resolved_inner(
                &state,
                None,
                "fixture",
                &config,
                "official",
                &server.resolver(),
                true,
            )
            .await
            .unwrap();
            let stages = state.control.take_progress_stages();
            assert!(!stages.iter().any(|stage| stage == "java-check" || stage == "account-check"));
            let complete = stages
                .iter()
                .position(|stage| stage == "complete")
                .expect("a standalone install emits complete");
            assert!(
                stages.iter().position(|stage| stage == "download").unwrap() < complete,
                "{stages:?}"
            );
            state.control.finish(&task, None);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn c2_installs_refuse_while_a_game_from_the_same_root_runs() {
        let directory = source_test_directory("c2-install-root");
        let other = directory.join("other-root");
        fs::create_dir_all(&other).unwrap();
        let state = source_test_state(&directory);
        let config = state.snapshot().unwrap().config;
        let root = PathBuf::from(&config.game_directory);
        fs::create_dir_all(&root).unwrap();
        // An instance game from before this field existed has no library root.
        state.games.fixture_running_directory(&root.join("instances/a"), None);
        let before = require_install_root_stopped(&state, &config);
        #[cfg(windows)]
        let alias = PathBuf::from(root.to_string_lossy().to_uppercase());
        #[cfg(not(windows))]
        let alias = root.join(".");
        state.games.fixture_running_root(&alias);
        let during = require_install_root_stopped(&state, &config);
        let mut elsewhere = config.clone();
        elsewhere.game_directory = other.to_string_lossy().into_owned();
        let other_root = require_install_root_stopped(&state, &elsewhere);
        drop(state);
        fs::remove_dir_all(&directory).unwrap();
        assert!(before.is_ok(), "{before:?}");
        assert_eq!(during, Err(crate::errors::INSTALL_GAME_RUNNING.into()));
        assert!(other_root.is_ok(), "another root has its own libraries");
    }

    #[test]
    fn c2_every_install_entry_checks_the_root_but_launch_does_not() {
        let source = crate::storage::executable_source(include_str!("minecraft.rs"));
        let body = |name: &str| {
            let (_, rest) = source.split_once(name).unwrap();
            rest.split_once("\n}").unwrap().0.to_owned()
        };
        let install = body("pub async fn install(\n");
        let checked = install.find("require_install_root_stopped(state, &config)?;").unwrap();
        assert!(checked < install.find("install_with_config(").unwrap());
        let launch = body("async fn launch_prepared(");
        assert!(!launch.contains("require_install_root_stopped"), "a second instance may still launch");
        let (_, record) = launch.split_once("let (game, mut child) = crate::processes::record_game(").unwrap();
        let (inputs, after) = record.split_once(").await").unwrap();
        assert!(inputs.contains("&game_dir, &root,"), "launch records its library root");
        assert!(after.contains("crate::processes::register(&app, &state, game, owner);"),
            "the registry uses the same game record");
        let loaders = crate::storage::executable_source(include_str!("loaders.rs"));
        // Every loader install (interactive, retried, and the inner one other
        // installs call) goes through install_loader_resolving.
        let (_, inner) = loaders.split_once("pub async fn install_loader_inner(").unwrap();
        let (inner, _) = inner.split_once("\n}").unwrap();
        assert!(inner.contains("Box::pin(install_loader_resolving(state, app, loader, game_version, loader_version, &|_| {})).await"));
        let (_, loader) = loaders.split_once("async fn install_loader_resolving(").unwrap();
        let (loader, _) = loader.split_once("\n}").unwrap();
        let checked = loader.find("minecraft::require_install_root_stopped(state, &state.snapshot()?.config)?;").unwrap();
        assert!(loader.find("resolved(&version);").unwrap() < checked, "the resolved version is recorded before anything is installed");
        assert!(checked < loader.find("minecraft::install(state, app, game_version)").unwrap());
        assert!(checked < loader.find("lightweight_loader(").unwrap());
    }

    fn manifest_fixture(mut versions: Vec<Value>) -> Vec<u8> {
        for version in &mut versions {
            if version.get("type").is_none() {
                version["type"] = json!("release");
            }
        }
        let latest = versions.first().and_then(|v| v["id"].as_str()).unwrap_or("source-test");
        serde_json::to_vec(&json!({
            "latest": {"release": latest, "snapshot": latest},
            "versions": versions,
        }))
        .unwrap()
    }

    #[test]
    fn inherited_repair_respects_a_parked_parent() {
        block_on(async {
            let dir = source_test_directory("parked-parent");
            let state = source_test_state(&dir);
            let root = dir.join("game");
            let parent = root.join("versions/source-test");
            let loader = root.join("versions/loader-test");
            fs::create_dir_all(&loader).unwrap();
            fs::write(loader.join("loader-test.json"), br#"{"id":"loader-test","inheritsFrom":"source-test"}"#).unwrap();
            let profile = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let manifest = manifest_fixture(vec![json!({
                "id":"source-test", "url":"https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1":format!("{:x}", Sha1::digest(profile))
            })]);
            cache_manifest(&state, &manifest, false).await;
            cache_verified_profile(&state, "source-test", profile).await.unwrap();
            let folder = dir.join("instance-backups/base");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("restore-in-progress.json"), json!({
                "token":uuid::Uuid::new_v4(), "before":{"gameDirectory":parent},
                "after":{"gameDirectory":parent}, "selected":{"id":uuid::Uuid::new_v4(),"manifestSha256":"test"}
            }).to_string()).unwrap();
            let result = resolve_metadata_resolved(&state, "loader-test", &root, "official", &|_| panic!()).await;
            assert!(!parent.exists());
            assert_eq!(result.unwrap_err(), crate::errors::RESTORE_PENDING);
            drop(state);
            fs::remove_dir_all(dir).unwrap();
        });
    }

    #[test]
    fn damaged_official_profile_is_quarantined_and_refetched_through_its_inheriting_loader() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("damaged-vanilla-profile");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
            let damaged = &canonical[..canonical.len() - 6];
            let vanilla = root.join("versions/source-test/source-test.json");
            fs::create_dir_all(vanilla.parent().unwrap()).unwrap();
            fs::write(&vanilla, damaged).unwrap();
            let loader = root.join("versions/loader-test/loader-test.json");
            fs::create_dir_all(loader.parent().unwrap()).unwrap();
            let loader_bytes = br#"{"id":"loader-test","inheritsFrom":"source-test","mainClass":"net.fabricmc.loader.Main","libraries":[]}"#;
            fs::write(&loader, loader_bytes).unwrap();
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(canonical)),
            })]);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
            ]);
            let resolver = server.resolver();
            let result = resolve_metadata_resolved(&state, "loader-test", &root, "official", &resolver).await.unwrap();
            assert_eq!(result["id"], "loader-test");
            assert_eq!(result["_launcherClientId"], "source-test");
            assert_eq!(fs::read(&loader).unwrap(), loader_bytes);
            assert_eq!(fs::read(&vanilla).unwrap(), canonical);
            for _ in 0..2 {
                let backups: Vec<_> = fs::read_dir(vanilla.parent().unwrap()).unwrap().map(|entry| entry.unwrap().path())
                    .filter(|path| path.file_name().unwrap().to_string_lossy().starts_with("source-test.json.corrupt-"))
                    .collect();
                assert_eq!(backups.len(), 1);
                assert_eq!(fs::read(backups[0].join("original.json")).unwrap(), damaged);
                assert!(resolve_metadata_resolved(&state, "loader-test", &root, "official", &resolver).await.is_ok());
            }
            assert_eq!(server.requests().len(), 2, "subsequent repairs use verified local bytes");
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn an_owned_profile_at_an_official_id_is_verified_not_trusted() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("owned-official-profile");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
            // What an earlier loader switch on the official folder wrote over
            // Mojang's profile, with its hash recorded as Voxelight's own.
            let rewritten = br#"{"id":"source-test","inheritsFrom":"source-test","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}]}"#;
            let official = root.join("versions/source-test/source-test.json");
            fs::create_dir_all(official.parent().unwrap()).unwrap();
            fs::write(&official, rewritten).unwrap();
            crate::instances::remember_owned_profile(&state, &official, rewritten).unwrap();
            let named = root.join("versions/Survival/Survival.json");
            fs::create_dir_all(named.parent().unwrap()).unwrap();
            let named_bytes = br#"{"id":"Survival","inheritsFrom":"source-test"}"#;
            fs::write(&named, named_bytes).unwrap();
            crate::instances::remember_owned_profile(&state, &named, named_bytes).unwrap();
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(canonical)),
            })]);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
            ]);
            let resolver = server.resolver();
            let result = resolve_metadata_resolved(&state, "Survival", &root, "official", &resolver).await.unwrap();
            assert_eq!(result["id"], "Survival");
            assert_eq!(result["mainClass"], "net.minecraft.client.main.Main", "the official metadata is used");
            assert_eq!(result["_launcherClientId"], "source-test");
            assert_eq!(result["arguments"]["game"], json!(["--demo"]));
            // A second resolve reads the now cached manifest, still without
            // trusting the recorded hash.
            let again = resolve_metadata_resolved(&state, "source-test", &root, "official", &resolver).await.unwrap();
            assert_eq!(again["mainClass"], "net.minecraft.client.main.Main");
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    fn assert_manifest_listed_damage_is_quarantined(damaged: &[u8]) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("verification-damaged-profile");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let path = root.join("versions/source-test/source-test.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, damaged).unwrap();
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(canonical)),
            })]);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
            ]);
            let resolver = server.resolver();
            let result = official_metadata_with_resolver(&state, "source-test", &root, "official", &resolver).await;
            let installed = fs::read(&path).unwrap();
            let originals: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().filter_map(|entry| {
                let entry = entry.unwrap();
                entry.file_name().to_string_lossy().starts_with("source-test.json.corrupt-")
                    .then(|| fs::read(entry.path().join("original.json")).unwrap())
            }).collect();
            let requests = server.requests().len();
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
            assert_eq!(result.unwrap()["id"], "source-test");
            assert_eq!(installed, canonical);
            assert_eq!(originals.as_slice(), [damaged]);
            assert_eq!(requests, 2);
        });
    }

    #[test]
    fn h07_manifest_listed_empty_profile_is_quarantined() {
        assert_manifest_listed_damage_is_quarantined(b"");
    }

    #[test]
    fn h07_manifest_listed_nul_filled_profile_is_quarantined() {
        assert_manifest_listed_damage_is_quarantined(&[0; 4096]);
    }

    #[test]
    fn h07_manifest_listed_non_json_profile_is_quarantined() {
        assert_manifest_listed_damage_is_quarantined(b"unparseable bytes");
    }

    #[test]
    fn h07_manifest_listed_short_truncated_profile_is_quarantined() {
        assert_manifest_listed_damage_is_quarantined(br#"{"id":"source-test","mainClass":"net"#);
    }

    #[test]
    fn official_lookup_keeps_valid_custom_profiles_at_official_id() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("preserve-custom-profile");
            let root = directory.join("game");
            let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(canonical)),
            })]);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, canonical),
            ]);
            let resolver = server.resolver();
            let path = root.join("versions/source-test/source-test.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let deep_valid = format!("{}0{}", "[".repeat(140), "]".repeat(140));
            for (index, custom) in [
                &br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[],"arguments":{"game":["--custom"]}}"#[..],
                &b"null"[..],
                &b"1e1024"[..],
                deep_valid.as_bytes(),
            ]
            .into_iter()
            .enumerate()
            {
                let state = source_test_state(&directory.join(format!("data-{index}")));
                fs::write(&path, custom).unwrap();
                let resolved = official_metadata_with_resolver(&state, "source-test", &root, "official", &resolver).await.unwrap();
                assert_eq!(resolved["arguments"]["game"], json!(["--demo"]));
                assert_eq!(fs::read(&path).unwrap(), custom);
                assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
                assert_eq!(
                    fs::read(verified_profile_path(&state.data_dir, "source-test").unwrap()).unwrap(),
                    canonical
                );
            }
            drop(resolver);
            drop(server);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    /// A version folder as PCL writes it: the vanilla version and the loader
    /// merged into one profile under a free name, without `inheritsFrom`.
    struct MergedFixture {
        directory: PathBuf,
        root: PathBuf,
        state: LauncherState,
        server: TestServer,
        official: Vec<u8>,
    }

    const MERGED_ID: &str = "1.20.4Fa";

    fn merged_fixture(label: &str, change: impl FnOnce(&mut Value)) -> MergedFixture {
        let directory = source_test_directory(label);
        let root = directory.join("game");
        fs::create_dir_all(&root).unwrap();
        let state = LauncherState::test_fixture(
            directory.join("data"),
            Persisted {
                config: Config {
                    game_directory: root.to_string_lossy().into_owned(),
                    download_source: "official".into(),
                    ..Config::default()
                },
                ..Persisted::default()
            },
            reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap(),
        );
        let client = b"official-1.20.4-client-jar";
        let library = |name: &str, host: &str| {
            let path = maven_path(name).unwrap();
            json!({ "name": name, "downloads": { "artifact": {
                "path": path, "url": format!("https://{host}/{path}"),
                "sha1": format!("{:x}", Sha1::digest(name.as_bytes())), "size": name.len(),
            }}})
        };
        let official = json!({
            "id": "1.20.4", "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "component": "java-runtime-gamma", "majorVersion": 17 },
            "downloads": { "client": {
                "url": "https://piston-data.mojang.com/v1/objects/client/1.20.4.jar",
                "sha1": format!("{:x}", Sha1::digest(client)), "size": client.len(),
            }},
            "libraries": [library("org.ow2.asm:asm:9.6", "libraries.minecraft.net")],
            "arguments": {
                "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
                "game": ["--username", "${auth_player_name}", "--version", "${version_name}"]
            }
        });
        let mut merged = official.clone();
        merged["id"] = json!(MERGED_ID);
        merged["clientVersion"] = json!("1.20.4");
        merged["mainClass"] = json!("net.fabricmc.loader.impl.launch.knot.KnotClient");
        // Not what Mojang publishes: the client must come from the official profile.
        merged["downloads"]["client"]["url"] = json!("https://piston-data.mojang.com/v1/objects/changed/client.jar");
        merged["downloads"]["client"]["sha1"] = json!("0".repeat(40));
        merged["libraries"] = json!([
            library("org.ow2.asm:asm:9.6", "libraries.minecraft.net"),
            library("org.ow2.asm:asm:9.10.1", "maven.fabricmc.net"),
            library("net.fabricmc:fabric-loader:0.19.3", "maven.fabricmc.net"),
            library("net.fabricmc:fabric-loader:0.19.3", "maven.fabricmc.net"),
        ]);
        change(&mut merged);
        let folder = root.join(format!("versions/{MERGED_ID}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("{MERGED_ID}.json")), serde_json::to_vec_pretty(&merged).unwrap()).unwrap();
        fs::write(folder.join(format!("{MERGED_ID}.jar")), client).unwrap();
        for name in ["org.ow2.asm:asm:9.6", "org.ow2.asm:asm:9.10.1", "net.fabricmc:fabric-loader:0.19.3"] {
            let path = root.join("libraries").join(maven_path(name).unwrap());
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name.as_bytes()).unwrap();
        }
        let official = serde_json::to_vec(&official).unwrap();
        let manifest = manifest_fixture(vec![json!({
            "id": "1.20.4", "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json",
            "sha1": format!("{:x}", Sha1::digest(&official)),
        })]);
        let server = TestServer::new(&[
            ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
            ("/piston-meta.mojang.com/v1/packages/1.20.4.json", 200, &official),
        ]);
        MergedFixture { directory, root, state, server, official }
    }

    impl MergedFixture {
        fn scan(&self) -> InstalledVersion {
            let mut found = scan_versions_with_data_dir(
                &self.state.snapshot().unwrap().config,
                Some(&self.state.data_dir),
            );
            assert_eq!(found.len(), 1, "no other version folder appears");
            found.remove(0)
        }

        async fn prepare(&self) -> Result<Value, String> {
            let config = self.state.snapshot().unwrap().config;
            install_with_effective_source_resolved(
                &self.state, None, MERGED_ID, &config, "official", &self.server.resolver(),
            )
            .await
            .map(|(_, metadata)| metadata)
        }

        fn finish(self) {
            let Self { directory, state, server, .. } = self;
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn a_merged_pcl_version_is_launchable_and_is_not_blocked() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = merged_fixture("merged-scan", |_| {});
            let scanned = fixture.scan();
            assert_eq!(scanned.reason, None);
            assert!(scanned.installed && scanned.launchable);
            assert_eq!(scanned.java_major, Some(17));
            crate::instances::sync_version_instances(&fixture.state).unwrap();
            let instance = fixture.state.snapshot().unwrap().instances[0].clone();
            assert_eq!(instance.issue, None);
            assert_eq!(instance.loader, "fabric");
            let task = fixture.state.control.reserve_launch(MERGED_ID, Some(instance.id.clone())).unwrap();
            with_launch_preparation(&fixture.state, &task, MERGED_ID, Some(&instance.id), |_| async { Ok(()) })
                .await
                .unwrap();
            fixture.finish();
        });
    }

    #[test]
    fn a_merged_pcl_version_prepares_once_with_the_official_client_and_its_own_loader() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = merged_fixture("merged-prepare", |_| {});
            let profile = fixture.root.join(format!("versions/{MERGED_ID}/{MERGED_ID}.json"));
            let before = fs::read(&profile).unwrap();
            let metadata = fixture.prepare().await.unwrap();

            assert_eq!(metadata["mainClass"], "net.fabricmc.loader.impl.launch.knot.KnotClient");
            assert_eq!(metadata["_launcherBaseId"], "1.20.4");
            let official: Value = serde_json::from_slice(&fixture.official).unwrap();
            assert_eq!(metadata["downloads"], official["downloads"], "the client is the one Mojang publishes");
            assert_eq!(
                metadata["arguments"]["game"],
                json!(["--username", "${auth_player_name}", "--version", "${version_name}"]),
                "a merged profile already holds every argument once"
            );

            let classpath = build_classpath(&metadata, &fixture.root, MERGED_ID).unwrap();
            let names: Vec<_> = classpath.split(';').map(|path| path.rsplit('\\').next().unwrap()).collect();
            assert_eq!(names, ["asm-9.10.1.jar", "fabric-loader-0.19.3.jar", "1.20.4Fa.jar"]);

            // Another launcher's folder stays as it was: no extra vanilla
            // version beside it, and the profile itself is untouched.
            assert_eq!(fs::read(&profile).unwrap(), before);
            let versions: Vec<_> = fs::read_dir(fixture.root.join("versions")).unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(versions, [MERGED_ID]);

            // The verified official profile is kept, so the next start needs no network.
            let requests = fixture.server.requests().len();
            fixture.prepare().await.unwrap();
            assert_eq!(fixture.server.requests().len(), requests);
            fixture.finish();
        });
    }

    #[test]
    fn a_merged_version_names_the_minecraft_version_it_contains() {
        for (label, change) in [
            ("pcl", (|_: &mut Value| {}) as fn(&mut Value)),
            ("hmcl", |profile| {
                let object = profile.as_object_mut().unwrap();
                object.remove("clientVersion");
                object.insert("jar".into(), json!(MERGED_ID));
                object.insert("patches".into(), json!([
                    { "id": "game", "version": "1.20.4" }, { "id": "fabric", "version": "0.19.3" }
                ]));
            }),
            ("forge", |profile| {
                profile.as_object_mut().unwrap().remove("clientVersion");
                profile["arguments"]["game"].as_array_mut().unwrap()
                    .extend([json!("--fml.mcVersion"), json!("1.20.4")]);
            }),
            ("fabric", |profile| {
                profile.as_object_mut().unwrap().remove("clientVersion");
                profile["libraries"].as_array_mut().unwrap()
                    .push(json!({ "name": "net.fabricmc:intermediary:1.20.4" }));
            }),
        ] {
            let fixture = merged_fixture(&format!("merged-names-{label}"), change);
            assert!(fixture.scan().launchable, "{label}");
            assert_eq!(
                crate::resources::context_for_version(&fixture.root, MERGED_ID).unwrap(),
                ("1.20.4".to_owned(), Some("fabric".to_owned())),
                "{label}"
            );
            fixture.finish();
        }
    }

    #[test]
    fn a_complete_version_without_a_recorded_version_is_named_by_its_client() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for (label, main_class) in [
                ("loader", "net.fabricmc.loader.impl.launch.knot.KnotClient"),
                // A vanilla version that was only renamed.
                ("vanilla", "net.minecraft.client.main.Main"),
            ] {
                let fixture = merged_fixture(&format!("merged-client-{label}"), |profile| {
                    profile.as_object_mut().unwrap().remove("clientVersion");
                    profile["mainClass"] = json!(main_class);
                });
                let mut zip = zip::ZipWriter::new(
                    fs::File::create(fixture.root.join(format!("versions/{MERGED_ID}/{MERGED_ID}.jar"))).unwrap(),
                );
                zip.start_file("version.json", zip::write::SimpleFileOptions::default()).unwrap();
                std::io::Write::write_all(&mut zip, br#"{"id":"1.20.4","name":"1.20.4"}"#).unwrap();
                zip.finish().unwrap();
                assert!(fixture.scan().launchable, "{label}");
                assert_eq!(
                    crate::resources::context_for_version(&fixture.root, MERGED_ID).unwrap().0, "1.20.4",
                    "{label}: content is matched with the version the client names"
                );
                // This JAR is not Mojang's, so the preparation goes on to fetch
                // the official client, which this test does not serve.
                assert!(fixture.prepare().await.is_err(), "{label}");
                assert!(
                    fixture.server.requests().iter().any(|request| request.contains("objects/client/1.20.4.jar")),
                    "{label}: {:?}", fixture.server.requests()
                );
                fixture.finish();
            }
        });
    }

    #[test]
    fn a_merged_version_kept_only_as_patches_prepares() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = merged_fixture("merged-patches", |profile| {
                let mut game = profile.clone();
                let object = game.as_object_mut().unwrap();
                object.remove("clientVersion");
                object.insert("id".into(), json!("game"));
                object.insert("version".into(), json!("1.20.4"));
                *profile = json!({ "id": MERGED_ID, "jar": MERGED_ID, "root": true, "patches": [game] });
            });
            assert!(fixture.scan().launchable);
            assert_eq!(
                crate::resources::context_for_version(&fixture.root, MERGED_ID).unwrap(),
                ("1.20.4".to_owned(), Some("fabric".to_owned()))
            );
            let metadata = fixture.prepare().await.unwrap();
            assert_eq!(metadata["mainClass"], "net.fabricmc.loader.impl.launch.knot.KnotClient");
            assert_eq!(metadata["_launcherBaseId"], "1.20.4");
            fixture.finish();
        });
    }

    #[test]
    fn a_copied_complete_profile_uses_its_sources_verified_client() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let holder = crate::instances::StagingDirectory::create(source_test_directory("copied-base")).unwrap();
            let state = Arc::new(source_test_state(holder.path()));
            let root = holder.path().join("game");
            let official = serde_json::to_vec(&json!({
                "id": "1.20.4", "mainClass": "net.minecraft.client.main.Main", "libraries": [],
                "downloads": { "client": { "url": "https://piston-data.mojang.com/client.jar",
                    "sha1": format!("{:x}", Sha1::digest(b"official")) } }
            })).unwrap();
            fs::create_dir_all(root.join("versions/1.20.4")).unwrap();
            fs::write(root.join("versions/1.20.4/1.20.4.json"), &official).unwrap();
            cache_manifest(&state, &manifest_fixture(vec![json!({
                "id": "1.20.4", "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json",
                "sha1": format!("{:x}", Sha1::digest(&official))
            })]), false).await;
            let folder = root.join("versions/Custom");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("Custom.jar"), b"official").unwrap();
            fs::write(folder.join("Custom.json"), json!({
                "id": "Custom", "clientVersion": "1.20.4", "mainClass": "loader.Main",
                "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.11" }],
                "arguments": { "game": ["--username", "${auth_player_name}"] },
                "downloads": { "client": { "url": "https://example.invalid/stale.jar", "sha1": "0".repeat(40) } }
            }).to_string()).unwrap();
            crate::instances::sync_version_instances(&state).unwrap();
            let source = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Custom").unwrap();
            crate::commands::copy_instance_inner(&state, &source.id, Some("Second")).await.unwrap();
            let offline = |url: &str| panic!("unexpected request for {url}");
            let original = resolve_metadata_resolved(&state, "Custom", &root, "official", &offline).await.unwrap();
            let copy = resolve_metadata_resolved(&state, "Second", &root, "official", &offline).await.unwrap();
            assert_eq!(original["downloads"]["client"]["sha1"], format!("{:x}", Sha1::digest(b"official")));
            assert_eq!(copy["downloads"], original["downloads"]);
            assert_eq!(copy["_launcherBaseId"], "1.20.4");
        });
    }

    #[test]
    fn a_copy_whose_minecraft_version_nobody_names_starts_as_it_was_written() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let holder = crate::instances::StagingDirectory::create(source_test_directory("unnamed-copy")).unwrap();
            let state = Arc::new(source_test_state(holder.path()));
            let root = holder.path().join("game");
            cache_manifest(&state, &manifest_fixture(vec![json!({
                "id": "1.20.4", "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json", "sha1": "0".repeat(40)
            })]), false).await;
            let folder = root.join("versions/Old");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("Old.jar"), b"client").unwrap();
            fs::write(folder.join("Old.json"), json!({
                "id": "Old", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
                "minecraftArguments": "--username ${auth_player_name}",
                "downloads": { "client": { "url": "https://piston-data.mojang.com/client.jar",
                    "sha1": format!("{:x}", Sha1::digest(b"client")) } }
            }).to_string()).unwrap();
            crate::instances::sync_version_instances(&state).unwrap();
            let source = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Old").unwrap();
            crate::commands::copy_instance_inner(&state, &source.id, Some("Second")).await.unwrap();
            let offline = |url: &str| panic!("unexpected request for {url}");
            let copy = resolve_metadata_resolved(&state, "Second", &root, "official", &offline).await.unwrap();
            assert_eq!(copy["downloads"]["client"]["sha1"], format!("{:x}", Sha1::digest(b"client")));
        });
    }

    #[test]
    fn a_rescan_keeps_an_unnamed_launcher_owned_copy_launchable() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let holder = crate::instances::StagingDirectory::create(source_test_directory("unnamed-copy-rescan")).unwrap();
            let state = Arc::new(source_test_state(holder.path()));
            let root = holder.path().join("game");
            cache_manifest(&state, &manifest_fixture(vec![json!({
                "id": "1.20.4", "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json", "sha1": "0".repeat(40)
            })]), false).await;
            let folder = root.join("versions/Old");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("Old.jar"), b"client").unwrap();
            fs::write(folder.join("Old.json"), json!({
                "id": "Old", "mainClass": "net.minecraft.launchwrapper.Launch", "libraries": [],
                "minecraftArguments": "--username ${auth_player_name}",
                "downloads": { "client": { "url": "https://piston-data.mojang.com/client.jar",
                    "sha1": format!("{:x}", Sha1::digest(b"client")) } }
            }).to_string()).unwrap();
            crate::instances::sync_version_instances(&state).unwrap();
            let source = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Old").unwrap();
            crate::commands::copy_instance_inner(&state, &source.id, Some("Second")).await.unwrap();

            crate::instances::sync_version_instances(&state).unwrap();
            let copy = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Second").unwrap();
            assert_eq!(copy.issue, None, "a launcher-owned copy stays launchable after a rescan");
            let task = state.control.reserve_launch("Second", Some(copy.id.clone())).unwrap();
            let prepared = std::sync::atomic::AtomicBool::new(false);
            with_launch_preparation(&state, &task, "Second", Some(&copy.id), |_| async {
                prepared.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap();
            assert!(prepared.load(std::sync::atomic::Ordering::SeqCst));
        });
    }

    #[test]
    fn a_merged_copy_that_names_no_client_download_uses_the_official_one() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = merged_fixture("merged-copy", |profile| {
                profile.as_object_mut().unwrap().remove("downloads");
            });
            // A copy Voxelight made itself: its hash is on record.
            let path = fixture.root.join(format!("versions/{MERGED_ID}/{MERGED_ID}.json"));
            crate::instances::remember_owned_profile(&fixture.state, &path, &fs::read(&path).unwrap()).unwrap();
            let metadata = fixture.prepare().await.unwrap();
            let official: Value = serde_json::from_slice(&fixture.official).unwrap();
            assert_eq!(metadata["downloads"], official["downloads"]);
            fixture.finish();
        });
    }

    #[test]
    fn a_merged_version_still_starts_offline_after_the_vanilla_version_beside_it_is_deleted() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut fixture = merged_fixture("merged-beside", |_| {});
            let vanilla = fixture.root.join("versions/1.20.4");
            fs::create_dir_all(&vanilla).unwrap();
            fs::write(vanilla.join("1.20.4.json"), &fixture.official).unwrap();
            fixture.prepare().await.unwrap();
            fs::remove_dir_all(&vanilla).unwrap();
            fixture.server = TestServer::new(&[]);
            fixture.prepare().await.unwrap();
            fixture.finish();
        });
    }

    const OFFLINE_BASE: &[u8] = br#"{"id":"1.20.4","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;

    async fn offline_merged_base(state: &LauncherState, root: &Path) -> Value {
        let manifest = manifest_fixture(vec![json!({
            "id": "1.20.4",
            "url": "https://piston-meta.mojang.com/v1/packages/1.20.4.json",
            "sha1": format!("{:x}", Sha1::digest(OFFLINE_BASE)),
        })]);
        cache_manifest(state, &manifest, false).await;
        official_metadata_at_paths_with_prefetched(
            state, "1.20.4", &state.data_dir.join("verified-profiles"), Some(root),
            "official", &|url| panic!("unexpected request for {url}"), None, Some(MERGED_ID),
        ).await.unwrap()
    }

    #[test]
    fn a_verified_sibling_refreshes_an_obsolete_merged_base_cache() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("merged-stale-cache");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let sibling = root.join("versions/1.20.4/1.20.4.json");
            fs::create_dir_all(sibling.parent().unwrap()).unwrap();
            fs::write(&sibling, OFFLINE_BASE).unwrap();
            let cache = verified_profile_path(&state.data_dir, "1.20.4").unwrap();
            fs::create_dir_all(cache.parent().unwrap()).unwrap();
            fs::write(&cache, br#"{"id":"1.20.4","mainClass":"net.minecraft.client.main.Main","type":"release"}"#).unwrap();

            offline_merged_base(&state, &root).await;
            assert_eq!(fs::read(&cache).unwrap(), OFFLINE_BASE);
            fs::remove_file(sibling).unwrap();
            assert_eq!(offline_merged_base(&state, &root).await["id"], "1.20.4");
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn a_cached_merged_base_survives_an_oversized_sibling() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("merged-oversized-sibling");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            cache_verified_profile(&state, "1.20.4", OFFLINE_BASE).await.unwrap();
            let sibling = root.join("versions/1.20.4/1.20.4.json");
            fs::create_dir_all(sibling.parent().unwrap()).unwrap();
            fs::File::create(&sibling).unwrap().set_len(VERSION_PROFILE_BYTES + 1).unwrap();

            assert_eq!(offline_merged_base(&state, &root).await["id"], "1.20.4");
            assert_eq!(fs::metadata(sibling).unwrap().len(), VERSION_PROFILE_BYTES + 1);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn a_library_nobody_publishes_a_checksum_for_is_used_as_installed() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let jar = || {
                let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
                zip.start_file("a.class", zip::write::SimpleFileOptions::default()).unwrap();
                zip.finish().unwrap().into_inner()
            };
            for (label, library, name) in [
                // Made on this PC by the OptiFine installer.
                ("optifine", json!({ "name": "optifine:OptiFine:1.20.4_HD_U_I7" }), "optifine:OptiFine:1.20.4_HD_U_I7"),
                // The publisher has no .sha1 file for it.
                ("no-sidecar", json!({ "name": "net.minecraftforge:forge:1.7.10-10", "url": "https://maven.minecraftforge.net/" }), "net.minecraftforge:forge:1.7.10-10"),
                // A host this launcher downloads nothing from.
                ("host", json!({ "name": "com.mumfrey:liteloader:1.12.2", "url": "https://dl.liteloader.com/versions/" }), "com.mumfrey:liteloader:1.12.2"),
                ("host-sha1", json!({ "name": "net.labymod:LabyMod:4", "downloads": { "artifact": {
                    "path": "net/labymod/LabyMod/4/LabyMod-4.jar", "url": "https://releases.r2.labymod.net/LabyMod-4.jar",
                    "sha1": format!("{:x}", Sha1::digest(jar())), "size": jar().len(),
                }}}), "net.labymod:LabyMod:4"),
            ] {
                let fixture = merged_fixture(&format!("merged-local-{label}"), |profile| {
                    profile["libraries"].as_array_mut().unwrap().push(library);
                });
                let path = fixture.root.join("libraries").join(maven_path(name).unwrap());
                assert!(fixture.prepare().await.is_err(), "{label}: a missing file is still an error");
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, b"cut off").unwrap();
                assert!(fixture.prepare().await.is_err(), "{label}: a damaged file is not used");
                fs::write(&path, jar()).unwrap();
                let metadata = fixture.prepare().await.unwrap_or_else(|error| panic!("{label}: {error}"));
                let file = path.file_name().unwrap().to_str().unwrap().to_owned();
                assert!(build_classpath(&metadata, &fixture.root, MERGED_ID).unwrap().contains(&file), "{label}");
                assert_eq!(fs::read(&path).unwrap(), jar(), "{label}");
                if label == "optifine" {
                    assert!(!fixture.server.requests().iter().any(|request| request.contains("optifine")), "nobody is asked");
                }
                fixture.finish();
            }
        });
    }

    #[test]
    fn a_merged_version_started_offline_for_the_first_time_asks_for_a_connection_by_its_own_name() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut fixture = merged_fixture("merged-offline", |_| {});
            fixture.server = TestServer::new(&[]);
            let error = fixture.prepare().await.unwrap_err();
            assert_eq!(error, format!("{}{MERGED_ID}", crate::errors::PROFILE_OFFLINE_UNVERIFIED_PREFIX));
            fixture.finish();
        });
    }

    #[test]
    fn a_merged_version_without_a_known_minecraft_version_stays_blocked() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for (label, base) in [("none", None), ("invalid", Some("../1.20.4")), ("unlisted", Some("1.99"))] {
                let fixture = merged_fixture(&format!("merged-unknown-{label}"), |profile| {
                    profile.as_object_mut().unwrap().remove("clientVersion");
                    if let Some(base) = base {
                        profile["clientVersion"] = json!(base);
                    }
                });
                if base != Some("1.99") {
                    assert_eq!(fixture.scan().reason_code.as_deref(), Some("metadataInvalid"), "{label}");
                }
                assert!(fixture.prepare().await.is_err(), "{label}");
                fixture.finish();
            }
        });
    }

    #[test]
    fn fb_launch_other_launcher_vanilla_profile_prepares_using_verified_metadata_and_preserves_local_file() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("fb-launch-vanilla");
            let data_dir = directory.join("data");
            let root = directory.join("game");
            fs::create_dir_all(&data_dir).unwrap();
            fs::create_dir_all(&root).unwrap();
            let state = LauncherState::test_fixture(
                data_dir.clone(),
                Persisted {
                    config: Config {
                        game_directory: root.to_string_lossy().into_owned(),
                        download_source: "official".into(),
                        ..Config::default()
                    },
                    ..Persisted::default()
                },
                reqwest::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(2))
                    .build()
                    .unwrap(),
            );
            let client_bytes = b"official-1.21.1-client-jar";
            let lib_bytes = b"official-library-jar";
            let asset_bytes = b"official-asset-bytes";
            let log_bytes = b"official-log-config";
            let asset_hash = format!("{:x}", Sha1::digest(asset_bytes));
            let asset_prefix = &asset_hash[..2];
            let asset_index_bytes = serde_json::to_vec(&json!({
                "objects": {
                    "minecraft/sounds/click.ogg": {
                        "hash": asset_hash,
                        "size": asset_bytes.len(),
                    }
                }
            }))
            .unwrap();
            let official_value = json!({
                "id": "1.21.1",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },
                "downloads": {
                    "client": {
                        "url": "https://piston-data.mojang.com/v1/objects/client/1.21.1.jar",
                        "sha1": format!("{:x}", Sha1::digest(client_bytes)),
                        "size": client_bytes.len(),
                    }
                },
                "libraries": [{
                    "name": "com.example:official-lib:1.0",
                    "downloads": {
                        "artifact": {
                            "path": "com/example/official-lib/1.0/official-lib-1.0.jar",
                            "url": "https://libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar",
                            "sha1": format!("{:x}", Sha1::digest(lib_bytes)),
                            "size": lib_bytes.len(),
                        }
                    }
                }],
                "assetIndex": {
                    "id": "17",
                    "url": "https://piston-meta.mojang.com/v1/packages/assets/17.json",
                    "sha1": format!("{:x}", Sha1::digest(&asset_index_bytes)),
                    "size": asset_index_bytes.len(),
                },
                "logging": {
                    "client": {
                        "argument": "-Dlog4j.configurationFile=${path}",
                        "file": {
                            "id": "client-1.12.xml",
                            "url": "https://piston-data.mojang.com/v1/objects/log/client-1.12.xml",
                            "sha1": format!("{:x}", Sha1::digest(log_bytes)),
                            "size": log_bytes.len(),
                        },
                        "type": "log4j2-xml",
                    }
                },
                "arguments": {
                    "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
                    "game": ["--username", "${auth_player_name}", "--version", "${version_name}"]
                }
            });
            let official_bytes = serde_json::to_vec(&official_value).unwrap();

            // A parent profile that must never be followed from the tampered
            // vanilla file. It exists so a resolver that trusts the local
            // inheritsFrom would visibly merge it into the launch.
            let parent_client_bytes = b"official-1.21-client-jar";
            let parent_value = json!({
                "id": "1.21",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },
                "downloads": {
                    "client": {
                        "url": "https://piston-data.mojang.com/v1/objects/client/1.21.jar",
                        "sha1": format!("{:x}", Sha1::digest(parent_client_bytes)),
                        "size": parent_client_bytes.len(),
                    }
                },
                "libraries": [],
                "arguments": {
                    "jvm": ["-cp", "${classpath}"],
                    "game": ["--username", "${auth_player_name}"]
                }
            });
            let parent_bytes = serde_json::to_vec(&parent_value).unwrap();

            // Other launcher wrote a reformatted version JSON that also adds
            // inheritsFrom/jar, an extra field, an extra JVM argument, an
            // injected library, and altered mainClass/Java/type/logging fields.
            let mut local_value = official_value.clone();
            local_value["inheritsFrom"] = json!("1.21");
            local_value["jar"] = json!("1.21");
            local_value["_otherLauncher"] = json!("pcl2");
            local_value["type"] = json!("custom");
            local_value["javaVersion"]["majorVersion"] = json!(8);
            local_value["mainClass"] = json!("com.example.TamperedMain");
            local_value["arguments"]["jvm"]
                .as_array_mut()
                .unwrap()
                .push(json!("-Dlocal.unverified.arg=should-not-be-used"));
            local_value["libraries"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name": "com.untrusted:injected:1.0"}));
            local_value["logging"]["client"]["file"]["id"] = json!("client-tampered.xml");
            local_value["logging"]["client"]["file"]["url"] =
                json!("https://piston-data.mojang.com/v1/objects/tampered/client-tampered.xml");
            local_value["logging"]["client"]["file"]["sha1"] =
                json!(format!("{:x}", Sha1::digest(b"tampered-log")));
            local_value["logging"]["client"]["file"]["size"] = json!(12);
            let local_bytes = serde_json::to_vec_pretty(&local_value).unwrap();
            let local_json = root.join("versions/1.21.1/1.21.1.json");
            fs::create_dir_all(local_json.parent().unwrap()).unwrap();
            fs::write(&local_json, &local_bytes).unwrap();

            let manifest = manifest_fixture(vec![
                json!({
                    "id": "1.21.1",
                    "type": "release",
                    "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
                    "sha1": format!("{:x}", Sha1::digest(&official_bytes)),
                }),
                json!({
                    "id": "1.21",
                    "type": "release",
                    "url": "https://piston-meta.mojang.com/v1/packages/1.21.json",
                    "sha1": format!("{:x}", Sha1::digest(&parent_bytes)),
                }),
            ]);
            let asset_route = format!("/resources.download.minecraft.net/{asset_prefix}/{asset_hash}");
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/1.21.1.json", 200, &official_bytes),
                ("/piston-meta.mojang.com/v1/packages/1.21.json", 200, &parent_bytes),
                ("/piston-data.mojang.com/v1/objects/client/1.21.1.jar", 200, client_bytes),
                ("/piston-data.mojang.com/v1/objects/client/1.21.jar", 200, parent_client_bytes),
                ("/piston-data.mojang.com/v1/objects/log/client-1.12.xml", 200, log_bytes),
                ("/piston-data.mojang.com/v1/objects/tampered/client-tampered.xml", 200, b"tampered-log"),
                ("/libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar", 200, lib_bytes),
                ("/piston-meta.mojang.com/v1/packages/assets/17.json", 200, &asset_index_bytes),
                (&asset_route, 200, asset_bytes),
            ]);
            let resolver = server.resolver();

            // Exercise the production install path that launch_prepared calls,
            // rather than reimplementing its download pipeline in the test.
            let config = state.snapshot().unwrap().config;
            let (installed, metadata) = install_with_effective_source_resolved(
                &state,
                None,
                "1.21.1",
                &config,
                "official",
                &resolver,
            )
            .await
            .unwrap();
            assert_eq!(installed.version_id, "1.21.1");
            assert_eq!(metadata["mainClass"], "net.minecraft.client.main.Main");
            assert_eq!(metadata["javaVersion"]["majorVersion"], 21);
            assert_eq!(metadata["logging"]["client"]["file"]["id"], "client-1.12.xml");
            assert_eq!(metadata["libraries"].as_array().unwrap().len(), 1);
            assert!(!metadata["libraries"].as_array().unwrap().iter().any(|library| {
                library["name"].as_str().is_some_and(|name| name.contains("injected"))
            }));

            let classpath = build_classpath(&metadata, &root, "1.21.1").unwrap();
            assert!(classpath.contains("official-lib-1.0.jar"));
            assert!(classpath.contains("1.21.1.jar"));
            assert!(!classpath.contains("injected"));
            let natives = root.join("natives");
            let variables = HashMap::from([
                ("auth_player_name".into(), "Tester".into()),
                ("version_name".into(), "1.21.1".into()),
                ("natives_directory".into(), process_path_text(&natives).unwrap()),
                ("classpath".into(), classpath.clone()),
            ]);
            let mut arguments = vec!["-Xmx2048M".to_owned()];
            // The production launch-argument builder, fed the metadata the
            // production install returned: this is the closest testable point
            // to what launch_prepared hands to Java.
            let logging = logging_argument(&state, &root, Some("official"), &metadata, &resolver).await.unwrap();
            let jvm_count = append_version_launch_arguments(
                &config,
                logging,
                &metadata,
                &variables,
                &natives,
                &classpath,
                None,
                None,
                &mut arguments,
            ).unwrap();
            assert_eq!(arguments[jvm_count], "net.minecraft.client.main.Main");
            assert!(
                !arguments.iter().any(|arg| arg.contains("local.unverified.arg")),
                "extra JVM arg in the tampered local file must never reach the launch: {arguments:?}"
            );
            assert!(
                !arguments.iter().any(|arg| arg.contains("Tampered") || arg.contains("tampered")),
                "tampered mainClass or logging config must never reach the launch: {arguments:?}"
            );
            assert!(
                arguments.iter().any(|arg| arg.contains("client-1.12.xml")),
                "the verified logging config must reach the launch: {arguments:?}"
            );
            assert_eq!(java_constraint(&metadata, None).required, 21);

            assert_eq!(
                fs::read(&local_json).unwrap(),
                local_bytes,
                "unverified local file bytes in .minecraft must remain untouched"
            );
            let mut version_entries: Vec<_> = fs::read_dir(local_json.parent().unwrap())
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            version_entries.sort();
            assert_eq!(version_entries, ["1.21.1.jar", "1.21.1.json"]);

            let verified_copy = verified_profile_path(&state.data_dir, "1.21.1").unwrap();
            assert_eq!(fs::read(&verified_copy).unwrap(), official_bytes);
            assert_eq!(
                verified_profile_bytes(&state, &root, "1.21.1").await.unwrap(),
                official_bytes,
                "installer staging receives the exact verified bytes, not a path to re-read"
            );
            assert_eq!(fs::read(&local_json).unwrap(), local_bytes);
            let requests = server.requests();
            assert!(
                requests.iter().any(|request| request.contains("client-1.12.xml")),
                "the verified logging config is downloaded: {requests:?}"
            );
            assert!(
                !requests.iter().any(|request| request.contains("tampered")),
                "the tampered logging config is never requested: {requests:?}"
            );
            assert!(
                !requests.iter().any(|request| request.contains("packages/1.21.json")),
                "a manifest-listed vanilla id must be terminal: {requests:?}"
            );
            assert!(
                !requests.iter().any(|request| request.contains("client/1.21.jar")),
                "the parent profile is never downloaded: {requests:?}"
            );

            // Library scan picks up Voxelight's verified copy (Java 21, release), not local custom/8.
            let scanned =
                scan_versions_with_data_dir(&state.snapshot().unwrap().config, Some(&state.data_dir));
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].id, "1.21.1");
            assert!(scanned[0].installed && scanned[0].launchable);
            assert_eq!(scanned[0].version_type, "release");
            assert_eq!(scanned[0].java_major, Some(21));

            // Subsequent launch works offline using the launcher-owned verified copy.
            let address = server.address.clone();
            drop(resolver);
            drop(server);
            let offline = |url: &str| TestServer::resolve(&address, url);
            let offline_metadata =
                resolve_metadata_resolved(&state, "1.21.1", &root, "official", &offline)
                    .await
                    .unwrap();
            assert_eq!(offline_metadata["javaVersion"]["majorVersion"], 21);
            assert!(!offline_metadata["arguments"]["jvm"]
                .as_array()
                .unwrap()
                .iter()
                .any(|arg| arg.as_str().is_some_and(|s| s.contains("local.unverified.arg"))));
            assert_eq!(fs::read(&local_json).unwrap(), local_bytes);

            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn fb_launch_fabric_child_inheriting_other_launcher_vanilla_profile_prepares_cleanly() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("fb-launch-fabric-child");
            let data_dir = directory.join("data");
            let root = directory.join("game");
            fs::create_dir_all(&data_dir).unwrap();
            fs::create_dir_all(&root).unwrap();
            let state = LauncherState::test_fixture(
                data_dir,
                Persisted {
                    config: Config {
                        game_directory: root.to_string_lossy().into_owned(),
                        download_source: "official".into(),
                        ..Config::default()
                    },
                    ..Persisted::default()
                },
                reqwest::Client::builder()
                    .no_proxy()
                    .timeout(Duration::from_secs(2))
                    .build()
                    .unwrap(),
            );
            let client_bytes = b"official-1.21.1-client-jar";
            let official_lib = b"official-asm-jar";
            let fabric_lib = b"fabric-loader-0.19.3-jar";
            let official_value = json!({
                "id": "1.21.1",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "component": "java-runtime-delta", "majorVersion": 21 },
                "downloads": {
                    "client": {
                        "url": "https://piston-data.mojang.com/v1/objects/client/1.21.1.jar",
                        "sha1": format!("{:x}", Sha1::digest(client_bytes)),
                        "size": client_bytes.len(),
                    }
                },
                "libraries": [{
                    "name": "com.example:official-lib:1.0",
                    "downloads": {
                        "artifact": {
                            "path": "com/example/official-lib/1.0/official-lib-1.0.jar",
                            "url": "https://libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar",
                            "sha1": format!("{:x}", Sha1::digest(official_lib)),
                            "size": official_lib.len(),
                        }
                    }
                }],
                "arguments": {
                    "jvm": ["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"],
                    "game": ["--username", "${auth_player_name}"]
                }
            });
            let official_bytes = serde_json::to_vec(&official_value).unwrap();

            let mut local_vanilla = official_value.clone();
            local_vanilla["_otherLauncher"] = json!("hmcl");
            local_vanilla["javaVersion"]["majorVersion"] = json!(8);
            local_vanilla["arguments"]["jvm"]
                .as_array_mut()
                .unwrap()
                .push(json!("-Dlocal.unverified.arg=should-not-be-used"));
            let local_vanilla_bytes = serde_json::to_vec_pretty(&local_vanilla).unwrap();
            let vanilla_path = root.join("versions/1.21.1/1.21.1.json");
            fs::create_dir_all(vanilla_path.parent().unwrap()).unwrap();
            fs::write(&vanilla_path, &local_vanilla_bytes).unwrap();

            let fabric_value = json!({
                "id": "1.21.1-fabric-0.19.3",
                "inheritsFrom": "1.21.1",
                "type": "release",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "arguments": {
                    "jvm": ["-DFabricMcEmu= net.minecraft.client.main.Main "],
                    "game": []
                },
                "libraries": [{
                    "name": "net.fabricmc:fabric-loader:0.19.3",
                    "url": "https://maven.fabricmc.net/",
                    "sha1": format!("{:x}", Sha1::digest(fabric_lib)),
                    "size": fabric_lib.len(),
                }]
            });
            let fabric_bytes = serde_json::to_vec_pretty(&fabric_value).unwrap();
            let fabric_path =
                root.join("versions/1.21.1-fabric-0.19.3/1.21.1-fabric-0.19.3.json");
            fs::create_dir_all(fabric_path.parent().unwrap()).unwrap();
            fs::write(&fabric_path, &fabric_bytes).unwrap();

            let manifest = manifest_fixture(vec![json!({
                "id": "1.21.1",
                "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
                "sha1": format!("{:x}", Sha1::digest(&official_bytes)),
            })]);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/1.21.1.json", 200, &official_bytes),
                ("/piston-data.mojang.com/v1/objects/client/1.21.1.jar", 200, client_bytes),
                ("/libraries.minecraft.net/com/example/official-lib/1.0/official-lib-1.0.jar", 200, official_lib),
                ("/maven.fabricmc.net/net/fabricmc/fabric-loader/0.19.3/fabric-loader-0.19.3.jar", 200, fabric_lib),
            ]);
            let resolver = server.resolver();

            let task = state
                .control
                .reserve_launch("1.21.1-fabric-0.19.3", None)
                .unwrap();
            let shared = &state;
            let (metadata, classpath, jvm_args) = with_launch_preparation(
                &state,
                &task,
                "1.21.1-fabric-0.19.3",
                None,
                |snapshot| async move {
                    let root = Path::new(&snapshot.config.game_directory);
                    let metadata = resolve_metadata_resolved(
                        shared,
                        "1.21.1-fabric-0.19.3",
                        root,
                        "official",
                        &resolver,
                    )
                    .await?;
                    let client_id = metadata["_launcherClientId"].as_str().unwrap().to_owned();
                    let client = download_from(
                        &metadata["downloads"]["client"],
                        root,
                        Some(&format!("versions/{client_id}/{client_id}.jar")),
                    )?;
                    ensure_download_with_source_and_control_resolved(
                        shared.client()?,
                        Ok(None),
                        &client,
                        "official",
                        Some(&shared.control),
                        &resolver,
                    )
                    .await?;
                    let libraries_root = safe_join(root, "libraries")?;
                    for library in metadata["libraries"].as_array().unwrap() {
                        if let Some(download) =
                            library_download_with_source(shared, library, &libraries_root, "official")
                                .await?
                        {
                            ensure_download_with_source_and_control_resolved(
                                shared.client()?,
                                Ok(None),
                                &download,
                                "official",
                                Some(&shared.control),
                                &resolver,
                            )
                            .await?;
                        }
                    }
                    let classpath = build_classpath(&metadata, root, "1.21.1-fabric-0.19.3")?;
                    let natives = root.join("natives");
                    let variables = HashMap::from([
                        ("natives_directory".into(), process_path_text(&natives)?),
                        ("classpath".into(), classpath.clone()),
                    ]);
                    let jvm_args =
                        metadata_jvm_arguments(&metadata, &variables, &natives, &classpath)?;
                    Ok((metadata, classpath, jvm_args))
                },
            )
            .await
            .unwrap();

            assert_eq!(metadata["id"], "1.21.1-fabric-0.19.3");
            assert_eq!(metadata["_launcherBaseId"], "1.21.1");
            assert_eq!(
                metadata["mainClass"],
                "net.fabricmc.loader.impl.launch.knot.KnotClient"
            );
            assert_eq!(java_constraint(&metadata, Some("fabric")).required, 21);
            assert!(classpath.contains("fabric-loader-0.19.3.jar"));
            assert!(classpath.contains("official-lib-1.0.jar"));
            assert!(classpath.contains("1.21.1.jar"));
            assert!(jvm_args
                .iter()
                .any(|arg| arg == "-DFabricMcEmu= net.minecraft.client.main.Main "));
            assert!(!jvm_args
                .iter()
                .any(|arg| arg.contains("local.unverified.arg")));
            assert_eq!(fs::read(&vanilla_path).unwrap(), local_vanilla_bytes);
            assert_eq!(fs::read(&fabric_path).unwrap(), fabric_bytes);

            let scanned =
                scan_versions_with_data_dir(&state.snapshot().unwrap().config, Some(&state.data_dir));
            let fabric_entry = scanned
                .iter()
                .find(|item| item.id == "1.21.1-fabric-0.19.3")
                .unwrap();
            assert!(fabric_entry.installed && fabric_entry.launchable);
            assert_eq!(fabric_entry.java_major, Some(21));

            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn fb_review_tampered_verified_cache_is_ignored() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("fb-review-tampered-cache");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let official = br#"{"id":"1.21.1","type":"release","mainClass":"net.minecraft.client.main.Main","javaVersion":{"majorVersion":21},"libraries":[]}"#;
            // A syntactically valid profile planted in the launcher-owned cache
            // whose SHA-1 is not in any allowed manifest.
            let tampered = br#"{"id":"1.21.1","type":"snapshot","mainClass":"net.minecraft.client.main.Main","javaVersion":{"majorVersion":17},"libraries":[],"arguments":{"jvm":["-Dcached.tampered=1"]}}"#;
            let local_bytes = br#"{"id":"1.21.1","type":"custom","mainClass":"net.minecraft.client.main.Main","javaVersion":{"majorVersion":8},"libraries":[]}"#;
            let local_path = root.join("versions/1.21.1/1.21.1.json");
            fs::create_dir_all(local_path.parent().unwrap()).unwrap();
            fs::write(&local_path, local_bytes).unwrap();
            fs::write(local_path.with_extension("jar"), b"client").unwrap();
            let cache = verified_profile_path(&state.data_dir, "1.21.1").unwrap();
            fs::create_dir_all(cache.parent().unwrap()).unwrap();
            fs::write(&cache, tampered).unwrap();
            let manifest = manifest_fixture(vec![json!({
                "id": "1.21.1",
                "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
                "sha1": format!("{:x}", Sha1::digest(official)),
            })]);
            cache_manifest(&state, &manifest, false).await;

            let config = Config {
                game_directory: root.to_string_lossy().into_owned(),
                download_source: "official".into(),
                ..Config::default()
            };
            let scanned = scan_versions_with_data_dir(&config, Some(&state.data_dir));
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].version_type, "custom", "the tampered cache is not a trusted profile");
            assert_eq!(scanned[0].java_major, Some(8), "the local profile is still the only readable one");

            // The production scan path (recorded active data directory) must
            // ignore the same tampered copy.
            record_active_data_dir(&state.data_dir);
            let scanned = scan_versions(&config);
            clear_test_active_data_dir();
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].version_type, "custom");

            // The installer staging helper also refuses the tampered cache and
            // never falls back to copying the unverified .minecraft JSON.
            let staged = directory.join("stage/versions/1.21.1/1.21.1.json");
            assert!(crate::loaders::stage_verified_base_profile(&state, &root, "1.21.1", &staged)
                .await
                .is_err());
            assert!(!staged.exists());

            assert_eq!(fs::read(&local_path).unwrap(), local_bytes);
            assert_eq!(fs::read(&cache).unwrap(), tampered);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn fb_review_scan_verifies_cached_profiles_only_against_the_configured_source() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("fb-review-scan-source");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let local_value = json!({
                "id": "1.21.1",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "majorVersion": 8 },
                "libraries": []
            });
            let local_path = root.join("versions/1.21.1/1.21.1.json");
            fs::create_dir_all(local_path.parent().unwrap()).unwrap();
            fs::write(&local_path, serde_json::to_vec_pretty(&local_value).unwrap()).unwrap();
            fs::write(local_path.with_extension("jar"), b"client").unwrap();

            // A profile verified only by the mirror's manifest.
            let mirror_value = json!({
                "id": "1.21.1",
                "type": "snapshot",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "majorVersion": 17 },
                "libraries": [],
                "_mirror": "bmclapi"
            });
            let mirror_bytes = serde_json::to_vec(&mirror_value).unwrap();
            let mirror_manifest = manifest_fixture(vec![
                json!({
                    "id": "1.21", "type": "release",
                    "url": "https://piston-meta.mojang.com/v1/packages/1.21.json",
                    "sha1": "a".repeat(40),
                }),
                json!({
                    "id": "1.21.1", "type": "snapshot",
                    "url": "https://piston-meta.mojang.com/v1/packages/mirror-1.21.1.json",
                    "sha1": format!("{:x}", Sha1::digest(&mirror_bytes)),
                }),
            ]);
            cache_manifest(&state, &mirror_manifest, true).await;
            let cache = verified_profile_path(&state.data_dir, "1.21.1").unwrap();
            fs::create_dir_all(cache.parent().unwrap()).unwrap();
            fs::write(&cache, &mirror_bytes).unwrap();

            let official_config = Config {
                game_directory: root.to_string_lossy().into_owned(),
                download_source: "official".into(),
                ..Config::default()
            };
            let scanned = scan_versions_with_data_dir(&official_config, Some(&state.data_dir));
            assert_eq!(scanned.len(), 1);
            assert_eq!(
                scanned[0].version_type, "release",
                "a profile verified only against the mirror must be ignored for the official source"
            );
            assert_eq!(scanned[0].java_major, Some(8));

            // The production scan_versions data-dir path behaves the same.
            record_active_data_dir(&state.data_dir);
            let scanned = scan_versions(&official_config);
            clear_test_active_data_dir();
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].version_type, "release");
            assert_eq!(scanned[0].java_major, Some(8));

            // Sanity check: the same cached copy is trusted when the mirror is
            // the configured source, so the assertion above is about the source.
            let mirror_config = Config {
                download_source: "bmclapi".into(),
                ..official_config
            };
            let scanned = scan_versions_with_data_dir(&mirror_config, Some(&state.data_dir));
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].version_type, "snapshot");
            assert_eq!(scanned[0].java_major, Some(17));

            assert_eq!(fs::read(&local_path).unwrap(), serde_json::to_vec_pretty(&local_value).unwrap());
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn base_client_uses_the_verified_private_copy_and_repairs_owned_files() {
        block_on(async {
            let directory = source_test_directory("base-client");
            let state = source_test_state(&directory);
            let config = state.snapshot().unwrap().config;
            let root = Path::new(&config.game_directory);
            let public = root.join("versions/source-test/source-test.jar");
            let private = root.join("versions/source-test/.voxelight-client/source-test.jar");
            fs::create_dir_all(private.parent().unwrap()).unwrap();
            let child = root.join("versions/Pack");
            fs::create_dir_all(&child).unwrap();
            fs::write(child.join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"source-test"}"#).unwrap();
            let client = b"verified";
            let profile = serde_json::to_vec(&json!({
                "id":"source-test", "mainClass":"net.minecraft.client.main.Main", "libraries":[],
                "downloads":{"client":{"url":"", "size":client.len(),
                    "sha1":format!("{:x}", Sha1::digest(client))}}
            })).unwrap();
            fs::write(public.with_extension("json"), &profile).unwrap();
            cache_manifest(&state, &manifest_fixture(vec![json!({
                "id":"source-test", "url":"https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1":format!("{:x}", Sha1::digest(&profile)),
            })]), false).await;
            let prepare = |id: &'static str| install_with_effective_source_resolved(
                &state, None, id, &config, "official", &|url| panic!("unexpected request for {url}"),
            );
            fs::write(&public, b"modified").unwrap();
            fs::write(&private, client).unwrap();
            let (_, pack) = prepare("Pack").await.unwrap();
            assert_eq!(fs::read(&public).unwrap(), b"modified");
            assert_eq!(fs::read(build_classpath(&pack, root, "Pack").unwrap()).unwrap(), client);
            #[cfg(windows)]
            {
                fs::rename(&child, child.with_file_name("pack")).unwrap();
                if child.exists() {
                    let (_, renamed) = prepare("pack").await.unwrap();
                    assert_eq!(fs::read(build_classpath(&renamed, root, "pack").unwrap()).unwrap(), client);
                    let manifest = manifest_fixture(vec![
                        json!({"id":"source-test", "url":"https://piston-meta.mojang.com/base.json",
                            "sha1":format!("{:x}", Sha1::digest(&profile))}),
                        json!({"id":"Pack", "url":"https://piston-meta.mojang.com/pack.json", "sha1":"a".repeat(40)}),
                    ]);
                    cache_manifest(&state, &manifest, false).await;
                    assert!(resolve_local_chain(root, "pack", None, &[parse_manifest(&manifest).unwrap()]).is_err());
                    assert!(prepare("pack").await.is_err());
                }
            }
            let (_, direct) = prepare("source-test").await.unwrap();
            assert_eq!(PathBuf::from(build_classpath(&direct, root, "source-test").unwrap()), private);
            assert_eq!(fs::read(&public).unwrap(), b"modified");

            fs::remove_file(&public).unwrap();
            let (_, direct) = prepare("source-test").await.unwrap();
            assert_eq!(PathBuf::from(build_classpath(&direct, root, "source-test").unwrap()), public);
            assert_eq!(fs::read(&public).unwrap(), client);
            fs::write(&public, b"old").unwrap();
            state.update(|data| {
                data.owned_profiles.insert(crate::instances::owned_profile_key(&public), crate::instances::sha256(&public)?);
                Ok(())
            }).unwrap();
            prepare("source-test").await.unwrap();
            assert_eq!(fs::read(&public).unwrap(), client);
            fs::write(&public, b"edited").unwrap();
            prepare("source-test").await.unwrap();
            assert_eq!(fs::read(&public).unwrap(), b"edited");
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn a_fully_cached_install_is_verified_without_a_usable_network_client() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("offline-client");
            let mut state = source_test_state(&directory);
            // A saved proxy credential could not be read at startup.
            state.fail_client("proxy.connection");
            assert_eq!(manifest_with_resolver(&state, "official", &identity_url).await.unwrap_err(), "proxy.connection");
            let config = state.snapshot().unwrap().config;
            let root = PathBuf::from(&config.game_directory);
            let sha1 = |bytes: &[u8]| format!("{:x}", Sha1::digest(bytes));
            let (client, library, asset) = (b"client".as_slice(), b"library".as_slice(), b"asset".as_slice());
            let index = serde_json::to_vec(&json!({
                "objects": {"fixture.txt": {"hash": sha1(asset), "size": asset.len()}}
            })).unwrap();
            let profile = serde_json::to_vec(&json!({
                "id": "source-test", "mainClass": "net.minecraft.client.main.Main",
                "libraries": [{"name": "org.example:demo:1", "downloads": {"artifact": {
                    "path": "org/example/demo/1/demo-1.jar",
                    "url": "https://libraries.minecraft.net/org/example/demo/1/demo-1.jar",
                    "sha1": sha1(library), "size": library.len(),
                }}}],
                "assetIndex": {"id": "fixture", "sha1": sha1(&index), "size": index.len(),
                    "url": "https://piston-meta.mojang.com/v1/packages/fixture/fixture.json"},
                "downloads": {"client": {"sha1": sha1(client), "size": client.len(),
                    "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar"}},
            })).unwrap();
            let asset_path = root.join(format!("assets/objects/{}/{}", &sha1(asset)[..2], sha1(asset)));
            for (path, bytes) in [
                (root.join("versions/source-test/source-test.json"), profile.as_slice()),
                (root.join("versions/source-test/source-test.jar"), client),
                (root.join("libraries/org/example/demo/1/demo-1.jar"), library),
                (root.join("assets/indexes/fixture.json"), index.as_slice()),
                (asset_path.clone(), asset),
            ] {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, bytes).unwrap();
            }
            cache_manifest(&state, &manifest_fixture(vec![json!({
                "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": sha1(&profile),
            })]), false).await;
            let install = || install_with_effective_source_resolved(
                &state, None, "source-test", &config, "official", &|url| panic!("unexpected request for {url}"),
            );
            let (installed, _) = install().await.unwrap();
            assert_eq!((installed.downloaded, installed.reused), (0, 3));
            // The version list also falls back to its cache.
            assert!(manifest_with_resolver(&state, "official", &identity_url).await.is_ok());
            // A file that has to be fetched still reports why the client is missing.
            fs::remove_file(&asset_path).unwrap();
            assert_eq!(install().await.unwrap_err(), "proxy.connection");
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn inherited_client_alias_preserves_unowned_and_modified_jars() {
        async fn prepare(state: &LauncherState, client: &[u8]) -> String {
            let config = state.snapshot().unwrap().config;
            let root = Path::new(&config.game_directory);
            let base = root.join("versions/source-test");
            fs::create_dir_all(&base).unwrap();
            let metadata = serde_json::to_vec(&json!({
                "id": "source-test", "mainClass": "net.minecraft.client.main.Main", "libraries": [],
                "downloads": {"client": {
                    "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar",
                    "sha1": format!("{:x}", Sha1::digest(client)), "size": client.len(),
                }}
            })).unwrap();
            fs::write(base.join("source-test.json"), &metadata).unwrap();
            fs::write(base.join("source-test.jar"), client).unwrap();
            cache_manifest(state, &manifest_fixture(vec![json!({
                "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(&metadata)),
            })]), false).await;
            let (_, metadata) = install_with_effective_source_resolved(
                state, None, "Pack", &config, "official", &|_| panic!("all files are cached"),
            ).await.unwrap();
            build_classpath(&metadata, root, "Pack").unwrap()
        }

        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("inherited-client");
            let state = source_test_state(&directory);
            let child = directory.join("game").join("versions").join("Pack");
            fs::create_dir_all(&child).unwrap();
            fs::write(child.join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"source-test"}"#).unwrap();
            let public = child.join("Pack.jar");
            let private = child.join(".voxelight-client").join("Pack.jar");
            fs::write(&public, b"custom").unwrap();
            assert_eq!(prepare(&state, b"base-1").await, process_path_text(&private).unwrap());
            assert_eq!(fs::read(&private).unwrap(), b"base-1");
            assert_eq!(fs::read(&public).unwrap(), b"custom");

            // Reusing an identical but unrecorded jar does not confer ownership.
            fs::write(&public, b"base-1").unwrap();
            assert_eq!(prepare(&state, b"base-1").await, process_path_text(&public).unwrap());
            assert_eq!(prepare(&state, b"base-2").await, process_path_text(&private).unwrap());
            assert_eq!(fs::read(&public).unwrap(), b"base-1");
            assert_eq!(fs::read(&private).unwrap(), b"base-2");

            fs::remove_file(&public).unwrap();
            assert_eq!(prepare(&state, b"base-2").await, process_path_text(&public).unwrap());
            assert_eq!(prepare(&state, b"base-3").await, process_path_text(&public).unwrap());
            assert_eq!(fs::read(&public).unwrap(), b"base-3");
            fs::write(&public, b"edited").unwrap();
            assert_eq!(prepare(&state, b"base-4").await, process_path_text(&private).unwrap());
            assert_eq!(fs::read(&public).unwrap(), b"edited");
            assert_eq!(fs::read(&private).unwrap(), b"base-4");
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn fixed_download_destinations_ignore_metadata_paths_outside_libraries() {
        let root = source_test_directory("fixed-downloads");
        let mut entry = json!({
            "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar",
            "sha1": format!("{:x}", Sha1::digest(b"fixture")),
            "path": "options.txt"
        });
        for path in ["versions/base/base.jar", "assets/indexes/17.json", "assets/log_configs/client.xml"] {
            assert_eq!(download_from(&entry, &root, Some(path)).unwrap().path, root.join(path));
        }
        assert!(download_from(&entry, &root, None).is_err());
        let libraries = root.join("libraries");
        entry["path"] = json!("com/example/lib.jar");
        assert_eq!(download_from(&entry, &libraries, None).unwrap().path, libraries.join("com/example/lib.jar"));
        entry["path"] = json!("../options.txt");
        assert!(download_from(&entry, &libraries, None).is_err());
    }

    #[test]
    fn ordinary_jars_with_native_classifiers_are_verified_and_on_the_classpath() {
        block_on(async {
            let root = source_test_directory("ordinary-natives");
            let state = source_test_state(&root);
            let libraries = root.join("libraries");
            for path in [Some("demo.jar"), None] {
                let mut library = json!({
                    "name": "org.example:demo:1", "sha1": format!("{:x}", Sha1::digest(b"valid")),
                    "natives": {"windows": "natives-windows"},
                    "downloads": {"classifiers": {"natives-windows": {
                        "path": "native.jar", "url": "", "sha1": "a".repeat(40)
                    }}}
                });
                if let Some(path) = path {
                    library["downloads"]["artifact"] = json!({"path":path,"sha1":"invalid"});
                    library.as_object_mut().unwrap().remove("name");
                }
                let jar = library_download(&state, &library, &libraries).await.unwrap().unwrap();
                assert_eq!(jar.path, libraries.join(path.unwrap_or("org/example/demo/1/demo-1.jar")));
                assert_eq!(native_download(&library, &libraries).unwrap().unwrap().path, libraries.join("native.jar"));
                fs::create_dir_all(jar.path.parent().unwrap()).unwrap();
                fs::write(&jar.path, b"wrong").unwrap();
                assert!(!file_valid(&jar).await.unwrap());
                fs::write(&jar.path, b"valid").unwrap();
                assert!(file_valid(&jar).await.unwrap());
                let classpath = build_classpath(&json!({"libraries": [library]}), &root, "fixture").unwrap();
                assert!(classpath.contains(jar.path.file_name().unwrap().to_str().unwrap()));
            }
            drop(state);
            fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn follow_legacy_core_deduplicates_implicit_and_explicit_maven_paths() {
        let meta = json!({"libraries": [
            {"name":"org.lwjgl:lwjgl:3.1.6", "downloads":{"artifact":{
                "path":"org/lwjgl/lwjgl/3.1.6/lwjgl-3.1.6.jar"
            }}},
            {"name":"org.lwjgl:lwjgl:3.1.6", "sha1":"0123456789012345678901234567890123456789",
                "natives":{"windows":"natives-windows"},
                "downloads":{"classifiers":{"natives-windows":{"path":"windows.jar"}}}}
        ]});
        assert!(lwjgl_load_race(&meta));
    }

    #[test]
    fn h1_retry_only_uses_the_active_windows_libraries() {
        let mut meta = json!({"libraries":[
            {"name":"org.lwjgl:lwjgl:3.3.5"},
            {"name":"org.lwjgl:lwjgl:3.3.5:natives-windows"},
            {"name":"org.lwjgl:lwjgl:3.3.1:natives-linux","rules":[{"action":"allow","os":{"name":"linux"}}]}
        ]});
        assert!(!lwjgl_load_race(&meta));
        meta["libraries"][0]["name"] = json!("org.lwjgl:lwjgl:3.3.1");
        assert!(!lwjgl_load_race(&meta), "mixed versions");
        meta["libraries"][1]["name"] = json!("org.lwjgl:lwjgl:3.3.1:natives-windows");
        assert!(lwjgl_load_race(&meta));
        meta["libraries"][1]["name"] = json!("org.lwjgl:lwjgl:3.3.1:natives-windows-arm64");
        assert!(!lwjgl_load_race(&meta), "missing active native");
        meta["libraries"][1] = json!({"name":"org.lwjgl:lwjgl:3.3.1","natives":{"windows":"natives-windows"},
            "downloads":{"classifiers":{"natives-windows":{"path":"windows.jar"}}}});
        assert!(lwjgl_load_race(&meta), "legacy extraction classifier");
    }

    #[test]
    fn lwjgl_load_race_includes_3_1_6_and_stops_at_3_3_5() {
        let meta = |name: &str| {
            let coordinate = name.trim_end_matches("@jar");
            let pair = coordinate.strip_suffix(":natives-windows")
                .map(str::to_owned).unwrap_or_else(|| format!("{coordinate}:natives-windows"));
            json!({"libraries":[{"name":"org.ow2.asm:asm:9.2"},{"name":name},{"name":pair}]})
        };
        for name in [
            "org.lwjgl:lwjgl:3.1.6",
            "org.lwjgl:lwjgl:3.2.0",
            "org.lwjgl:lwjgl:3.2.2",
            "org.lwjgl:lwjgl:3.2.10",
            "org.lwjgl:lwjgl:3.3.0",
            "org.lwjgl:lwjgl:3.3.1",
            "org.lwjgl:lwjgl:3.3.2",
            "org.lwjgl:lwjgl:3.3.3:natives-windows",
            "org.lwjgl:lwjgl:3.3.4",
            // A Maven extension, as maven_path and library_key accept it.
            "org.lwjgl:lwjgl:3.3.1@jar",
            "org.lwjgl:lwjgl:3.2.2@jar",
            "org.lwjgl:lwjgl:3.3.3:natives-windows@jar",
        ] {
            assert!(lwjgl_load_race(&meta(name)), "{name}");
        }
        for name in [
            "org.lwjgl:lwjgl:3.3.5",
            "org.lwjgl:lwjgl:3.3.5@jar",
            "org.lwjgl:lwjgl:3.3.6:natives-windows",
            "org.lwjgl:lwjgl:3.3.10",
            "org.lwjgl:lwjgl:3.3",
            "org.lwjgl:lwjgl:3.3.unknown",
            "org.lwjgl:lwjgl:3.2",
            "org.lwjgl:lwjgl:3.1.5",
            "org.lwjgl:lwjgl:3.4.1",
            "org.lwjgl:lwjgl-glfw:3.3.1",
            "org.lwjgl.lwjgl:lwjgl:2.9.4-nightly-20150209",
            "org.lwjgl:lwjgl:3.30.0",
        ] {
            assert!(!lwjgl_load_race(&meta(name)), "{name}");
        }
        assert!(!lwjgl_load_race(&json!({})));
    }

    #[test]
    fn the_graphics_backend_line_marks_a_loaded_library() {
        assert!(graphics_backend_line("[12:57:20] [Render thread/INFO]: Backend library: LWJGL version 3.3.1 build 7"));
        assert!(graphics_backend_line("[main/INFO]: LWJGL Version: 3.2.1 build 12"));
        assert!(!graphics_backend_line("[12:57:14] [main/INFO]: Searching for graphics cards..."));
    }

    #[test]
    fn legacy_lwjgl_native_only_entries_need_no_ordinary_jar() {
        block_on(async {
            let root = source_test_directory("legacy-natives");
            let state = source_test_state(&root);
            for version in ["2.9.1", "2.9.4-nightly-20150209"] {
                let name = format!("org.lwjgl.lwjgl:lwjgl-platform:{version}");
                let path = format!("org/lwjgl/lwjgl/lwjgl-platform/{version}/lwjgl-platform-{version}-natives-windows.jar");
                let library = json!({
                    "name":name, "natives":{"linux":"natives-linux","osx":"natives-osx","windows":"natives-windows"},
                    "downloads":{"classifiers":{"natives-windows":{"path":path,"url":format!("https://libraries.minecraft.net/{path}"),"sha1":"a".repeat(40)}}},
                    "extract":{"exclude":["META-INF/"]}
                });
                let libraries = root.join("libraries");
                assert!(library_download(&state, &library, &libraries).await.unwrap().is_none());
                assert_eq!(native_download(&library, &libraries).unwrap().unwrap().path, libraries.join(path));
                // Only the client belongs on this classpath. The checkout path itself can contain "lwjgl".
                let classpath = build_classpath(&json!({"libraries":[library]}), &root, "fixture").unwrap();
                let client = client_jar_path(&root, "fixture", false).unwrap();
                assert_eq!(classpath, process_path_text(&client).unwrap());
            }
            drop(state);
            fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn fb_review_explicit_artifact_path_does_not_require_a_maven_library_name() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("fb-review-library-path");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game/libraries");
            fs::create_dir_all(&root).unwrap();
            let digest = "0123456789abcdef0123456789abcdef01234567";
            let relative = "com/example/custom-library/1.0/custom-library-1.0.jar";
            let url = "https://libraries.minecraft.net/com/example/custom-library/1.0/custom-library-1.0.jar";

            // A valid artifact hash: the explicit path is used directly and the
            // unusual library name must not be parsed as Maven coordinates.
            let library = json!({
                "name": "not a maven coordinate at all",
                "downloads": {"artifact": {
                    "path": relative,
                    "url": url,
                    "sha1": digest,
                    "size": 4,
                }}
            });
            let download = library_download_with_source(&state, &library, &root, "official")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(download.path, root.join(relative));
            assert_eq!(download.sha1, digest);

            // The legacy sidecar-checksum branch must not derive a Maven path
            // either when the artifact path is explicit.
            let server = TestServer::new(&[(
                "/libraries.minecraft.net/com/example/custom-library/1.0/custom-library-1.0.jar.sha1",
                200,
                digest.as_bytes(),
            )]);
            let resolver = server.resolver();
            let library = json!({
                "name": "also not a maven coordinate",
                "downloads": {"artifact": {
                    "path": relative,
                    "url": url,
                    "size": 4,
                }}
            });
            let download =
                library_download_with_source_resolved(&state, &library, &root, "official", &resolver)
                    .await
                    .unwrap()
                    .unwrap();
            assert_eq!(download.path, root.join(relative));
            assert_eq!(download.sha1, digest);

            // Without an explicit path the fallback is still required and still
            // rejects a name that is not a Maven coordinate.
            let library = json!({
                "name": "also not a maven coordinate",
                "downloads": {"artifact": {
                    "url": url,
                    "sha1": digest,
                    "size": 4,
                }}
            });
            assert!(
                library_download_with_source(&state, &library, &root, "official")
                    .await
                    .is_err()
            );

            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn fb_launch_offline_unverified_profile_gives_offline_code_and_unlisted_id_keeps_behavior() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("fb-launch-offline");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let local_bytes = serde_json::to_vec_pretty(&json!({
                "id": "1.21.1",
                "mainClass": "net.minecraft.client.main.Main",
                "libraries": [],
                "_otherLauncher": "pcl2"
            }))
            .unwrap();
            let path = root.join("versions/1.21.1/1.21.1.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &local_bytes).unwrap();

            // Closed loopback server simulates offline mode.
            let server = TestServer::new(&[]);
            let address = server.address.clone();
            drop(server);
            let offline = |url: &str| TestServer::resolve(&address, url);

            // Offline with no cached manifest -> version.offlineUnverified (never profileConflict).
            let error = resolve_metadata_resolved(&state, "1.21.1", &root, "official", &offline)
                .await
                .unwrap_err();
            let localized = crate::errors::expected(error);
            assert_eq!(localized.code, "version.offlineUnverified");
            assert_eq!(localized.params["id"], "1.21.1");
            assert_eq!(fs::read(&path).unwrap(), local_bytes);
            assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);

            // Offline with a cached manifest listing 1.21.1, but no verified profile copy yet ->
            // still version.offlineUnverified.
            let manifest = manifest_fixture(vec![json!({
                "id": "1.21.1",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
                "sha1": "0123456789abcdef0123456789abcdef01234567",
            })]);
            cache_manifest(&state, &manifest, false).await;
            let error = resolve_metadata_resolved(&state, "1.21.1", &root, "official", &offline)
                .await
                .unwrap_err();
            let localized = crate::errors::expected(error);
            assert_eq!(localized.code, "version.offlineUnverified");
            assert_eq!(localized.params["id"], "1.21.1");

            // Offline with a cached allowed manifest that lists other IDs but
            // not this standalone custom ID keeps the pre-existing error. The
            // offline code is only for an unknown listing or a listed vanilla ID.
            let custom_path = root.join("versions/custom-standalone/custom-standalone.json");
            fs::create_dir_all(custom_path.parent().unwrap()).unwrap();
            let custom_bytes =
                br#"{"id":"custom-standalone","mainClass":"com.example.CustomMain","libraries":[]}"#;
            fs::write(&custom_path, custom_bytes).unwrap();
            let error =
                resolve_metadata_resolved(&state, "custom-standalone", &root, "official", &offline)
                    .await
                    .unwrap_err();
            let localized = crate::errors::expected(error);
            assert_eq!(localized.code, "internal.unexpected");
            assert_ne!(localized.code, "version.offlineUnverified");
            assert!(
                localized
                    .detail
                    .as_deref()
                    .unwrap()
                    .contains("原版元数据候选均失败"),
                "{:?}",
                localized.detail
            );
            assert_eq!(fs::read(&custom_path).unwrap(), custom_bytes);

            // Online with an ID that is in no Mojang manifest and has no inheritsFrom ->
            // keeps existing behaviour (not offlineUnverified, not profileConflict).
            let online_server = TestServer::new(&[(
                "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                200,
                &manifest,
            )]);
            let online = online_server.resolver();
            let error = resolve_metadata_resolved(&state, "custom-standalone", &root, "official", &online)
                .await
                .unwrap_err();
            assert!(error.contains("此版本不在 Mojang 官方原版清单中"), "{error}");
            let localized = crate::errors::expected(error);
            assert_ne!(localized.code, "version.offlineUnverified");
            assert_ne!(localized.code, "version.profileConflict");
            assert_eq!(fs::read(&custom_path).unwrap(), custom_bytes);
            let scanned = scan_versions_with_data_dir(
                &Config {
                    game_directory: root.to_string_lossy().into_owned(),
                    ..Config::default()
                },
                Some(&state.data_dir),
            );
            let custom_entry = scanned.iter().find(|v| v.id == "custom-standalone").unwrap();
            assert!(!custom_entry.launchable);
            assert!(custom_entry
                .reason
                .as_deref()
                .unwrap()
                .contains("独立第三方版本缺少可验证的原版继承关系"));

            drop(online);
            drop(online_server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn fb_launch_other_launcher_damaged_loader_and_missing_generated_artifact_return_coded_errors() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("fb-launch-loader-errors");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");

            // Corrupt PCL/HMCL-named Fabric profile gets version.loaderReinstall without network calls.
            let fabric_path =
                root.join("versions/1.21.1-fabric-0.19.3/1.21.1-fabric-0.19.3.json");
            fs::create_dir_all(fabric_path.parent().unwrap()).unwrap();
            let damaged = br#"{"id":"1.21.1-fabric-0.19.3","inheritsFrom":"#;
            fs::write(&fabric_path, damaged).unwrap();
            let server = TestServer::new(&[]);
            let resolver = server.resolver();
            let error = resolve_metadata_resolved(
                &state,
                "1.21.1-fabric-0.19.3",
                &root,
                "official",
                &resolver,
            )
            .await
            .unwrap_err();
            let localized = crate::errors::expected(error);
            assert_eq!(localized.code, "version.loaderReinstall");
            assert_eq!(localized.params["id"], "1.21.1-fabric-0.19.3");
            assert_eq!(fs::read(&fabric_path).unwrap(), damaged);
            assert!(server.requests().is_empty());

            // Valid JSON with inheritsFrom but invalid mainClass on a known loader profile
            // also gets version.loaderReinstall.
            let invalid_main = br#"{"id":"1.21.1-fabric-0.19.3","inheritsFrom":"1.21.1","mainClass":"bad class!"}"#;
            fs::write(&fabric_path, invalid_main).unwrap();
            let error = resolve_metadata_resolved(
                &state,
                "1.21.1-fabric-0.19.3",
                &root,
                "official",
                &resolver,
            )
            .await
            .unwrap_err();
            let localized = crate::errors::expected(error);
            assert_eq!(localized.code, "version.loaderReinstall");
            assert_eq!(localized.params["id"], "1.21.1-fabric-0.19.3");

            // Missing installer-generated artifact (empty URL) gets version.loaderArtifactMissing.
            let generated = Download {
                path: root.join("libraries/net/minecraft/client/1.21.1-srg.jar"),
                url: String::new(),
                sha1: "0123456789abcdef0123456789abcdef01234567".into(),
                size: Some(12),
            };
            let error = ensure_download_with_source_and_control_resolved(
                state.client().unwrap(),
                Ok(None),
                &generated,
                "official",
                None,
                &resolver,
            )
            .await
            .unwrap_err();
            assert_eq!(
                crate::errors::expected(error).code,
                "version.loaderArtifactMissing"
            );

            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn malformed_loader_gets_reinstall_guidance_without_fetching_metadata() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("damaged-loader-profile");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let path = root
                .join("versions/fabric-loader-0.7-source-test/fabric-loader-0.7-source-test.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let damaged = br#"{"id":"fabric-loader-0.7-source-test","inheritsFrom":"#;
            fs::write(&path, damaged).unwrap();
            let server = TestServer::new(&[]);
            let resolver = server.resolver();
            let error = resolve_metadata_resolved(
                &state,
                "fabric-loader-0.7-source-test",
                &root,
                "official",
                &resolver,
            )
            .await
            .unwrap_err();
            let localized = crate::errors::expected(error);
            assert_eq!(localized.code, "version.loaderReinstall");
            assert_eq!(localized.params["id"], "fabric-loader-0.7-source-test");
            assert_eq!(fs::read(&path).unwrap(), damaged);
            assert!(server.requests().is_empty());
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn damaged_official_profile_keeps_original_when_the_response_fails_sha1() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("invalid-official-profile-fetch");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let canonical = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","type":"release","libraries":[],"arguments":{"game":["--demo"]}}"#;
            let damaged = &canonical[..canonical.len() - 6];
            let path = root.join("versions/source-test/source-test.json");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, damaged).unwrap();
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(canonical)),
            })]);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, br#"{"id":"wrong"}"#),
            ]);
            let resolver = server.resolver();
            let outcome = resolve_metadata_resolved(&state, "source-test", &root, "official", &resolver).await;
            assert!(outcome.unwrap_err().contains("SHA-1"));
            assert_eq!(fs::read(&path).unwrap(), damaged);
            assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
            assert_eq!(server.requests().len(), 2);
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn official_profile_publication_will_not_replace_a_new_destination() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("no-clobber-vanilla-profile");
            fs::create_dir_all(&directory).unwrap();
            let staged = directory.join("verified.json");
            let target = directory.join("version.json");
            fs::write(&staged, b"verified staged metadata").unwrap();
            fs::write(&target, b"user profile created before publication").unwrap();
            assert!(move_profile_to_vacant_path(&staged, &target).await.is_err());
            assert_eq!(
                fs::read(&target).unwrap(),
                b"user profile created before publication"
            );
            assert_eq!(fs::read(&staged).unwrap(), b"verified staged metadata");
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn launch_guard_c5_root_alias_rejects_version_directory_of_another_instance() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("c5-canonical-root");
            let state = source_test_state(&directory);
            let snapshot = state.snapshot().unwrap();
            let game = game_directory(&snapshot.config, "same-root", None).unwrap();
            fs::create_dir_all(&game).unwrap();
            state.games.fixture_running_directory(&game, Some("unrelated-instance-id"));
            let prepared = std::sync::atomic::AtomicBool::new(false);
            let task_id = state.control.reserve_launch("same-root", None).unwrap();
            let result = with_launch_preparation(&state, &task_id, "same-root", None, |_| async {
                prepared.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            }).await;
            assert!(result.is_err(), "a second launch must not prepare the active game directory");
            assert!(!prepared.load(std::sync::atomic::Ordering::SeqCst));
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn fb_adopt_2_an_unlaunchable_folder_is_blocked_before_launch_preparation() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("blocked-launch");
            let state = source_test_state(&directory);
            let root = PathBuf::from(state.snapshot().unwrap().config.game_directory.clone());
            let folder = root.join("versions/v");
            fs::create_dir_all(&folder).unwrap();
            state
                .update(|data| {
                    data.instances.push(Instance {
                        id: "blocked".into(),
                        name: "Blocked".into(),
                        version_id: "v".into(),
                        game_directory: folder.to_string_lossy().into_owned(),
                        game_folder: root.to_string_lossy().into_owned(),
                        kind: "version".into(),
                        isolated: true,
                        issue: Some("invalidMainClass".into()),
                        ..Default::default()
                    });
                    Ok(())
                })
                .unwrap();
            let task = state.control.reserve_launch("v", Some("blocked".to_string())).unwrap();
            let prepared = std::sync::atomic::AtomicBool::new(false);
            let result = with_launch_preparation(
                &state,
                &task,
                "v",
                Some("blocked"),
                |_| async {
                    prepared.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                },
            )
            .await
            .unwrap_err();
            assert_eq!(
                crate::errors::expected(result).code,
                "instance.launchBlocked"
            );
            assert!(!prepared.load(std::sync::atomic::Ordering::SeqCst));
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn n6_repairable_missing_base_and_client_jar_states_still_prepare_launch() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("repairable-launch");
            let state = source_test_state(&directory);
            let root = PathBuf::from(state.snapshot().unwrap().config.game_directory.clone());
            for issue in ["baseMissing", "clientJarMissing"] {
                let folder = root.join(format!("versions/{issue}"));
                fs::create_dir_all(&folder).unwrap();
                state
                    .update(|data| {
                        data.instances.push(Instance {
                            id: issue.into(),
                            name: issue.into(),
                            version_id: issue.into(),
                            game_directory: folder.to_string_lossy().into_owned(),
                            game_folder: root.to_string_lossy().into_owned(),
                            kind: "version".into(),
                            isolated: true,
                            issue: Some(issue.into()),
                            ..Instance::default()
                        });
                        Ok(())
                    })
                    .unwrap();
                let task = state.control.reserve_launch(issue, Some(issue.into())).unwrap();
                let prepared = std::sync::atomic::AtomicBool::new(false);
                with_launch_preparation(&state, &task, issue, Some(issue), |_| async {
                    prepared.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
                .await
                .unwrap_or_else(|error| panic!("{issue} must still repair: {error}"));
                assert!(prepared.load(std::sync::atomic::Ordering::SeqCst), "{issue}");
            }
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn n6_the_scan_reports_a_missing_vanilla_base_as_repairable() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("scan-base-missing");
            let state = source_test_state(&directory);
            let root = PathBuf::from(state.snapshot().unwrap().config.game_directory.clone());
            let write = |id: &str, profile: Value, jar: bool| {
                let folder = root.join(format!("versions/{id}"));
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join(format!("{id}.json")), profile.to_string()).unwrap();
                if jar {
                    fs::write(folder.join(format!("{id}.jar")), b"client").unwrap();
                }
            };
            // A PCL/HMCL instance whose vanilla base folder is not there.
            write("MyPack", json!({ "id": "MyPack", "inheritsFrom": "1.20.1" }), false);
            // A child whose base is present but has no client jar yet.
            write("1.21.1", json!({
                "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main", "libraries": []
            }), false);
            write("Child", json!({ "id": "Child", "inheritsFrom": "1.21.1" }), false);
            // A standalone vanilla folder missing its own jar.
            write("Lonely", json!({
                "id": "Lonely", "mainClass": "net.minecraft.client.main.Main", "libraries": []
            }), false);
            // A profile that cannot be read stays blocked.
            let broken = root.join("versions/Broken");
            fs::create_dir_all(&broken).unwrap();
            fs::write(broken.join("Broken.json"), b"{ not json").unwrap();

            let scanned = scan_versions_at_root(&root, "official", None);
            let code = |id: &str| {
                scanned
                    .iter()
                    .find(|version| version.id == id)
                    .and_then(|version| version.reason_code.clone())
            };
            assert_eq!(code("MyPack").as_deref(), Some("baseMissing"));
            assert_eq!(code("Child").as_deref(), Some("baseMissing"));
            assert_eq!(code("Lonely").as_deref(), Some("clientJarMissing"));
            assert_eq!(code("Broken").as_deref(), Some("metadataInvalid"));

            // The instance records built from the same scan carry the codes,
            // and a launch of the PCL/HMCL instance is not blocked: launch
            // preparation installs the base, as it did before.
            crate::instances::sync_version_instances(&state).unwrap();
            let snapshot = state.snapshot().unwrap();
            let record = |id: &str| {
                snapshot
                    .instances
                    .iter()
                    .find(|instance| instance.version_id == id)
                    .cloned()
                    .unwrap()
            };
            let pack = record("MyPack");
            assert_eq!(pack.issue.as_deref(), Some("baseMissing"));
            assert_eq!(record("Broken").issue.as_deref(), Some("metadataInvalid"));
            let task = state.control.reserve_launch("MyPack", Some(pack.id.clone())).unwrap();
            let prepared = std::sync::atomic::AtomicBool::new(false);
            with_launch_preparation(&state, &task, "MyPack", Some(&pack.id), |_| async {
                prepared.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            })
            .await
            .unwrap();
            assert!(prepared.load(std::sync::atomic::Ordering::SeqCst));
            let broken = record("Broken");
            let task = state.control.reserve_launch("Broken", Some(broken.id.clone())).unwrap();
            let blocked = with_launch_preparation(&state, &task, "Broken", Some(&broken.id), |_| async {
                Ok(())
            })
            .await
            .unwrap_err();
            assert_eq!(blocked, format!("{}metadataInvalid", crate::errors::INSTANCE_LAUNCH_BLOCKED_PREFIX));
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn launch_preparation_restarts_after_cancellation_and_finishes_failures() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("launch-task");
            let state = source_test_state(&directory);
            let root = PathBuf::from(state.snapshot().unwrap().config.game_directory);
            let version = root.join("versions/source-test");
            fs::create_dir_all(&version).unwrap();
            let client = b"verified cached client";
            let metadata = serde_json::to_vec(&json!({
                "id": "source-test", "mainClass": "net.minecraft.client.main.Main", "libraries": [],
                "downloads": {"client": {
                    "url": "https://piston-data.mojang.com/v1/objects/fixture/client.jar",
                    "sha1": format!("{:x}", Sha1::digest(client)), "size": client.len(),
                }}
            })).unwrap();
            fs::write(version.join("source-test.json"), &metadata).unwrap();
            fs::write(version.join("source-test.jar"), client).unwrap();
            cache_manifest(&state, &manifest_fixture(vec![json!({
                "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(&metadata)),
            })]), false).await;
            let cancelled = state.control.begin("install", "old", "Old").unwrap();
            state.control.cancel(&cancelled);
            state.control.finish(&cancelled, Some("cancelled"));
            for fail in [false, true, false] {
                let shared = &state;
                let task = state.control.reserve_launch("source-test", None).unwrap();
                let result = with_launch_preparation(&state, &task, "source-test", None, |snapshot| async move {
                    shared.control.checkpoint().await?;
                    let root = Path::new(&snapshot.config.game_directory);
                    let metadata = resolve_metadata_with_source(shared, "source-test", root, &snapshot.config.download_source).await?;
                    let download = download_from(&metadata["downloads"]["client"], root,
                        Some("versions/source-test/source-test.jar"))?;
                    assert!(!ensure_download_with_source_and_control(&shared, &download,
                        &snapshot.config.download_source, Some(&shared.control)).await?);
                    assert!(build_classpath(&metadata, root, "source-test")?.contains("source-test.jar"));
                    if fail { Err("preparation failed".to_owned()) } else { Ok(()) }
                }).await;
                assert_eq!(result.is_err(), fail);
                assert!(state.operation.try_lock().is_ok());
            }
            let jobs = state.control.list();
            assert_eq!(jobs.iter().map(|job| job.status.as_str()).collect::<Vec<_>>(),
                ["cancelled", "completed", "failed", "completed"]);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn h02_cancelling_queued_launch_does_not_touch_an_unrelated_install() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("launch-cancel");
            let state = source_test_state(&directory);
            let guard = state.operation.lock().await;
            let install = state
                .control
                .begin("install", "source-test", "Fixture install")
                .unwrap();
            let launch = state.control.reserve_launch("source-test", None).unwrap();
            {
                let request =
                    with_launch_preparation(&state, &launch, "source-test", None, |_| async {
                        Err::<(), _>("cancelled launch unexpectedly prepared".into())
                    });
                tokio::pin!(request);
                assert!(
                    tokio::time::timeout(Duration::from_millis(20), &mut request)
                        .await
                        .is_err()
                );
                state.control.cancel(&launch);
                let error = tokio::time::timeout(Duration::from_secs(2), &mut request)
                    .await
                    .expect("cancel must not wait for the install lock")
                    .unwrap_err();
                assert_eq!(error, crate::downloads::CANCELLED);
            }
            assert!(state.control.checkpoint().await.is_ok());
            assert!(state.operation.try_lock().is_err());
            let jobs = state.control.list();
            assert_eq!(
                (&jobs[0].id, jobs[0].status.as_str()),
                (&install, "running")
            );
            assert_eq!(
                (&jobs[1].id, jobs[1].status.as_str()),
                (&launch, "cancelled")
            );
            state.control.finish(&install, None);
            drop(guard);
            assert!(state
                .control
                .claim_launch(&launch, "source-test", None)
                .is_err());
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn launch_reservation_cannot_be_retargeted_or_replayed() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("launch-reservation");
            let state = source_test_state(&directory);
            let task = state.control.reserve_launch("source-test", None).unwrap();
            for (wrong_version, wrong_instance) in [
                ("other-version", None),
                ("source-test", Some("other-instance")),
            ] {
                let result = with_launch_preparation(
                    &state,
                    &task,
                    wrong_version,
                    wrong_instance,
                    |_| async { Ok(()) },
                )
                .await;
                assert_eq!(result.unwrap_err(), "任务不存在");
            }
            assert_eq!(state.control.list()[0].status, "queued");
            assert!(
                with_launch_preparation(&state, &task, "source-test", None, |_| async { Ok(()) })
                    .await
                    .is_ok()
            );
            assert!(
                with_launch_preparation(&state, &task, "source-test", None, |_| async { Ok(()) })
                    .await
                    .is_err()
            );
            assert_eq!(state.control.list()[0].status, "completed");
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn cancellation_after_validation_failure_matches_the_launch_task_outcome() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("launch-outcome");
            let state = source_test_state(&directory);
            for cancel in [false, true] {
                let task = state.control.reserve_launch("source-test", None).unwrap();
                let result = with_launch_preparation(&state, &task, "source-test", None, |_| async {
                    let failure = cancellable_account_check(&state.control, |_| async {
                        Err::<(), String>("profile timeout".into())
                    }).await;
                    // The user cancels during cleanup, after the last validation checkpoint.
                    if cancel {
                        state.control.cancel(&task);
                    }
                    failure
                }).await;
                let job = state.control.list().into_iter().find(|job| job.id == task).unwrap();
                let error = if cancel { crate::downloads::CANCELLED } else { "profile timeout" };
                assert_eq!(job.status, if cancel { "cancelled" } else { "failed" });
                assert_eq!(result.unwrap_err(), error);
                assert_eq!(job.error.as_deref(), Some(error));
            }
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn waiting_launch_uses_latest_snapshot_and_rejects_removed_instances() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("launch-snapshot");
            let state = source_test_state(&directory);
            state
                .update(|data| {
                    data.instances.push(Instance {
                        id: "instance".into(),
                        version_id: "source-test".into(),
                        ..Default::default()
                    });
                    Ok(())
                })
                .unwrap();
            {
                let guard = state.operation.lock().await;
                let task = state.control.reserve_launch("source-test", None).unwrap();
                let request =
                    with_launch_preparation(&state, &task, "source-test", None, |snapshot| async move {
                        Ok(snapshot.config.game_directory)
                    });
                tokio::pin!(request);
                assert!(
                    tokio::time::timeout(Duration::from_millis(30), &mut request)
                        .await
                        .is_err()
                );
                let new_root = directory.join("new-game").to_string_lossy().into_owned();
                state
                    .update(|data| {
                        data.config.game_directory = new_root.clone();
                        Ok(())
                    })
                    .unwrap();
                drop(guard);
                assert_eq!(request.await.unwrap(), new_root);
            }

            {
                let guard = state.operation.lock().await;
                let task = state.control.reserve_launch("source-test", Some("instance".into())).unwrap();
                let request =
                    with_launch_preparation(&state, &task, "source-test", Some("instance"), |_| async {
                        Ok(())
                    });
                tokio::pin!(request);
                assert!(
                    tokio::time::timeout(Duration::from_millis(30), &mut request)
                        .await
                        .is_err()
                );
                state
                    .update(|data| {
                        data.instances.clear();
                        Ok(())
                    })
                    .unwrap();
                drop(guard);
                assert!(request.await.unwrap_err().contains("实例不存在"));
            }
            assert_eq!(state.control.list().len(), 2);
            assert_eq!(state.control.list()[1].status, "failed");
            assert!(state.operation.try_lock().is_ok());
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn bmclapi_mapping_uses_exact_hosts_paths_and_queries() {
        for host in [
            "piston-meta.mojang.com",
            "piston-data.mojang.com",
            "launchermeta.mojang.com",
            "launcher.mojang.com",
        ] {
            assert_eq!(
                mapped_bmclapi_url(&format!("https://{host}/v1/packages/item.json?x=1&y=two"))
                    .unwrap(),
                "https://bmclapi2.bangbang93.com/v1/packages/item.json?x=1&y=two"
            );
        }
        let hash = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            mapped_bmclapi_url(&format!(
                "https://resources.download.minecraft.net/01/{hash}"
            ))
            .unwrap(),
            format!("https://bmclapi2.bangbang93.com/assets/01/{hash}")
        );
        assert_eq!(
            mapped_bmclapi_url(
                "https://libraries.minecraft.net/com/example/library/1.0/library-1.0.jar"
            )
            .unwrap(),
            "https://bmclapi2.bangbang93.com/libraries/com/example/library/1.0/library-1.0.jar"
        );
    }

    #[test]
    fn bmclapi_mapping_rejects_unsafe_or_unsupported_urls() {
        for url in [
            "not a url",
            "http://piston-meta.mojang.com/mc/game/version_manifest_v2.json",
            "https://piston-meta.mojang.com:444/mc/game/version_manifest_v2.json",
            "https://user:p%40ss@piston-meta.mojang.com/mc/game/version_manifest_v2.json",
            "https://piston-meta.mojang.com.evil.example/mc/game/version_manifest_v2.json",
            "https://maven.quiltmc.org/repository/release/org/quiltmc/example.jar",
            "https://resources.download.minecraft.net/not-an-object",
            "https://resources.download.minecraft.net/01/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "https://libraries.minecraft.net/",
        ] {
            assert!(mapped_bmclapi_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn download_candidates_follow_source_order_without_inventing_maven_mirrors() {
        let official = "https://piston-data.mojang.com/v1/objects/hash/client.jar";
        let mirror = "https://bmclapi2.bangbang93.com/v1/objects/hash/client.jar";
        let urls = |source| {
            download_url_candidates(official, source)
                .unwrap()
                .into_iter()
                .map(|candidate| candidate.url)
                .collect::<Vec<_>>()
        };
        assert_eq!(urls("official"), vec![official]);
        assert_eq!(urls("auto"), vec![official, mirror]);
        assert_eq!(urls("bmclapi"), vec![mirror, official]);
        assert!(download_url_candidates(official, "unknown").is_err());
        assert!(download_url_candidates(mirror, "official").is_err());

        let maven = "https://maven.quiltmc.org/repository/release/org/quiltmc/example.jar";
        for source in ["official", "auto", "bmclapi"] {
            let candidates = download_url_candidates(maven, source).unwrap();
            assert_eq!(candidates.len(), 1);
            assert_eq!(candidates[0].url, maven);
            assert!(!candidates[0].mirror);
        }
    }

    #[test]
    fn loader_mirror_mappings_use_exact_paths_and_source_order() {
        for (official, path) in [
            ("https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml", "/maven/net/minecraftforge/forge/maven-metadata.xml"),
            ("https://files.minecraftforge.net/maven/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar", "/maven/net/minecraftforge/forge/1.20.1-47.2.0/forge-1.20.1-47.2.0-installer.jar"),
            ("https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml", "/maven/net/neoforged/neoforge/maven-metadata.xml"),
            ("https://maven.fabricmc.net/net/fabricmc/fabric-loader/maven-metadata.xml", "/maven/net/fabricmc/fabric-loader/maven-metadata.xml"),
            ("https://meta.fabricmc.net/v2/versions/loader/1.20.1", "/fabric-meta/v2/versions/loader/1.20.1"),
            ("https://authlib-injector.yushi.moe/artifact/42/authlib-injector.jar", "/mirrors/authlib-injector/artifact/42/authlib-injector.jar"),
        ] {
            let mirror = format!("{BMCLAPI_ORIGIN}{path}");
            assert_eq!(mapped_bmclapi_url(official).unwrap(), mirror);
            let urls = |source| download_url_candidates(official, source).unwrap().into_iter().map(|candidate| candidate.url).collect::<Vec<_>>();
            assert_eq!(urls("official"), vec![official]);
            assert_eq!(urls("auto"), vec![official, mirror.as_str()]);
            assert_eq!(urls("bmclapi"), vec![mirror.as_str(), official]);
        }
        for official in [
            "https://maven.quiltmc.org/repository/release/org/quiltmc/example.jar",
            "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
            "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge",
        ] {
            assert!(mapped_bmclapi_url(official).is_err());
            assert_eq!(download_url_candidates(official, "bmclapi").unwrap().len(), 1);
        }
    }

    #[test]
    fn stale_mirror_list_checks_the_publisher_for_a_pinned_loader() {
        block_on(async {
            let url = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
            let mirror = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
            let publisher = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
            for (status, reply) in [(200, b"[2]".as_slice()), (500, b"offline".as_slice())] {
                let server = TestServer::new(&[(mirror, 200, b"[1]"), (publisher, status, reply)]);
                let result = fetch_loader_versions_resolved(
                    &crate::storage::test_client(), url, 4096, "bmclapi", &server.resolver(), None,
                    |versions| versions.contains(&2),
                    |bytes| serde_json::from_slice::<Vec<u8>>(bytes).map_err(|e| e.to_string()),
                ).await;
                assert_eq!(server.requests(), [mirror, publisher]);
                if status == 200 {
                    assert_eq!(result.unwrap().1, [2]);
                } else {
                    assert!(result.is_err(), "an unavailable publisher cannot disprove the pin");
                }
            }
        });
    }

    #[test]
    fn u0259_empty_mirror_metadata_falls_back_without_discarding_legitimate_empty_lists() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let official = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
            let mirror_route = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
            let official_route = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
            for (status, response, expected) in [(200, b"[1]".as_slice(), 1), (200, b"[]".as_slice(), 0), (500, b"unavailable".as_slice(), 0)] {
                let server = TestServer::new(&[(mirror_route, 200, b"[]"), (official_route, status, response)]);
                let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
                let (_, actual, candidate) = fetch_loader_versions_resolved(&client, official, 4096, "bmclapi", &server.resolver(), None, |_| true, |bytes| {
                    serde_json::from_slice::<Vec<u8>>(bytes).map_err(|error| error.to_string())
                }).await.unwrap();
                assert_eq!(actual.len(), expected);
                assert_eq!(candidate.mirror, status != 200);
                assert_eq!(server.requests(), vec![mirror_route, official_route]);
            }
        });
    }

    #[test]
    fn c8_loader_installs_use_the_strict_policy_even_for_mojang_libraries() {
        let mojang = "https://libraries.minecraft.net/com/example/lib/1.0/lib-1.0.jar";
        assert!(strict_loader_download(true, mojang), "a loader install must not use the permissive mirror client");
        assert!(!strict_loader_download(false, mojang), "ordinary game downloads keep their behaviour");
        assert!(strict_loader_download(false, "https://maven.minecraftforge.net/net/minecraftforge/forge/x.jar"));
        assert_eq!(candidate_label("https://maven.example.invalid/a.jar?sig=fixture-secret", true), "镜像（maven.example.invalid）");
        let label = candidate_label("https://libraries.minecraft.net/a.jar?sig=fixture-secret", false);
        assert!(!label.contains("fixture-secret") && !label.contains("a.jar"), "{label}");
    }

    #[test]
    fn c8_matching_digest_with_the_wrong_size_is_rejected() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let body = b"fixture bytes";
            let route = "/maven.minecraftforge.net/net/test/sized.jar";
            let server = TestServer::new(&[(route, 200, body)]);
            let dir = crate::instances::StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("vx-c8-size-{}", uuid::Uuid::new_v4()))).unwrap();
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let file = Download {
                path: dir.path().join("sized.jar"),
                sha1: format!("{:x}", Sha1::digest(body)),
                size: Some(body.len() as u64 + 1),
                url: "https://maven.minecraftforge.net/net/test/sized.jar".into(),
            };
            let resolver = server.resolver();
            let result = ensure_download_with_source_and_control_resolved(&client, Ok(None), &file, "official", None, &resolver).await;
            assert!(result.is_err(), "the declared size must be enforced even when the digest matches");
            assert!(!file.path.exists(), "nothing is published");
        });
    }

    #[test]
    fn c8_failed_candidates_never_put_the_url_query_in_the_error() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = TestServer::new(&[]);
            let dir = crate::instances::StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("vx-c8-errors-{}", uuid::Uuid::new_v4()))).unwrap();
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let file = Download {
                path: dir.path().join("lib.jar"),
                sha1: format!("{:x}", Sha1::digest(b"fixture")),
                size: Some(7),
                url: "https://libraries.minecraft.net/com/example/lib.jar?sig=fixture-secret".into(),
            };
            let resolver = server.resolver();
            let Err(error) = ensure_download_with_source_and_control_resolved(&client, Ok(Some(&client)), &file, "bmclapi", None, &resolver).await else {
                panic!("both candidates return 404");
            };
            assert!(!error.contains("fixture-secret") && !error.contains("sig="), "{error}");
            assert!(error.contains("libraries.minecraft.net"), "{error}");
        });
    }

    #[test]
    fn u0259_refused_mirror_fallback_persists_sanitized_warning() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let official = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
            let mirror_route = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
            let official_route = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
            let server = TestServer::new(&[
                (mirror_route, 403, b"fixture-private-upstream-detail"),
                (official_route, 200, b"[1]"),
            ]);
            let dir = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target/core-tests")
                    .join(uuid::Uuid::new_v4().to_string()),
            )
            .unwrap();
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let (_, versions, candidate) = fetch_loader_versions_resolved(
                &client, official, 4096, "bmclapi", &server.resolver(), Some(dir.path()),
                |_| true,
                |bytes| serde_json::from_slice::<Vec<u8>>(bytes).map_err(|error| error.to_string()),
            ).await.unwrap();
            assert_eq!(versions, [1]);
            assert!(!candidate.mirror);
            assert_eq!(server.requests(), vec![mirror_route, official_route]);
            let log = std::fs::read_to_string(dir.path().join("logs/launcher-current.log")).unwrap();
            let lines: Vec<_> = log.lines().collect();
            assert_eq!(lines.len(), 1);
            assert_eq!(lines[0].split_once(" [warn] ").unwrap().1,
                "BMCLAPI loader metadata rejected or unavailable; trying remaining sources");
        });
    }

    #[test]
    fn loader_mirror_rejects_invalid_metadata_and_falls_back_to_publisher() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let official = "https://meta.fabricmc.net/v2/versions/loader/1.20.1";
            let mirror_route = "/bmclapi2.bangbang93.com/fabric-meta/v2/versions/loader/1.20.1";
            let official_route = "/meta.fabricmc.net/v2/versions/loader/1.20.1";
            let expected = br#"[{"loader":{"version":"0.15.11"}}]"#;
            let server = TestServer::new(&[(mirror_route, 200, b"invalid metadata"), (official_route, 200, expected)]);
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let resolver = server.resolver();
            let (bytes, result, candidate) = fetch_bytes_candidates_resolved(
                &client, official, 4096, "bmclapi", &resolver, None,
                |bytes| {
                    let json = parse_json(bytes)?;
                    json[0]["loader"]["version"].as_str().map(str::to_owned).ok_or("fixture version missing".into())
                },
            ).await.unwrap();
            assert_eq!(bytes, expected);
            assert_eq!(result, "0.15.11");
            assert!(!candidate.mirror);
            assert_eq!(server.requests(), vec![mirror_route, official_route]);
        });
    }


    #[test]
    fn official_installer_sidecar_is_not_mappable_and_fails_closed() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let official = "https://maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar";
            let sidecar = format!("{official}.sha1");
            let official_sha = "/maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar.sha1";
            let mirror_sha = "/bmclapi2.bangbang93.com/maven/net/minecraftforge/fixture-installer.jar.sha1";
            let valid = format!("{:x}", Sha1::digest(b"fixture installer"));
            for source in ["official", "auto", "bmclapi"] {
                let urls = download_url_candidates(&sidecar, source).unwrap();
                assert_eq!(urls.len(), 1);
                assert_eq!(urls[0].url, sidecar);
                assert!(!urls[0].mirror);
            }
            assert!(mapped_bmclapi_url(&sidecar).is_err());
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            for (status, body, expected) in [(500, b"not available".as_slice(), false), (200, b"invalid digest", false), (200, valid.as_bytes(), true)] {
                let server = TestServer::new(&[(official_sha, status, body), (mirror_sha, 200, valid.as_bytes())]);
                let actual = fetch_official_installer_sha1_resolved(&client, official, &server.resolver()).await;
                if expected {
                    assert_eq!(actual.unwrap(), valid);
                } else {
                    assert!(actual.unwrap_err().contains("切换到官方源"));
                }
                assert_eq!(server.requests(), vec![official_sha]);
            }
            // The publisher has no installer of that version: that is said as it is, not as a mirror problem.
            let server = TestServer::new(&[(official_sha, 404, b"not found".as_slice()), (mirror_sha, 200, valid.as_bytes())]);
            let missing = fetch_official_installer_sha1_resolved(&client, official, &server.resolver()).await.unwrap_err();
            assert!(missing_on_service(&missing), "{missing}");
            assert_eq!(server.requests(), vec![official_sha]);
        });
    }

    #[test]
    fn loader_mirror_rejects_mismatched_installer_bytes_then_fetches_publisher_jar() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let official = "https://maven.neoforged.net/releases/net/neoforged/fixture-installer.jar";
            let sha_route = "/maven.neoforged.net/releases/net/neoforged/fixture-installer.jar.sha1";
            let official_route = "/maven.neoforged.net/releases/net/neoforged/fixture-installer.jar";
            let mirror_route = "/bmclapi2.bangbang93.com/maven/net/neoforged/fixture-installer.jar";
            let valid = b"unexecutable fixture A";
            let invalid = b"unexecutable fixture B";
            let digest = format!("{:x}", Sha1::digest(valid));
            let server = TestServer::new(&[(sha_route, 200, digest.as_bytes()), (mirror_route, 200, invalid), (official_route, 200, valid)]);
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let dir = crate::instances::StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("vx-c8-mirror-{}", uuid::Uuid::new_v4()))).unwrap();
            let resolver = server.resolver();
            let file = Download {
                path: dir.path().join("fixture-installer.jar"),
                sha1: fetch_official_installer_sha1_resolved(&client, official, &resolver).await.unwrap(),
                size: None,
                url: official.into(),
            };
            assert!(ensure_download_with_source_and_control_resolved(&client, Ok(None), &file, "bmclapi", None, &resolver).await.unwrap());
            assert_eq!(fs::read(&file.path).unwrap(), valid);
            assert_eq!(server.requests(), vec![sha_route, mirror_route, official_route]);
        });
    }

    #[test]
    fn a_file_the_service_does_not_have_is_told_apart_from_other_failures() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let route = "/meta.fabricmc.net/v2/versions/loader/1.21.1/0.0.1/profile/json";
            let url = "https://meta.fabricmc.net/v2/versions/loader/1.21.1/0.0.1/profile/json";
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            // Fabric answers 400 for a loader version it does not know; Quilt and the Maven servers 404.
            for (status, missing) in [(400, true), (404, true), (410, true), (403, false), (500, false), (502, false)] {
                let server = TestServer::new(&[(route, status, b"no loader version found for 0.0.1".as_slice())]);
                let error = fetch_bytes_once(&client, url, 1024, &server.resolver()).await.unwrap_err();
                assert_eq!(missing_on_service(&error), missing, "{status}: {error}");
            }
        });
        for other in ["元数据请求失败：error sending request", "下载失败（HTTP 404）", METADATA_TOO_LARGE, ""] {
            assert!(!missing_on_service(other), "{other}");
        }
    }

    #[test]
    fn official_installer_sidecar_rejects_cross_origin_response() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let official = "https://maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar";
            let official_sha = "/maven.minecraftforge.net/net/minecraftforge/fixture-installer.jar.sha1";
            let digest = format!("{:x}", Sha1::digest(b"fixture installer"));
            let other = TestServer::new(&[("/sidecar", 200, digest.as_bytes())]);
            let location = format!("http://{}/sidecar", other.address);
            let server = TestServer::new(&[(official_sha, 302, location.as_bytes())]);
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let error = fetch_official_installer_sha1_resolved(&client, official, &server.resolver()).await.unwrap_err();
            assert!(error.contains("SHA-1"));
            assert_eq!(server.requests(), vec![official_sha]);
            assert_eq!(other.requests(), vec!["/sidecar"]);
        });
    }

    #[test]
    fn mirror_file_redirects_require_https_443_and_no_credentials() {
        assert!(validate_mirror_file_redirect("https://bmclapi2.bangbang93.com/file").is_ok());
        assert!(validate_mirror_file_redirect("https://cdn.example/file").is_ok());
        for url in [
            "http://cdn.example/file",
            "https://cdn.example:444/file",
            "https://user@cdn.example/file",
            "https://cdn.example/file#fragment",
        ] {
            assert!(validate_mirror_file_redirect(url).is_err(), "{url}");
        }
    }

    #[test]
    fn manifest_requires_both_advertised_versions() {
        assert!(parse_manifest(&manifest_fixture(vec![])).is_err());
        let value = json!({
            "latest":{"release":"source-test","snapshot":"missing"},
            "versions":[{"id":"source-test","type":"release","url":"https://piston-meta.mojang.com/v.json","sha1":"a".repeat(40)}]
        });
        assert!(validate_manifest(&value).is_err());
    }

    #[test]
    fn advertised_manifest_versions_require_selectable_types() {
        let mut value = json!({
            "latest":{"release":"stable","snapshot":"stable"},
            "versions":[{"id":"stable","url":"https://piston-meta.mojang.com/stable.json","sha1":"a".repeat(40)}]
        });
        assert!(validate_manifest(&value).is_err(), "untyped release is not selectable");
        for kind in ["snapshot", "old_beta", "unknown"] {
            value["versions"][0]["type"] = json!(kind);
            assert!(validate_manifest(&value).is_err(), "{kind}");
        }
        value["versions"][0]["type"] = json!("release");
        assert!(validate_manifest(&value).is_ok(), "both IDs may refer to the latest release");
        value["latest"]["snapshot"] = json!("preview");
        value["versions"].as_array_mut().unwrap().push(json!({
            "id":"preview", "url":"https://piston-meta.mojang.com/preview.json", "sha1":"b".repeat(40)
        }));
        assert!(validate_manifest(&value).is_err());
        value["versions"][1]["type"] = json!("release");
        assert!(validate_manifest(&value).is_err());
        value["versions"][1]["type"] = json!("snapshot");
        assert!(validate_manifest(&value).is_ok());
    }

    #[test]
    fn manifest_schema_preserves_official_entry_urls() {
        let official = parse_json(&manifest_fixture(vec![json!({
            "id": "source-test",
            "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
            "sha1": "0123456789abcdef0123456789abcdef01234567",
        })]))
        .unwrap();
        assert!(validate_manifest(&official).is_ok());
        let mirrored = parse_json(&manifest_fixture(vec![json!({
            "id": "source-test",
            "url": "https://bmclapi2.bangbang93.com/v1/packages/source-test.json",
            "sha1": "0123456789abcdef0123456789abcdef01234567",
        })]))
        .unwrap();
        assert!(validate_manifest(&mirrored).is_err());
    }

    #[test]
    fn official_source_rebuilds_a_mirror_cache_chain_then_works_offline() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("source-switch");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let official = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[],"type":"release"}"#;
            let mirror = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[],"type":"snapshot"}"#;
            let manifest = |bytes: &[u8]| manifest_fixture(vec![json!({
                "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(bytes)),
            })]);
            let mirror_manifest = manifest(mirror);
            let server = TestServer::new(&[
                ("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror_manifest),
                ("/bmclapi2.bangbang93.com/v1/packages/source-test.json", 200, mirror),
            ]);
            official_metadata_with_resolver(&state, "source-test", &root, "bmclapi", &server.resolver()).await.unwrap();
            let address = server.address.clone();
            drop(server);
            let offline = |url: &str| TestServer::resolve(&address, url);
            for source in ["auto", "bmclapi"] {
                assert_eq!(official_metadata_with_resolver(&state, "source-test", &root, source, &offline)
                    .await.unwrap()["type"], "snapshot");
            }
            assert!(official_metadata_with_resolver(&state, "source-test", &root, "official", &offline).await.is_err());
            assert!(manifest_with_resolver(&state, "official", &offline).await.is_err());
            let official_manifest = manifest(official);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &official_manifest),
                ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, official),
            ]);
            assert_eq!(official_metadata_with_resolver(&state, "source-test", &root, "official", &server.resolver())
                .await.unwrap()["type"], "release");
            assert_eq!(server.requests().len(), 2);
            let address = server.address.clone();
            drop(server);
            let offline = |url: &str| TestServer::resolve(&address, url);
            assert_eq!(official_metadata_with_resolver(&state, "source-test", &root, "official", &offline)
                .await.unwrap()["type"], "release");
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn legacy_manifest_cache_has_unknown_origin_and_requires_official_revalidation() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("legacy-cache");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test", "url": "https://piston-meta.mojang.com/v1/packages/source-test.json",
                "sha1": format!("{:x}", Sha1::digest(metadata)),
            })]);
            fs::create_dir_all(root.join("versions/source-test")).unwrap();
            fs::write(root.join("versions/source-test/source-test.json"), metadata).unwrap();
            fs::write(state.data_dir.join("official-version-manifest.json"), manifest).unwrap();
            let server = TestServer::new(&[]);
            let address = server.address.clone();
            drop(server);
            let offline = |url: &str| TestServer::resolve(&address, url);
            for source in ["auto", "bmclapi"] {
                official_metadata_with_resolver(&state, "source-test", &root, source, &offline).await.unwrap();
                manifest_with_resolver(&state, source, &offline).await.unwrap();
            }
            assert!(official_metadata_with_resolver(&state, "source-test", &root, "official", &offline).await.is_err());
            assert!(manifest_with_resolver(&state, "official", &offline).await.is_err());
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn oversized_manifest_caches_are_ignored() {
        block_on(async {
            let dir = source_test_directory("oversized-cache");
            let state = source_test_state(&dir);
            let mut bytes = manifest_fixture(vec![json!({
                "id":"source-test","url":"https://piston-meta.mojang.com/version.json","sha1":"a".repeat(40)
            })]);
            bytes.resize(MAX_MANIFEST_BYTES as usize + 1, b' ');
            let file = manifest_cache_file(false);
            fs::write(dir.join(file), bytes).unwrap();
            let sync = read_manifest_cache_sync(&dir, file);
            let asynchronous = read_manifest_cache(&state, file).await;
            assert!(sync.is_none() && asynchronous.is_none());
            drop(state);
            fs::remove_dir_all(dir).unwrap();
        });
    }

    #[test]
    fn oversized_manifests_invalidate_the_preferred_source_in_every_fetch_path() {
        block_on(async {
            let directory = source_test_directory("oversized-manifest");
            let state = source_test_state(&directory);
            let limit = MAX_MANIFEST_BYTES + 1;
            let declared = Scripted::status(200).without_length().with_headers(vec![("Content-Length", limit.to_string())]);
            let streamed = Scripted::status(200).without_length().with_body(vec![b' '; limit]);
            let official = RangeServer::new(vec![declared.clone(), streamed, declared.clone(), declared]);
            let mirror = RangeServer::repeating(vec![Scripted::status(500)]);
            let resolver = two_servers(&official, &mirror);
            let mut stale = Vec::new();
            for path in ["declared", "streamed", "prefetch", "profile"] {
                *state.source_verdict.lock().await = Some(crate::source_select::rank(
                    Some(Duration::from_millis(10)), None, std::time::Instant::now(),
                ));
                match path {
                    "prefetch" => {
                        assert!(!is_official_id_in_allowed_manifests(
                            &state, "fixture", "auto", &resolver, None, &mut None,
                        ).await.unwrap());
                    }
                    "profile" => {
                        assert!(official_metadata_with_resolver(&state, "fixture", &directory, "auto", &resolver).await.is_err());
                    }
                    _ => {
                        let error = manifest_with_resolver(&state, "auto", &resolver).await.unwrap_err();
                        assert!(error.contains("元数据超出大小限制"), "{path}: {error}");
                    }
                }
                if state.source_verdict.lock().await.is_some() {
                    stale.push(path);
                }
            }
            drop(state);
            fs::remove_dir_all(directory).unwrap();
            assert_eq!(official.count(), 4);
            assert!(stale.is_empty(), "oversized manifest kept the previous verdict in {stale:?}");
        });
    }

    #[test]
    fn manifest_bad_json_falls_back_and_valid_cache_works_offline() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("manifest-cache");
            let state = source_test_state(&directory);
            let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": metadata_url,
                "sha1": "0123456789abcdef0123456789abcdef01234567",
            })]);
            let server = TestServer::new(&[
                (
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    200,
                    b"{not json",
                ),
                (
                    "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                    200,
                    &manifest,
                ),
            ]);
            let resolver = server.resolver();
            *state.source_verdict.lock().await = Some(crate::source_select::rank(
                Some(Duration::from_millis(10)), None, std::time::Instant::now(),
            ));
            let value = manifest_with_resolver(&state, "auto", &resolver)
                .await
                .unwrap();
            assert!(state.source_verdict.lock().await.is_none(), "a bad manifest invalidates the preferred source");
            assert_eq!(value["versions"][0]["url"], metadata_url);
            assert_eq!(
                server.requests(),
                vec![
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                ]
            );
            assert_eq!(
                fs::read(state.data_dir.join("version-manifest-bmclapi.json")).unwrap(),
                manifest
            );
            let address = server.address.clone();
            drop(resolver);
            drop(server);
            let offline_resolver = |url: &str| TestServer::resolve(&address, url);
            let cached = manifest_with_resolver(&state, "auto", &offline_resolver)
                .await
                .unwrap();
            assert_eq!(cached["versions"][0]["url"], metadata_url);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn official_metadata_hash_failure_falls_back_without_changing_expected_hash() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("metadata-hash");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
            let manifest = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": metadata_url,
                "sha1": format!("{:x}", Sha1::digest(metadata)),
            })]);
            let server = TestServer::new(&[
                (
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    200,
                    &manifest,
                ),
                (
                    "/piston-meta.mojang.com/v1/packages/source-test.json",
                    200,
                    br#"{"id":"wrong","mainClass":"net.minecraft.client.main.Main"}"#,
                ),
                (
                    "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
                    200,
                    metadata,
                ),
            ]);
            let resolver = server.resolver();
            let resolved = official_metadata_with_resolver(
                &state,
                "source-test",
                &root,
                "auto",
                &resolver,
            )
            .await
            .unwrap();
            assert_eq!(resolved["id"], "source-test");
            assert_eq!(
                server.requests(),
                vec![
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    "/piston-meta.mojang.com/v1/packages/source-test.json",
                    "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
                ]
            );
            assert_eq!(
                fs::read(root.join("versions/source-test/source-test.json")).unwrap(),
                metadata
            );
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn official_metadata_missing_version_uses_next_manifest_candidate() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("metadata-missing");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
            let present = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": metadata_url,
                "sha1": format!("{:x}", Sha1::digest(metadata)),
            })]);
            let missing = manifest_fixture(vec![json!({
                "id": "other", "url": "https://piston-meta.mojang.com/other.json", "sha1": "a".repeat(40)
            })]);
            let server = TestServer::new(&[
                (
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    200,
                    &missing,
                ),
                (
                    "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                    200,
                    &present,
                ),
                (
                    "/piston-meta.mojang.com/v1/packages/source-test.json",
                    200,
                    metadata,
                ),
            ]);
            let resolver = server.resolver();
            official_metadata_with_resolver(&state, "source-test", &root, "auto", &resolver)
                .await
                .unwrap();
            assert_eq!(
                server.requests(),
                vec![
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                    "/piston-meta.mojang.com/v1/packages/source-test.json",
                ]
            );
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn java_index_cannot_replace_a_publisher_digest_and_mirror_first_stays_local() {
        block_on(async {
            let directory = source_test_directory("runtime-index");
            let state = source_test_state(&directory);
            let make_index = |hash: &str, url: Option<&str>| {
                serde_json::to_vec(&json!({"windows-x64":{"java-runtime-gamma":[{
                    "version":{"name":"17.0.1"}, "manifest":{"sha1":hash.repeat(40),"url":url}
                }]}})).unwrap()
            };
            let official = make_index("a", None);
            let mirror = make_index("b", Some("https://piston-meta.mojang.com/fixture.json"));
            let path = reqwest::Url::parse(JAVA_RUNTIME_INDEX).unwrap().path().to_owned();
            let official_path = format!("/piston-meta.mojang.com{path}");
            let mirror_path = format!("/bmclapi2.bangbang93.com{path}");
            for source in ["auto", "bmclapi"] {
                let server = TestServer::new(&[(&official_path, 200, &official), (&mirror_path, 200, &mirror)]);
                let result = java_runtime_index(&state, "java-runtime-gamma", source, &server.resolver()).await;
                if source == "auto" {
                    assert!(result.unwrap_err().contains("SHA-1"));
                    assert_eq!(server.requests(), [official_path.as_str(), mirror_path.as_str()]);
                } else {
                    assert_eq!(result.unwrap()["manifest"]["sha1"], "b".repeat(40));
                    assert_eq!(server.requests(), [mirror_path.as_str()]);
                }
            }
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn verified_library_sidecar_survives_restart_for_an_unchanged_profile() {
        block_on(async {
            let directory = source_test_directory("verified-sidecar");
            let state = source_test_state(&directory);
            let config = state.snapshot().unwrap().config;
            let game = Path::new(&config.game_directory);
            let library = json!({"name":"org.example:demo:1","url":"https://maven.fabricmc.net/"});
            let profile = game.join("versions/custom/custom.json");
            let bytes = serde_json::to_vec(&json!({
                "id":"custom", "inheritsFrom":"fixture", "mainClass":"group.Main", "libraries":[library]
            })).unwrap();
            fs::create_dir_all(profile.parent().unwrap()).unwrap();
            fs::write(&profile, &bytes).unwrap();
            let parent = serde_json::to_vec(&json!({
                "id":"fixture", "mainClass":"net.minecraft.client.main.Main", "libraries":[],
                "downloads":{"client":{"url":"https://piston-data.mojang.com/client.jar",
                    "size":6,"sha1":format!("{:x}", Sha1::digest(b"client"))}}
            })).unwrap();
            let manifest = manifest_fixture(vec![json!({
                "id":"fixture", "url":"https://piston-meta.mojang.com/fixture.json",
                "sha1":format!("{:x}", Sha1::digest(&parent))
            })]);
            let hash = format!("{:x}", Sha1::digest(b"demo"));
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &manifest),
                ("/piston-meta.mojang.com/fixture.json", 200, &parent),
                ("/piston-data.mojang.com/client.jar", 200, b"client"),
                ("/maven.fabricmc.net/org/example/demo/1/demo-1.jar.sha1", 200, hash.as_bytes()),
                ("/maven.fabricmc.net/org/example/demo/1/demo-1.jar", 200, b"demo"),
            ]);
            install_with_effective_source_resolved(&state, None, "custom", &config, "official", &server.resolver()).await.unwrap();
            assert_eq!(fs::read(profile).unwrap(), bytes);
            drop(state);
            let state = source_test_state(&directory);
            let libraries = game.join("libraries");
            let offline = |_: &str| String::new();
            let cached = library_download_with_source_resolved(&state, &library, &libraries, "official", &offline)
                .await.expect("verified library should need no second sidecar request").unwrap();
            assert_eq!(cached.sha1, hash);
            let (staged, pending) = resolve_library_download(
                &state, &library, &directory.join("stage/libraries"), Some(&libraries), "official", &offline,
            ).await.unwrap().unwrap();
            assert_eq!(staged.sha1, hash);
            assert!(pending.is_none());
            let mut changed = library.clone();
            changed["sha1"] = "a".repeat(40).into();
            assert_eq!(library_download(&state, &changed, &libraries).await.unwrap().unwrap().sha1, "a".repeat(40));
            changed = library.clone();
            changed["url"] = "https://libraries.minecraft.net/".into();
            assert!(library_download_with_source_resolved(&state, &changed, &libraries, "official", &offline).await.is_err());
            changed = library.clone();
            changed["name"] = "org.example:other:1".into();
            changed["downloads"] = json!({"artifact":{"path":"org/example/demo/1/demo-1.jar"}});
            assert!(library_download_with_source_resolved(&state, &changed, &libraries, "official", &offline).await.is_err());
            fs::write(cached.path, b"bad!").unwrap();
            assert!(library_download_with_source_resolved(&state, &library, &libraries, "official", &offline).await.is_err());
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn library_sidecar_uses_one_digest_for_every_artifact_candidate() {
        block_on(async {
            let directory = source_test_directory("sidecar-publisher");
            let state = source_test_state(&directory);
            let library = json!({"name":"org.example:demo:1"});
            let publisher = "/libraries.minecraft.net/org/example/demo/1/demo-1.jar.sha1";
            let mirror = "/bmclapi2.bangbang93.com/libraries/org/example/demo/1/demo-1.jar.sha1";
            let official_hash = format!("{:x}", Sha1::digest(b"official"));
            let mirror_hash = format!("{:x}", Sha1::digest(b"mirror"));
            let official_jar = publisher.trim_end_matches(".sha1");
            let mirror_jar = mirror.trim_end_matches(".sha1");
            for source in ["auto", "bmclapi"] {
                let server = TestServer::new(&[
                    (publisher, 200, official_hash.as_bytes()), (mirror, 200, mirror_hash.as_bytes()),
                    (official_jar, 404, b""), (mirror_jar, 200, b"mirror"),
                ]);
                let jar = library_download_with_source_resolved(&state, &library, &directory, source, &server.resolver())
                    .await.unwrap().unwrap();
                let result = ensure_download_with_source_and_control_resolved(
                    state.client().unwrap(), state.mirror_client().map(Some), &jar, source, None, &server.resolver(),
                ).await;
                if source == "auto" {
                    assert_eq!(jar.sha1, official_hash);
                    assert!(result.unwrap_err().contains("SHA-1"));
                    assert!(!jar.path.exists());
                    assert_eq!(server.requests(), [publisher, official_jar, mirror_jar]);
                } else {
                    assert_eq!(jar.sha1, mirror_hash);
                    assert!(result.unwrap());
                    assert_eq!(server.requests(), [mirror, mirror_jar]);
                }
            }
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn prefetched_parent_digest_survives_an_unusable_publisher_url() {
        block_on(async {
            let directory = source_test_directory("prefetched-publisher");
            let state = source_test_state(&directory);
            fs::create_dir_all(directory.join("versions/child")).unwrap();
            fs::write(directory.join("versions/child/child.json"), br#"{"id":"child","inheritsFrom":"fixture"}"#).unwrap();
            let bytes = br#"{"id":"fixture","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let publisher = manifest_fixture(vec![json!({"id":"fixture", "sha1":"a".repeat(40)})]);
            let mirror = manifest_fixture(vec![json!({
                "id":"fixture","url":"https://piston-meta.mojang.com/v1/packages/fixture.json",
                "sha1":format!("{:x}", Sha1::digest(bytes))
            })]);
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &publisher),
                ("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror),
                ("/piston-meta.mojang.com/v1/packages/fixture.json", 200, bytes),
            ]);
            let error = resolve_metadata_resolved(&state, "child", &directory, "auto", &server.resolver()).await.unwrap_err();
            assert!(error.contains("SHA-1"), "{error}");
            assert_eq!(server.requests().len(), 2);
            assert!(!directory.join(manifest_cache_file(true)).exists());
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn validated_official_manifest_can_refresh_a_stale_digest() {
        block_on(async {
            let dir = source_test_directory("publisher-refresh");
            let state = source_test_state(&dir);
            let bytes = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let manifest = |sha1: String| manifest_fixture(vec![json!({
                "id":"source-test","url":"https://piston-meta.mojang.com/v1/packages/source-test.json","sha1":sha1
            })]);
            let fresh = manifest(format!("{:x}", Sha1::digest(bytes)));
            cache_manifest(&state, &manifest("a".repeat(40)), false).await;
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &fresh),
                ("/piston-meta.mojang.com/v1/packages/source-test.json", 200, bytes),
            ]);
            official_metadata_with_resolver(&state, "source-test", &dir, "official", &server.resolver()).await.unwrap();
            assert_eq!(fs::read(dir.join(manifest_cache_file(false))).unwrap(), fresh);
            drop(state);
            fs::remove_dir_all(dir).unwrap();
        });
    }

    #[test]
    fn incomplete_publisher_cache_keeps_its_digest_but_cannot_supply_the_catalog() {
        block_on(async {
            let directory = source_test_directory("incomplete-publisher");
            let state = source_test_state(&directory);
            let bytes = br#"{"id":"fixture","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let mirror = manifest_fixture(vec![json!({
                "id":"fixture","type":"release","url":"https://piston-meta.mojang.com/v1/packages/fixture.json",
                "sha1":format!("{:x}", Sha1::digest(bytes))
            })]);
            let mut publisher = parse_json(&mirror).unwrap();
            publisher["latest"]["snapshot"] = json!("missing");
            let incomplete_refresh = serde_json::to_vec(&publisher).unwrap();
            publisher["versions"][0]["sha1"] = json!("a".repeat(40));
            fs::write(directory.join(manifest_cache_file(false)), publisher.to_string()).unwrap();
            fs::write(directory.join(manifest_cache_file(true)), &mirror).unwrap();
            fs::create_dir_all(directory.join("versions/fixture")).unwrap();
            fs::write(directory.join("versions/fixture/fixture.json"), bytes).unwrap();
            let manifests = read_cached_manifests_sync(&directory, "bmclapi");
            assert!(verify_bytes_against_manifests(bytes, "fixture", &manifests).is_none());
            let offline = TestServer::new(&[]);
            for source in ["official", "bmclapi"] {
                assert!(manifest_with_resolver(&state, source, &offline.resolver()).await.is_err());
            }
            let server = TestServer::new(&[("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror)]);
            let error = official_metadata_with_resolver(&state, "fixture", &directory, "bmclapi", &server.resolver()).await.unwrap_err();
            assert!(error.contains("SHA-1"), "{error}");

            // Looking up an unknown child can prefetch an incomplete publisher response.
            // Only a validated refresh can supersede the parent's disk pin.
            fs::create_dir_all(directory.join("versions/child")).unwrap();
            fs::write(directory.join("versions/child/child.json"), br#"{"id":"child","inheritsFrom":"fixture"}"#).unwrap();
            let server = TestServer::new(&[
                ("/piston-meta.mojang.com/mc/game/version_manifest_v2.json", 200, &incomplete_refresh),
                ("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror),
            ]);
            let error = resolve_metadata_resolved(&state, "child", &directory, "auto", &server.resolver()).await.unwrap_err();
            assert!(error.contains("SHA-1"), "{error}");
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn cached_publisher_digest_wins_even_with_mirror_first() {
        block_on(async {
            let directory = source_test_directory("cached-publisher");
            let state = source_test_state(&directory);
            let bytes = br#"{"id":"fixture","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let make_manifest = |digest: String| manifest_fixture(vec![json!({
                "id":"fixture","url":"https://piston-meta.mojang.com/v1/packages/fixture.json","sha1":digest
            })]);
            let mirror = make_manifest(format!("{:x}", Sha1::digest(bytes)));
            fs::write(directory.join(manifest_cache_file(false)), make_manifest("a".repeat(40))).unwrap();
            fs::write(directory.join(manifest_cache_file(true)), &mirror).unwrap();
            fs::create_dir_all(directory.join("versions/fixture")).unwrap();
            fs::write(directory.join("versions/fixture/fixture.json"), bytes).unwrap();
            let manifests = read_cached_manifests_sync(&directory, "bmclapi");
            assert!(verify_bytes_against_manifests(bytes, "fixture", &manifests).is_none());
            let offline = TestServer::new(&[]);
            let cached = manifest_with_resolver(&state, "bmclapi", &offline.resolver()).await.unwrap();
            assert_eq!(cached["versions"][0]["sha1"], "a".repeat(40));
            let server = TestServer::new(&[("/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json", 200, &mirror)]);
            let error = official_metadata_with_resolver(&state, "fixture", &directory, "bmclapi", &server.resolver()).await.unwrap_err();
            assert!(error.contains("SHA-1"));
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn metadata_candidates_never_borrow_a_hash_from_another_manifest_chain() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("metadata-chain");
            let state = source_test_state(&directory.join("data"));
            let root = directory.join("game");
            let metadata = br#"{"id":"source-test","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#;
            let metadata_url = "https://piston-meta.mojang.com/v1/packages/source-test.json";
            let wrong = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": metadata_url,
                "sha1": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            })]);
            let correct = manifest_fixture(vec![json!({
                "id": "source-test",
                "url": metadata_url,
                "sha1": format!("{:x}", Sha1::digest(metadata)),
            })]);
            let server = TestServer::new(&[
                (
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    200,
                    &wrong,
                ),
                (
                    "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                    200,
                    &correct,
                ),
                (
                    "/piston-meta.mojang.com/v1/packages/source-test.json",
                    200,
                    metadata,
                ),
                (
                    "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
                    200,
                    metadata,
                ),
            ]);
            let resolver = server.resolver();
            let error = official_metadata_with_resolver(&state, "source-test", &root, "auto", &resolver)
                .await
                .unwrap_err();
            assert!(error.contains("SHA-1"));
            assert!(!root.join("versions/source-test/source-test.json").exists());
            assert!(!state.data_dir.join(manifest_cache_file(true)).exists());
            assert_eq!(
                server.requests(),
                vec![
                    "/piston-meta.mojang.com/mc/game/version_manifest_v2.json",
                    "/piston-meta.mojang.com/v1/packages/source-test.json",
                    "/bmclapi2.bangbang93.com/v1/packages/source-test.json",
                    "/bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json",
                ]
            );
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn file_candidates_verify_before_commit_and_reuse_valid_cache() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = source_test_directory("file-cache");
            fs::create_dir_all(&directory).unwrap();
            let state = source_test_state(&directory.join("data"));
            let good = b"right!";
            let wrong = b"wrong!";
            let server = TestServer::new(&[
                ("/libraries.minecraft.net/fixtures/client.jar", 200, wrong),
                (
                    "/bmclapi2.bangbang93.com/libraries/fixtures/client.jar",
                    200,
                    good,
                ),
                ("/libraries.minecraft.net/fixtures/rejected.jar", 200, wrong),
                (
                    "/bmclapi2.bangbang93.com/libraries/fixtures/rejected.jar",
                    200,
                    wrong,
                ),
            ]);
            let resolver = server.resolver();
            let file = Download {
                path: directory.join("client.jar"),
                url: "https://libraries.minecraft.net/fixtures/client.jar".into(),
                sha1: format!("{:x}", Sha1::digest(good)),
                size: Some(6),
            };
            assert!(ensure_download_with_source_and_control_resolved(
                state.client().unwrap(),
                state.mirror_client().map(Some),
                &file,
                "auto",
                None,
                &resolver,
            )
            .await
            .unwrap());
            assert_eq!(fs::read(&file.path).unwrap(), good);
            assert!(!ensure_download_with_source_and_control_resolved(
                state.client().unwrap(),
                state.mirror_client().map(Some),
                &file,
                "auto",
                None,
                &resolver,
            )
            .await
            .unwrap());
            assert_eq!(server.requests().len(), 2);

            let rejected = Download {
                path: directory.join("rejected.jar"),
                url: "https://libraries.minecraft.net/fixtures/rejected.jar".into(),
                sha1: file.sha1.clone(),
                size: Some(6),
            };
            fs::write(&rejected.path, b"old!!!").unwrap();
            assert!(ensure_download_with_source_and_control_resolved(
                state.client().unwrap(),
                state.mirror_client().map(Some),
                &rejected,
                "bmclapi",
                None,
                &resolver,
            )
            .await
            .is_err());
            assert_eq!(fs::read(&rejected.path).unwrap(), b"old!!!");
            assert_eq!(
                server.requests(),
                vec![
                    "/libraries.minecraft.net/fixtures/client.jar",
                    "/bmclapi2.bangbang93.com/libraries/fixtures/client.jar",
                    "/bmclapi2.bangbang93.com/libraries/fixtures/rejected.jar",
                    "/libraries.minecraft.net/fixtures/rejected.jar",
                ]
            );
            let unhashed = Download {
                path: directory.join("unhashed.jar"),
                sha1: "invalid".into(),
                ..rejected
            };
            assert!(ensure_download_with_source_and_control_resolved(
                state.client().unwrap(),
                state.mirror_client().map(Some),
                &unhashed,
                "bmclapi",
                None,
                &resolver,
            )
            .await
            .is_err());
            assert_eq!(server.requests().len(), 4);
            drop(resolver);
            drop(server);
            drop(state);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn mojang_rules_follow_last_matching_action_and_feature_flags() {
        assert!(rules_allow(None));
        assert!(!rules_allow(Some(
            &json!([{ "action":"allow", "os":{"name":"linux"} }])
        )));
        assert!(rules_allow(Some(
            &json!([{ "action":"allow" }, {"action":"disallow", "os":{"name":"osx"}}])
        )));
        assert!(!rules_allow(Some(
            &json!([{ "action":"allow", "features":{"is_demo_user":true} }])
        )));
        assert!(rules_allow(Some(
            &json!([{ "action":"allow", "features":{"is_demo_user":false} }])
        )));
    }
    fn legacy_wrapper_java(version: &str) -> Value {
        json!({
            "_launcherBaseId": "1.12.2",
            "mainClass": "net.minecraft.launchwrapper.Launch",
            "libraries": [{"name": format!("net.minecraft:launchwrapper:{version}")}],
            "javaVersion": {"majorVersion": 8}
        })
    }

    fn java_fixture(major: u32, is_64bit: bool) -> JavaRuntime {
        JavaRuntime {
            path: format!("C:/java/{major}/{}/bin/java.exe", if is_64bit { "x64" } else { "x86" }),
            major,
            version: major.to_string(),
            is_64bit,
        }
    }

    #[test]
    fn u0826_launchwrapper_forge_1_12_2_caps_at_8() {
        let mut metadata = legacy_wrapper_java("1.12");
        let c = java_constraint(&metadata, Some("forge"));
        assert_eq!(c.hard_max, Some(8));
        assert_eq!(c.min, 8);
        assert_eq!(java_constraint(&metadata, None).hard_max, Some(8));

        for version in ["1.13", "1.13.0", "1.20", "garbage"] {
            assert_eq!(java_constraint(&legacy_wrapper_java(version), Some("forge")).hard_max, None);
        }
        metadata["mainClass"] = json!("net.fabricmc.loader.impl.launch.knot.KnotClient");
        assert_eq!(java_constraint(&metadata, Some("fabric")).hard_max, None);

        metadata = legacy_wrapper_java("1.12");
        metadata["libraries"] = json!([{"name": "example:launchwrapper:1.12"}]);
        assert_eq!(java_constraint(&metadata, Some("forge")).hard_max, None);
        metadata["libraries"] = json!([]);
        assert_eq!(java_constraint(&metadata, Some("forge")).hard_max, None);

        // An explicit extension or classifier names the same artifact version.
        for version in ["1.12@jar", "1.12:client", "1.12:client@jar"] {
            assert_eq!(java_constraint(&legacy_wrapper_java(version), None).hard_max, Some(8), "{version}");
        }
        assert_eq!(java_constraint(&legacy_wrapper_java("1.13@jar"), None).hard_max, None);
    }

    #[test]
    fn u0826_pick_java_rejects_too_new_for_launchwrapper() {
        let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
        let runtimes = [java_fixture(21, true), java_fixture(17, true), java_fixture(17, false)];
        let error = pick_java(&runtimes, &c).unwrap_err().to_string();
        assert!(error.contains("LaunchWrapper") && error.contains("Java 8"), "{error}");
        assert!(error.contains("17、21") && error.contains("自动准备 Java"), "{error}");
        assert_eq!(pick_java(&[java_fixture(8, true), runtimes[0].clone()], &c).unwrap().major, 8);
    }

    #[test]
    fn u0826_explicit_java_above_hard_max_and_below_minimum_is_error() {
        let explicit = java_fixture(17, true);
        let compatible = java_fixture(8, true);
        let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
        let error = pick_configured_java(&[compatible, explicit.clone()], &explicit.path, &c)
            .unwrap_err().to_string();
        assert!(error.contains("Java 8") && error.contains("Java 17"), "{error}");
        assert!(error.contains("清空 Java 路径") && error.contains("LaunchWrapper"), "{error}");

        let modern = java_constraint(&json!({"javaVersion":{"majorVersion":21}}), None);
        let error = pick_configured_java(&[explicit.clone()], &explicit.path, &modern)
            .unwrap_err().to_string();
        assert!(error.contains("Java 21") && error.contains("Java 17"), "{error}");
        assert!(pick_configured_java(&[explicit], "C:/missing/java.exe", &c).is_err());
    }

    #[test]
    fn c5_pinned_java_errors_name_the_setting_that_holds_the_pin() {
        let explicit = java_fixture(17, true);
        let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
        let error = pick_configured_java(&[explicit.clone()], &explicit.path, &c).unwrap_err().to_string();
        assert!(error.contains("使用旧版 LaunchWrapper 的版本需要"), "{error}");
        let instance = name_java_pin_source(error.clone(), true);
        assert!(instance.contains("请清空实例设置中的 Java 路径"), "{instance}");
        let global = name_java_pin_source(error, false);
        assert!(global.contains("“设置 › Java”中清空 Java 路径"), "{global}");
        let missing = pick_configured_java(&[], "C:/missing/java.exe", &c).unwrap_err().to_string();
        assert!(name_java_pin_source(missing, true).starts_with("实例设置中的 Java 路径无效"));
    }

    #[test]
    fn a_java_that_does_not_fit_says_which_one_is_needed_and_where_it_is_set() {
        let seventeen = java_fixture(17, true);
        let old = java_constraint(&legacy_wrapper_java("1.8.9"), Some("forge"));
        let modern = java_constraint(&json!({"javaVersion":{"majorVersion":21}}), None);
        let shown = |error: JavaMismatch, pinned| {
            let error = crate::errors::expected(name_java_pin_source(error.to_string(), pinned));
            (error.code, serde_json::to_value(error.params).unwrap())
        };
        let runtimes = [seventeen.clone()];
        assert_eq!(shown(pick_java(&runtimes, &old).unwrap_err(), false),
            ("java.missing".into(), json!({"java":"8"})));
        assert_eq!(shown(pick_java(&[], &modern).unwrap_err(), false),
            ("java.missing".into(), json!({"java":"21+"})));
        for (pinned, wrong, invalid) in [
            (false, "java.wrongVersion", "java.pathInvalid"),
            (true, "java.instanceWrongVersion", "java.instancePathInvalid"),
        ] {
            assert_eq!(shown(pick_configured_java(&runtimes, &seventeen.path, &old).unwrap_err(), pinned),
                (wrong.into(), json!({"java":"8", "selected":"17"})));
            assert_eq!(shown(pick_configured_java(&[], "C:/missing/java.exe", &old).unwrap_err(), pinned),
                (invalid.into(), json!({})));
        }
    }

    #[test]
    fn u0826_forge_preference_and_warning_do_not_block_a_pinned_runtime() {
        let metadata = json!({"_launcherBaseId":"1.18.2", "javaVersion":{"majorVersion":17}});
        let c = java_constraint(&metadata, Some("forge"));
        let high = java_fixture(21, true);
        let runtimes = [high.clone(), java_fixture(17, true)];
        assert_eq!(c.preferred_max, Some(17));
        assert_eq!(c.hard_max, None);
        assert_eq!(pick_java(&runtimes, &c).unwrap().major, 17);
        let explicit = pick_configured_java(&runtimes, &high.path, &c).unwrap();
        assert_eq!(explicit.major, 21);
        let warning = java_preference_warning(&explicit, &c).unwrap();
        assert!(warning.contains("Forge") && warning.contains("Java 17") && warning.contains("Java 21"));
        assert!(java_preference_warning(&runtimes[1], &c).is_none());
        assert_eq!(pick_java(&[high], &java_constraint(&metadata, None)).unwrap().major, 21);

        let overridden_min = json!({"_launcherBaseId":"1.18.2", "javaVersion":{"majorVersion":21}});
        let c = java_constraint(&overridden_min, Some("forge"));
        let picked = pick_java(&[java_fixture(21, true)], &c).unwrap();
        let warning = java_preference_warning(&picked, &c).unwrap();
        assert!(warning.contains("Java 17") && warning.contains("元数据至少要求 Java 21"), "{warning}");
    }

    #[test]
    fn u0826_modern_neoforge_fabric_and_vanilla_remain_compatible() {
        let modern = json!({
            "_launcherBaseId":"1.21.1", "javaVersion":{"majorVersion":21},
            "libraries":[{"name":"net.neoforged:neoforge:21.1.42"}]
        });
        let c = java_constraint(&modern, Some("neoforge"));
        assert_eq!(c.preferred_max, Some(21));
        let runtimes = [java_fixture(25, true), java_fixture(21, true)];
        assert_eq!(pick_java(&runtimes, &c).unwrap().major, 21);

        let fabric = json!({"_launcherBaseId":"1.20.1", "javaVersion":{"majorVersion":17}});
        let c = java_constraint(&fabric, Some("fabric"));
        assert_eq!(c.preferred_max, None);
        assert_eq!(pick_java(&[java_fixture(21, true)], &c).unwrap().major, 21);
        assert!(java_preference_warning(&java_fixture(21, true), &c).is_none());

        // Managed-server metadata is official vanilla, and a newer Java stays valid.
        let server = json!({"id":"1.12.2", "javaVersion":{"majorVersion":8}});
        let c = java_constraint(&server, None);
        assert_eq!(c.hard_max, None);
        assert_eq!(c.preferred_max, None);
        assert_eq!(pick_java(&[java_fixture(17, true)], &c).unwrap().major, 17);
    }

    #[test]
    fn u0826_soft_ranges_use_only_base_release_numbers() {
        for (release, expected) in [
            ("1.7.9", None),
            ("1.7.10", Some(8)),
            ("1.8", Some(8)),
            ("1.8.9", Some(8)),
            ("1.12.2", Some(8)),
            ("1.16", Some(8)),
            ("1.16.5", Some(8)),
            ("1.17.1", Some(16)),
            ("1.18", Some(17)),
            ("1.19.2", Some(17)),
            ("1.20", Some(17)),
            ("1.20.1", Some(17)),
            ("1.20.4", Some(17)),
            ("1.20.5", Some(21)),
            ("1.21.1", Some(21)),
            ("1.21.10", Some(21)),
            ("26.1", None),
            ("26.3", None),
            ("24w14a", None),
            ("1.20.5-pre1", None),
            ("1.20.5.1", None),
        ] {
            let metadata = json!({"id":"modded-id", "_launcherBaseId":release});
            assert_eq!(java_constraint(&metadata, Some("forge")).preferred_max, expected, "{release}");
            assert_eq!(java_constraint(&metadata, Some("neoforge")).preferred_max, expected, "{release}");
        }
    }

    #[test]
    fn unavailable_preferred_java_uses_compatible_install_only_for_transport_failures() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
            let server = TestServer::new(&[]);
            let resolver = server.resolver();
            let index_error = fetch_bytes_candidates_resolved(
                &client, JAVA_RUNTIME_INDEX, 4096, "auto", &resolver, None, parse_json,
            ).await.unwrap_err();
            let dir = crate::instances::StagingDirectory::create(source_test_directory("java-fallback")).unwrap();
            let file = Download {
                path: dir.path().join("java.exe"),
                sha1: format!("{:x}", Sha1::digest(b"fixture")),
                size: None,
                url: "https://piston-data.mojang.com/fixture".into(),
            };
            let file_error = ensure_download_with_source_and_control_resolved(
                &client, Ok(Some(&client)), &file, "auto", None, &resolver,
            ).await.unwrap_err();
            let constraint = java_constraint(&json!({"javaVersion":{"majorVersion":17}}), None);
            let local = || pick_java(&[java_fixture(21, true)], &constraint);
            assert!(needs_official_install(&Config::default(), &local(), &constraint));
            let mut state = source_test_state(dir.path());
            state.fail_client("proxy.invalidCredentials");
            let proxy_error = java_runtime_index(&state, "java-runtime-gamma", "official", &identity_url)
                .await.unwrap_err();
            assert_eq!(proxy_error, "proxy.invalidCredentials");
            for error in [index_error, file_error, proxy_error] {
                let mut warning = String::new();
                let java = java_install_result(Err(error.clone()), local(), &constraint, |message| warning = message).unwrap();
                assert_eq!(java.major, 21);
                assert!(warning.contains("Java 17") && warning.contains("Java 21"));
                let missing = pick_java(&[java_fixture(8, true)], &constraint);
                assert_eq!(java_install_result(Err(error.clone()), missing, &constraint, |_| panic!()).unwrap_err(), error);
            }
            for error in [
                crate::downloads::CANCELLED,
                "元数据候选均失败：a：SHA-1 或文件大小校验失败；b：元数据请求失败：offline",
                "资源下载失败（java.exe）：a：下载服务返回错误：404；b：SHA-1 或文件大小校验失败",
                "资源下载失败（java.exe）：a：下载大小与版本元数据不一致",
                "资源下载失败（java.exe）：a：保存已校验文件失败：denied",
                "元数据候选均失败：a：版本元数据无效",
            ] {
                assert_eq!(java_install_result(Err(error.into()), local(), &constraint, |_| panic!()).unwrap_err(), error);
            }
        });
    }

    #[test]
    fn game_java_skips_32_bit_even_at_the_required_major() {
        let c = java_constraint(&json!({"javaVersion":{"majorVersion":17}}), None);
        let runtimes = [java_fixture(17, false), java_fixture(21, true)];
        assert_eq!(pick_configured_java(&runtimes, "", &c).unwrap().major, 21);
        let missing = pick_configured_java(&runtimes[..1], "", &c);
        assert!(missing.is_err());
        assert!(needs_official_install(&Config::default(), &missing, &c));
    }

    #[test]
    fn game_java_rejects_a_32_bit_pin_even_with_a_small_heap() {
        let c = java_constraint(&legacy_wrapper_java("1.12"), None);
        let runtimes = [java_fixture(8, false), java_fixture(8, true)];
        assert!(validate_java_heap(&runtimes[0], 1024).is_ok());
        let error = pick_configured_java(&runtimes, &runtimes[0].path, &c).unwrap_err().to_string();
        assert!(error.contains("64 位 Java") && error.contains("请清空 Java 路径"), "{error}");
        for instance_pin in [true, false] {
            let detail = name_java_pin_source(error.clone(), instance_pin);
            assert_eq!(crate::errors::expected(detail).code, "java.requires64Bit");
        }
    }

    #[test]
    fn server_java_checks_the_chosen_heap_before_ranking() {
        let metadata = json!({"javaVersion":{"majorVersion":17}});
        let runtimes = [java_fixture(17, false), java_fixture(21, true)];
        for (heap, expected) in [(2048, 21), (1536, 17)] {
            let c = JavaConstraint { usage: JavaUse::Server(heap), ..java_constraint(&metadata, None) };
            let auto = pick_configured_java(&runtimes, "", &c).unwrap();
            assert_eq!(auto.major, expected, "{heap} MiB");
            assert!(validate_java_heap(&auto, heap).is_ok());
            let pinned = pick_configured_java(&runtimes, &runtimes[0].path, &c);
            assert_eq!(pinned.is_ok(), heap == 1536);
            let only = pick_configured_java(&runtimes[..1], "", &c);
            assert_eq!(needs_official_install(&Config::default(), &only, &c), heap == 2048);
        }
    }

    #[test]
    fn manual_heap_prefers_same_major_64_bit_java_and_rejects_small_address_spaces() {
        let c = JavaConstraint { usage: JavaUse::Server(1536), ..java_constraint(&json!({}), None) };
        let runtimes = [java_fixture(8, false), java_fixture(8, true)];
        let auto = pick_configured_java(&runtimes, "", &c).unwrap();
        assert!(auto.is_64bit && validate_java_heap(&auto, 8192).is_ok());
        let pinned = pick_configured_java(&runtimes, &runtimes[0].path, &c).unwrap();
        let only = pick_configured_java(&runtimes[..1], "", &c).unwrap();
        for java in [pinned, only] {
            assert!(validate_java_heap(&java, 1536).is_ok());
            assert!(validate_java_heap(&java, 1537).is_err());
            let error = validate_java_heap(&java, 8192).unwrap_err();
            assert!(error.contains("32 位 Java") && error.contains("64 位 Java"), "{error}");
            let error = crate::errors::expected(error);
            assert_eq!(error.code, "java.heap32Bit");
            assert_eq!(error.params["limitMb"], 1536);
        }
    }

    #[test]
    fn u0826_java_selection_prefers_required_then_lower_major_and_64bit_at_equal_major() {
        let vanilla = json!({"javaVersion":{"majorVersion":17}});
        let c = java_constraint(&vanilla, None);
        let runtimes = [
            java_fixture(21, false), java_fixture(25, true), java_fixture(7, true),
            java_fixture(21, true), java_fixture(22, true),
        ];
        let picked = pick_java(&runtimes, &c).unwrap();
        assert_eq!(picked.major, 21);
        assert!(picked.is_64bit);
        assert_eq!(pick_java(&[picked, java_fixture(17, true)], &c).unwrap().major, 17);
    }

    #[test]
    fn u0826_auto_download_is_only_for_unpinned_non_exact_compatible_metadata() {
        let mut config = Config { java_auto_download: true, ..Config::default() };
        let c = java_constraint(&legacy_wrapper_java("1.12"), Some("forge"));
        let too_new = [java_fixture(17, true)];
        assert!(needs_official_install(&config, &pick_java(&too_new, &c), &c));
        assert!(!needs_official_install(&config, &Ok(java_fixture(8, true)), &c));
        config.java_path = too_new[0].path.clone();
        assert!(!needs_official_install(&config, &pick_java(&too_new, &c), &c));
        config.java_path.clear();
        config.java_auto_download = false;
        assert!(!needs_official_install(&config, &pick_java(&too_new, &c), &c));

        config.java_auto_download = true;
        let mut invalid = legacy_wrapper_java("1.12");
        invalid["javaVersion"]["majorVersion"] = 17.into();
        let c = java_constraint(&invalid, Some("forge"));
        let selection = pick_java(&too_new, &c);
        let error = selection.as_ref().unwrap_err().to_string();
        assert!(error.contains("LaunchWrapper") && error.contains("17") && error.contains('8'), "{error}");
        assert!(!needs_official_install(&config, &selection, &c));
    }

    #[test]
    fn java_probe_refuses_unrelated_filenames_before_building_the_command() {
        for path in ["bin/installer.exe", "bin/myjava.exe", "java.exe/setup.exe", "bin/java.exe.cmd"] {
            assert!(java_probe_command(Path::new(path)).is_none(), "{path}");
        }
        assert!(java_probe_command(&Path::new("bin").join(JAVA_EXECUTABLE)).is_some());
        #[cfg(windows)]
        {
            assert!(java_probe_command(Path::new("bin/JAVAW.EXE")).is_some());
            assert!(java_probe_command(Path::new("bin/java")).is_none());
        }
        #[cfg(not(windows))]
        assert!(java_probe_command(Path::new("bin/java.exe")).is_none());
    }

    #[test]
    fn u0826_java_version_output_records_bitness() {
        let (_, major, is_64bit) = parse_java_version_output(
            "openjdk version \"21.0.8\" 2025-07-15\nOpenJDK 64-Bit Server VM",
        ).unwrap();
        assert_eq!(major, 21);
        assert!(is_64bit);
        let (_, major, is_64bit) = parse_java_version_output(
            "java version \"1.8.0_451\"\nJava HotSpot(TM) Client VM",
        ).unwrap();
        assert_eq!(major, 8);
        assert!(!is_64bit);
        let (_, _, is_64bit) = parse_java_version_output(
            "64-Bit license notice\nopenjdk version \"17.0.12\"\nOpenJDK Client VM",
        ).unwrap();
        assert!(!is_64bit);
        assert!(parse_java_version_output("not a Java VM").is_none());
    }

    #[test]
    fn u0826_java_runtime_serializes_bitness_for_the_settings_ipc() {
        let value = serde_json::to_value(java_fixture(17, true)).unwrap();
        assert_eq!(value["is64bit"], true);
        assert!(value.get("is_64bit").is_none());
    }


    #[test]
    fn maven_coordinates_and_java_versions_are_parsed() {
        assert_eq!(
            maven_path("org.lwjgl:lwjgl:3.3.3:natives-windows").unwrap(),
            "org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-windows.jar"
        );
        assert_eq!(java_major("1.8.0_451"), Some(8));
        assert_eq!(java_major("21.0.8+9-LTS"), Some(21));
        assert!(maven_path("../../bad:name:1.0").is_err());
    }
    #[test]
    fn arguments_preserve_spaces_as_single_process_argument() {
        let vars = HashMap::from([(
            "game_directory".into(),
            "C:\\Games\\Minecraft Worlds".into(),
        )]);
        let args = read_arguments(&json!(["--gameDir", "${game_directory}"]), &vars).unwrap();
        assert_eq!(args, vec!["--gameDir", "C:\\Games\\Minecraft Worlds"]);
        assert!(read_arguments(&json!(["${unknown}"]), &vars).is_err());
    }

    #[test]
    fn inherited_java_requirement_only_increases_along_the_chain() {
        let base = json!({"id":"base", "javaVersion":{"majorVersion":21, "component":"java-runtime-delta"}});
        let runtimes = [java_fixture(8, true), java_fixture(21, true), java_fixture(25, true)];
        for version in [
            json!({"component":"jre-legacy"}),
            json!({"majorVersion":8, "component":"jre-legacy"}),
            json!({"majorVersion":21}),
            json!({"majorVersion":u64::MAX}),
        ] {
            let child = json!({"id":"pack", "javaVersion":version});
            let merged = merge_chain(vec![child, base.clone()], None).unwrap();
            assert_eq!(merged["javaVersion"], base["javaVersion"]);
            assert_eq!(pick_java(&runtimes, &java_constraint(&merged, None)).unwrap().major, 21);
        }
        let raised = json!({"id":"loader", "javaVersion":{"majorVersion":25}});
        let child = json!({"id":"pack", "javaVersion":{"majorVersion":17}});
        let merged = merge_chain(vec![child, raised, base], None).unwrap();
        assert!(merged["javaVersion"].get("component").is_none());
        assert_eq!(pick_java(&runtimes, &java_constraint(&merged, None)).unwrap().major, 25);
    }

    #[test]
    fn child_loader_libraries_override_versions_but_preserve_native_classifiers_and_base_client() {
        let parent = json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[{"name":"org.ow2.asm:asm:9.2"},{"name":"org.lwjgl:lwjgl:3.3.3:natives-windows"}],"downloads":{"client":{"sha1":"official"}},"arguments":{"game":["--username","${auth_player_name}"],"jvm":["-cp","${classpath}"]}});
        let child = json!({"id":"fabric-test","inheritsFrom":"1.21.1","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[{"name":"org.ow2.asm:asm:9.10.1"}],"downloads":{"client":{"sha1":"untrusted-override"}},"arguments":{"jvm":["-Dloader=true"],"game":["--extra"]}});
        let merged = merge_metadata(&parent, &child).unwrap();
        assert_eq!(merged["downloads"]["client"]["sha1"], "official");
        assert_eq!(
            merged["mainClass"],
            "net.fabricmc.loader.impl.launch.knot.KnotClient"
        );
        assert_eq!(merged["libraries"].as_array().unwrap().len(), 2);
        assert_eq!(merged["libraries"][0]["name"], "org.ow2.asm:asm:9.10.1");
        assert_eq!(
            merged["libraries"][1]["name"],
            "org.lwjgl:lwjgl:3.3.3:natives-windows"
        );
        assert_eq!(merged["arguments"]["jvm"].as_array().unwrap().len(), 3);
        assert_eq!(merged["arguments"]["game"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn legacy_forge_game_arguments_override_modern_parent_without_dropping_parent_jvm_arguments() {
        let parent = json!({"id":"base","arguments":{"game":["--username","${auth_player_name}"],"jvm":["-cp","${classpath}"]},"libraries":[]});
        let child = json!({"id":"forge-old","minecraftArguments":"--username ${auth_player_name} --tweakClass net.minecraftforge.fml.common.launcher.FMLTweaker","libraries":[]});
        let merged = merge_metadata(&parent, &child).unwrap();
        assert!(merged["_launcherLegacyGameArguments"]
            .as_str()
            .unwrap()
            .contains("FMLTweaker"));
        assert_eq!(merged["arguments"]["jvm"], parent["arguments"]["jvm"]);
    }

    #[test]
    fn recursive_inheritance_rejects_cycles_and_uses_official_base_jar() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("inheritance-{}", uuid::Uuid::new_v4()));
        for (id, value) in [
            (
                "base",
                json!({"id":"base","mainClass":"net.minecraft.client.main.Main","libraries":[]}),
            ),
            (
                "loader",
                json!({"id":"loader","inheritsFrom":"base","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","libraries":[]}),
            ),
            (
                "custom",
                json!({"id":"custom","inheritsFrom":"loader","libraries":[]}),
            ),
        ] {
            let path = safe_join(&root, &format!("versions/{id}/{id}.json")).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
        }
        let resolved = resolve_local_metadata(&root, "custom").unwrap();
        assert_eq!(resolved["_launcherClientId"], "base");
        assert_eq!(
            resolved["mainClass"],
            "net.fabricmc.loader.impl.launch.knot.KnotClient"
        );
        let path = safe_join(&root, "versions/base/base.json").unwrap();
        fs::write(path, br#"{"id":"base","inheritsFrom":"custom"}"#).unwrap();
        assert!(resolve_local_metadata(&root, "custom")
            .unwrap_err()
            .contains("循环"));
    }

    #[test]
    fn direct_connect_uses_quickplay_when_available_and_keeps_process_arguments_separate() {
        let mut args = Vec::new();
        append_direct_connect(&mut args, &json!({}), "play.example.com:25566").unwrap();
        assert_eq!(
            args,
            vec!["--server", "play.example.com", "--port", "25566"]
        );
        let metadata = json!({"arguments":{"game":[{"rules":[{"features":{"is_quick_play_multiplayer":true}}],"value":["--quickPlayMultiplayer","${quickPlayMultiplayer}"]}]}});
        let mut args = Vec::new();
        append_direct_connect(&mut args, &metadata, "[::1]:25565").unwrap();
        assert_eq!(args, vec!["--quickPlayMultiplayer", "[::1]:25565"]);
        for bad in [
            "host:0",
            "host\n--token",
            "--server",
            "https://host",
            "host:99999",
        ] {
            assert!(server_parts(bad).is_err());
        }
    }

    #[test]
    fn resource_validation_detects_same_length_corruption() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(format!("integrity-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&directory).unwrap();
            let path = directory.join("fixture.bin");
            fs::write(&path, b"trusted payload").unwrap();
            let file = Download {
                path: path.clone(),
                url: "https://libraries.minecraft.net/fixture.bin".into(),
                sha1: format!("{:x}", Sha1::digest(b"trusted payload")),
                size: Some(15),
            };
            assert!(file_valid(&file).await.unwrap());
            fs::write(&path, b"changed payload").unwrap();
            assert!(!file_valid(&file).await.unwrap());
            fs::remove_file(path).unwrap();
            fs::remove_dir(directory).unwrap();
        });
    }

    #[test]
    fn explicit_instances_and_version_isolation_use_different_game_directories() {
        let temp = crate::storage::to_process_path(
            &std::fs::canonicalize(std::env::temp_dir()).unwrap(),
        )
        .unwrap();
        let base = temp.join("launcher-isolation-test");
        let mut config = Config {
            game_directory: base.to_string_lossy().into_owned(),
            ..Config::default()
        };
        assert_eq!(
            game_directory(&config, "1.21.1", None).unwrap(),
            base.join("versions/1.21.1")
        );
        config.version_isolation = false;
        assert_eq!(game_directory(&config, "1.21.1", None).unwrap(), base);
        let instance = Instance {
            id: "id".into(),
            name: "test".into(),
            version_id: "1.21.1".into(),
            game_directory: base.join("instances/test").to_string_lossy().into_owned(),
            ..Instance::default()
        };
        assert_eq!(
            game_directory(&config, "1.21.1", Some(&instance)).unwrap(),
            base.join("instances/test")
        );
        assert!(game_directory(&config, "1.20.1", Some(&instance)).is_err());
    }

    #[test]
    fn version_folder_instances_launch_from_their_stored_isolation_layout() {
        let temp = crate::storage::to_process_path(
            &std::fs::canonicalize(std::env::temp_dir()).unwrap(),
        )
        .unwrap();
        let base = temp.join("launcher-version-folder-instance-test");
        let mut config = Config {
            game_directory: base.to_string_lossy().into_owned(),
            game_proxy_mode: "system".into(),
            ..Config::default()
        };
        let isolated = Instance {
            id: "version-instance".into(),
            name: "Survival".into(),
            version_id: "1.21.1-Survival".into(),
            game_directory: base.join("versions/1.21.1-Survival").to_string_lossy().into_owned(),
            kind: "version".into(),
            isolated: true,
            game_folder: config.game_directory.clone(),
            game_proxy_mode: Some("off".into()),
            ..Instance::default()
        };
        assert_eq!(
            game_directory(&config, "1.21.1-Survival", Some(&isolated)).unwrap(),
            base.join("versions/1.21.1-Survival")
        );
        // The instance's own proxy setting wins over the global setting.
        assert!(launch_proxy_args(&config, Some(&isolated), &[]).unwrap().is_empty());
        let shared = Instance {
            game_directory: base.to_string_lossy().into_owned(),
            isolated: false,
            game_proxy_mode: None,
            ..isolated.clone()
        };
        assert_eq!(
            game_directory(&config, "1.21.1-Survival", Some(&shared)).unwrap(),
            base
        );
        config.version_isolation = false;
        assert_eq!(
            game_directory(&config, "1.21.1-Survival", Some(&shared)).unwrap(),
            base
        );
    }

    #[test]
    fn a_version_only_backend_launch_resolves_the_matching_instance() {
        let config = Config {
            game_directory: "C:/Games/.minecraft".into(),
            ..Config::default()
        };
        let instance = Instance {
            id: "vx-1".into(),
            name: "Survival".into(),
            version_id: "1.21.1".into(),
            game_directory: "C:/Games/.minecraft/versions/1.21.1".into(),
            kind: "version".into(),
            game_folder: config.game_directory.clone(),
            isolated: true,
            ..Instance::default()
        };
        let mut data = Persisted { config, instances: vec![instance.clone()], ..Persisted::default() };
        assert_eq!(
            version_instance_for_launch(&data, "1.21.1").as_deref(),
            Some("vx-1")
        );
        data.instances[0].hidden = true;
        assert_eq!(version_instance_for_launch(&data, "1.21.1"), None);
        data.instances[0].hidden = false;
        data.instances[0].game_folder = "D:/Other/.minecraft".into();
        assert_eq!(version_instance_for_launch(&data, "1.21.1"), None);
        data.instances[0].game_folder = data.config.game_directory.clone();
        data.instances[0].kind = "managed".into();
        assert_eq!(version_instance_for_launch(&data, "1.21.1"), None);
    }

    #[test]
    fn non_utf8_process_output_does_not_abort_log_collection() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let bytes = b"normal\r\ninvalid-\xff-log\nlast";
            let mut reader = BufReader::new(&bytes[..]);
            assert_eq!(
                next_process_line(&mut reader).await.unwrap().as_deref(),
                Some("normal")
            );
            assert_eq!(
                next_process_line(&mut reader).await.unwrap().as_deref(),
                Some("invalid-\u{fffd}-log")
            );
            assert_eq!(
                next_process_line(&mut reader).await.unwrap().as_deref(),
                Some("last")
            );
            assert_eq!(next_process_line(&mut reader).await.unwrap(), None);
        });
    }

    #[test]
    #[ignore = "Downloads official metadata and a client JAR; run explicitly for network smoke testing"]
    fn official_metadata_schema_and_real_download_smoke() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(format!("network-smoke-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&directory).unwrap();
            let state = LauncherState::test_fixture(
                directory.clone(),
                Persisted {
                    config: Config {
                        game_directory: directory.join("game").to_string_lossy().into_owned(),
                        ..Config::default()
                    },
                    ..Persisted::default()
                },
                reqwest::Client::builder()
                    .timeout(Duration::from_secs(180))
                    .build()
                    .unwrap(),
            );
            let list = manifest(&state).await.unwrap();
            let latest = list["latest"]["release"].as_str().unwrap();
            let root = directory.join("game");
            let metadata = official_metadata(&state, latest, &root).await.unwrap();
            let libraries = safe_join(&root, "libraries").unwrap();
            for library in metadata["libraries"].as_array().unwrap() {
                if !rules_allow(library.get("rules")) {
                    continue;
                }
                let _ = library_download(&state, library, &libraries).await.unwrap();
                let _ = native_download(library, &libraries).unwrap();
            }
            let file = download_from(
                &metadata["downloads"]["client"],
                &root,
                Some(&format!("versions/{latest}/{latest}.jar")),
            )
            .unwrap();
            assert!(ensure_download_with_control(state.client().unwrap(), &file, None)
                .await
                .unwrap());
            assert!(file_valid(&file).await.unwrap());
            assert!(
                !ensure_download_with_control(state.client().unwrap(), &file, None)
                    .await
                    .unwrap(),
                "verified existing file should be reused"
            );
            eprintln!(
                "Network smoke verified Mojang {latest} metadata and {} bytes client SHA-1 at {}",
                fs::metadata(file.path).unwrap().len(),
                directory.display()
            );
        });
    }

    use crate::parts::range_server::{RangeServer, Scripted};

    /// 3 MiB of bytes that differ by position, so a misplaced byte changes the hash.
    fn u0266_bytes(size: usize) -> Vec<u8> {
        (0..size).map(|index| (index * 31 % 251) as u8).collect()
    }

    struct U0266 {
        directory: PathBuf,
        store: crate::parts::PartStore,
        file: Download,
    }

    impl U0266 {
        fn new(label: &str, bytes: &[u8]) -> Self {
            let directory = source_test_directory(&format!("u0266-{label}"));
            fs::create_dir_all(directory.join("game")).unwrap();
            Self {
                store: crate::parts::PartStore::new(directory.join(".launcher-temp").join("parts")),
                file: Download {
                    path: directory.join("game").join("client.jar"),
                    url: "https://piston-data.mojang.com/v1/objects/fixture/client.jar".into(),
                    sha1: format!("{:x}", Sha1::digest(bytes)),
                    size: Some(bytes.len() as u64),
                },
                directory,
            }
        }
        async fn run(&self, server: &RangeServer, policy: DownloadPolicy<'_>) -> Result<bool, String> {
            self.run_from(server, policy, "official").await
        }
        /// With "auto" or "bmclapi" both the official host and the mirror are
        /// candidates; the server sees which one from the path.
        async fn run_from(&self, server: &RangeServer, policy: DownloadPolicy<'_>, source: &str) -> Result<bool, String> {
            let client = crate::storage::test_client();
            let address = server.address.clone();
            let resolve = move |url: &str| TestServer::resolve(&address, url);
            ensure_download_with_policy(Ok(&client), Ok(Some(&client)), &self.file, source, policy, &resolve, None, false, Some(&self.store)).await
        }
        fn parts(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.store.root())
                .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            names.sort();
            names
        }
        fn target_entries(&self) -> Vec<String> {
            fs::read_dir(self.directory.join("game")).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
        }
    }

    impl Drop for U0266 {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    const MIB: usize = 1024 * 1024;

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Runtime::new().unwrap().block_on(future)
    }

    #[test]
    fn u0266_an_interrupted_download_resumes_from_its_offset_without_sending_bytes_twice() {
        let bytes = u0266_bytes(3 * MIB);
        let fixture = U0266::new("resume", &bytes);
        let server = RangeServer::new(vec![
            Scripted::ok(&bytes, "\"v1\"").cut(MIB),
            Scripted::partial(&bytes, MIB, "\"v1\""),
        ]);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
        assert_eq!(server.count(), 2);
        assert_eq!(server.header(0, "range"), None);
        assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(server.header(1, "if-range").as_deref(), Some("\"v1\""));
        assert_eq!(server.sent.load(Ordering::SeqCst), 3 * MIB, "every byte was sent once");
        assert_eq!(fixture.target_entries(), ["client.jar"], "no part beside the target");
        assert_eq!(crate::storage::left_behind(|| fixture.parts()), [""; 0], "the published part leaves nothing behind");
    }

    #[test]
    fn u0266_a_server_that_ignores_range_restarts_the_part_cleanly() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("ignore-range", &bytes);
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), Scripted::ok(&bytes, "\"v1\"")]);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes, "no byte appended twice");
    }

    #[test]
    fn u0266_a_wrong_range_discards_the_part_and_the_next_attempt_starts_over() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("wrong-range", &bytes);
        let wrong = Scripted::partial(&bytes, 0, "\"v1\"")
            .with_headers(vec![("ETag", "\"v1\"".into()), ("Content-Range", format!("bytes 0-{}/{}", bytes.len() - 1, bytes.len()))]);
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), wrong, Scripted::ok(&bytes, "\"v2\"")]);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(server.count(), 3);
        assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(server.header(2, "range"), None, "the part was discarded, so the whole file is asked for");
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_a_changed_file_answers_if_range_with_the_whole_file() {
        let old = u0266_bytes(2 * MIB);
        let mut bytes = old.clone();
        bytes[0] ^= 0xff;
        let fixture = U0266::new("if-range", &bytes);
        // The first attempt got half of an older file; the server now has a new tag.
        let server = RangeServer::new(vec![Scripted::ok(&old, "\"old\"").cut(MIB), Scripted::ok(&bytes, "\"new\"")]);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(server.header(1, "if-range").as_deref(), Some("\"old\""));
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_a_corrupted_prefix_fails_the_check_and_one_full_download_follows() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("corrupt", &bytes);
        let server = RangeServer::new(vec![Scripted::partial(&bytes, MIB, "\"v1\""), Scripted::ok(&bytes, "\"v1\"")]);
        // A part from this server with one damaged byte, as a disk or another program might leave it.
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
        let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
        let origin = crate::parts::Validator { origin: format!("http://{}", server.address), etag: Some("\"v1\"".into()), last_modified: None };
        part.restart(origin).unwrap();
        let mut kept = bytes[..MIB].to_vec();
        kept[10] ^= 1;
        part.append(&kept).unwrap();
        drop(part);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(server.count(), 2);
        assert_eq!(server.header(0, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(server.header(1, "range"), None);
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_a_cancelled_download_keeps_its_part_outside_the_target_and_resumes_next_time() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("cancel", &bytes);
        // One server for both runs: a resume goes back to the same origin.
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").stall(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
        block_on(async {
            let control = crate::downloads::DownloadControl::default();
            let task = control.begin("install", "fixture", "Fixture").unwrap();
            let download = fixture.run(&server, DownloadPolicy::Foreground(&control));
            tokio::pin!(download);
            let cancel = async {
                let part = fixture.store.root().join(format!("sha1-{}-{}.part", fixture.file.sha1, bytes.len()));
                tokio::time::timeout(Duration::from_secs(5), async {
                    while fs::metadata(&part).map_or(0, |meta| meta.len()) < MIB as u64 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .unwrap();
                control.cancel(&task);
            };
            let (result, ()) = futures_util::future::join(download, cancel).await;
            assert!(result.unwrap_err().contains("任务已取消"));
        });
        assert_eq!(fixture.target_entries(), Vec::<String>::new(), "nothing beside the target");
        let parts = fixture.parts();
        assert!(parts.iter().any(|name| name.ends_with(".part")) && parts.iter().any(|name| name.ends_with(".json")), "{parts:?}");
        // A later run (a new task, or after a restart) continues from the recorded offset.
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_a_part_held_elsewhere_falls_back_to_a_whole_download() {
        let bytes = u0266_bytes(MIB + 10);
        let fixture = U0266::new("held", &bytes);
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
        let held = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"")]);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
        assert_eq!(server.header(0, "range"), None);
        // On disk, not only in memory: the held part and its folder are untouched.
        assert_eq!(fixture.parts(), [format!("sha1-{}-{}.lock", fixture.file.sha1, bytes.len()), format!("sha1-{}-{}.part", fixture.file.sha1, bytes.len())]);
        assert_eq!(fs::metadata(fixture.store.root().join(format!("sha1-{}-{}.part", fixture.file.sha1, bytes.len()))).unwrap().len(), 0);
        assert!(fixture.store.open(&key, bytes.len() as u64).unwrap().is_none(), "still held");
        drop(held);
    }

    #[test]
    fn u0266_small_files_never_create_parts() {
        let bytes = u0266_bytes(MIB - 1);
        let fixture = U0266::new("small", &bytes);
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(1000), Scripted::ok(&bytes, "\"v1\"")]);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(server.header(1, "range"), None, "a small file is fetched whole again");
        assert!(!fixture.store.root().exists(), "no parts folder for small files");
    }

    #[test]
    fn u0266_a_stalled_transfer_fails_after_the_stall_limit_and_resumes() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("stall", &bytes);
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").stall(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
        let control = crate::downloads::DownloadControl::default();
        // Generous enough for a loaded machine, well below the server's 10 s hold.
        control.set_stall_limit(Duration::from_secs(2));
        let _task = control.begin("install", "fixture", "Fixture").unwrap();
        let started = std::time::Instant::now();
        assert!(block_on(fixture.run(&server, DownloadPolicy::Foreground(&control))).unwrap());
        assert!(started.elapsed() < Duration::from_secs(8), "the stall ended the attempt, not the server's release");
        assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_attempts_that_add_bytes_do_not_use_up_the_retry_budget() {
        let bytes = u0266_bytes(5 * MIB);
        let fixture = U0266::new("budget", &bytes);
        // Five interrupted attempts, each adding one MiB: more than the three a single source gets.
        let mut script = vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB)];
        for from in 1..5 {
            script.push(Scripted::partial(&bytes, from * MIB, "\"v1\"").cut(if from < 4 { MIB } else { usize::MAX }));
        }
        let server = RangeServer::new(script);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
        assert_eq!(server.count(), 5);
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    const OFFICIAL_PATH: &str = "/piston-data.mojang.com/";

    #[test]
    fn u0266_a_discarded_part_gets_one_fresh_fetch_from_the_same_source() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("discard-auto", &bytes);
        // A complete part that fails its check: discarded without a request.
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
        let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
        part.restart(crate::parts::Validator::default()).unwrap();
        let mut damaged = bytes.clone();
        damaged[0] ^= 1;
        part.append(&damaged).unwrap();
        drop(part);
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"")]);
        // "auto": official first, then the mirror, one attempt each.
        assert!(block_on(fixture.run_from(&server, DownloadPolicy::Uncapped, "auto")).unwrap());
        assert_eq!(server.count(), 1);
        assert!(server.header(0, ":path").unwrap().starts_with(OFFICIAL_PATH), "the official source fetched it again from zero");
        assert_eq!(server.header(0, "range"), None);
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_a_source_that_keeps_adding_bytes_leaves_a_try_for_the_fallback() {
        let bytes = u0266_bytes(16 * MIB);
        let fixture = U0266::new("reserve", &bytes);
        // "bmclapi": the mirror first, official as the fallback. The mirror adds one MiB per try.
        let mut script = vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB)];
        for from in 1..11 {
            script.push(Scripted::partial(&bytes, from * MIB, "\"v1\"").cut(MIB));
        }
        script.push(Scripted::partial(&bytes, 11 * MIB, "\"v1\""));
        let server = RangeServer::new(script);
        assert!(block_on(fixture.run_from(&server, DownloadPolicy::Uncapped, "bmclapi")).unwrap());
        assert_eq!(server.count(), 12);
        for index in 0..11 {
            assert!(!server.header(index, ":path").unwrap().starts_with(OFFICIAL_PATH), "try {index} went to the mirror");
        }
        assert!(server.header(11, ":path").unwrap().starts_with(OFFICIAL_PATH), "the last try was kept for official");
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_a_server_that_always_starts_over_uses_up_the_attempts() {
        let bytes = u0266_bytes(5 * MIB);
        let fixture = U0266::new("restarts", &bytes);
        // Every answer is a whole-file 200 cut a little further each time.
        let mut script: Vec<_> = (1..5).map(|mib| Scripted::ok(&bytes, "\"v1\"").cut(mib * MIB)).collect();
        script.push(Scripted::ok(&bytes, "\"v1\""));
        let server = RangeServer::new(script);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).is_err());
        // The first try is free (it started an empty part); the three restarts are charged.
        assert_eq!(server.count(), 4);
        assert!(!fixture.file.path.exists());
    }

    #[test]
    fn u0266_parts_go_under_the_root_that_holds_the_target() {
        let game = Path::new("D:\\Games\\MC");
        let data = Path::new("C:\\Users\\x\\AppData\\Local\\dev.voxelight.launcher");
        let parts = |root: &Path| root.join(".launcher-temp").join("parts");
        assert_eq!(part_root_for(Some(game.to_path_buf()), data, &game.join("libraries").join("a.jar")), Some(parts(game)));
        assert_eq!(part_root_for(Some(game.to_path_buf()), data, &data.join("runtimes").join("java.exe")), Some(parts(data)));
        assert_eq!(part_root_for(None, data, &data.join("runtimes").join("java.exe")), Some(parts(data)));
        assert_eq!(part_root_for(Some(game.to_path_buf()), data, Path::new("E:\\elsewhere\\server.jar")), None);
        assert_eq!(part_root_for(Some(PathBuf::from("relative")), data, Path::new("relative\\a.jar")), None);
    }

    #[test]
    fn u0266_the_launcher_picks_parts_through_the_canonical_game_root() {
        // The configured spelling differs from the canonical one (case); the
        // install builds its targets from the canonical root.
        let directory = source_test_directory("u0266-canonical");
        let game = directory.join("Game");
        fs::create_dir_all(&game).unwrap();
        let spelled = PathBuf::from(game.to_string_lossy().to_ascii_lowercase());
        let canonical = crate::processes::configured_game_root(&game).unwrap();
        let mut data = crate::models::Persisted::default();
        data.config.game_directory = spelled.to_string_lossy().into_owned();
        let state = LauncherState::test_fixture(directory.join("profile"), data, crate::storage::test_client());
        let file = Download {
            path: canonical.join("libraries").join("big.jar"),
            url: "https://libraries.minecraft.net/big.jar".into(),
            sha1: "a".repeat(40),
            size: Some(2 * MIB as u64),
        };
        let store = part_store_for(&state, &file).expect("a large file under the game root resumes");
        assert_eq!(store.root(), canonical.join(".launcher-temp").join("parts"));
        assert!(part_store_for(&state, &Download { size: Some(1000), ..file.clone() }).is_none(), "small files do not");
        drop(state);
        let _ = fs::remove_dir_all(&directory);
    }

    /// Routes the mirror host to one server and every other host to another.
    fn two_servers(official: &RangeServer, mirror: &RangeServer) -> impl Fn(&str) -> String + Sync {
        let (official, mirror) = (official.address.clone(), mirror.address.clone());
        move |url: &str| {
            let host = reqwest::Url::parse(url).unwrap().host_str().unwrap_or_default().to_owned();
            TestServer::resolve(if host == BMCLAPI_HOST { &mirror } else { &official }, url)
        }
    }

    async fn run_routed(fixture: &U0266, resolve: &(dyn Fn(&str) -> String + Sync), source: &str) -> Result<bool, String> {
        let client = crate::storage::test_client();
        ensure_download_with_policy(Ok(&client), Ok(Some(&client)), &fixture.file, source, DownloadPolicy::Uncapped, resolve, None, false, Some(&fixture.store)).await
    }

    #[test]
    fn artifact_cooldown_survives_a_failed_download_and_allows_another_source() {
        for status in [429, 503] {
            let bytes = b"installer";
            let mut fixture = U0266::new("cooldown", bytes);
            fixture.file.size = None;
            let official = RangeServer::new(vec![
                Scripted::status(status).with_headers(vec![("Retry-After", "60".into())]),
                Scripted::ok(bytes, "\"official\""),
            ]);
            let mirror = RangeServer::new(vec![Scripted::ok(bytes, "\"mirror\"")]);
            let resolve = two_servers(&official, &mirror);
            block_on(async {
                let error = tokio::time::timeout(Duration::from_secs(3), run_routed(&fixture, &resolve, "official"))
                    .await.unwrap().unwrap_err();
                assert!(error.contains(&status.to_string()), "{error}");
                let sidecar = format!("{}.sha1", fixture.file.url);
                let error = fetch_bytes_once(&crate::storage::test_client(), &sidecar, 1024, &resolve).await.unwrap_err();
                assert!(error.contains(&status.to_string()));
                assert!(tokio::time::timeout(Duration::from_secs(3), run_routed(&fixture, &resolve, "auto"))
                    .await.unwrap().unwrap());
            });
            assert_eq!((official.count(), mirror.count()), (1, 1));
            assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
        }
    }

    #[test]
    fn artifact_cancellation_interrupts_a_shared_cooldown() {
        let fixture = U0266::new("cancel-cooldown", b"installer");
        let server = RangeServer::new(vec![
            Scripted::status(503).with_headers(vec![("Retry-After", "5".into())]),
            Scripted::ok(b"installer", "\"unexpected\""),
        ]);
        let origin = format!("http://{}", server.address);
        let control = crate::downloads::DownloadControl::default();
        let task = control.begin("install", "fixture", "Fixture").unwrap();
        block_on(async {
            let job = fixture.run(&server, DownloadPolicy::Foreground(&control));
            let cancel = async {
                while crate::request_pacing::cooldown(&origin).is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                control.cancel(&task);
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(3), futures_util::future::join(job, cancel))
                .await.unwrap();
            assert!(result.unwrap_err().contains("任务已取消"));
        });
        assert_eq!(server.count(), 1);
    }

    #[test]
    fn artifact_retries_wait_for_the_server_and_stop_on_permanent_failures() {
        // The larger file is received in parts.
        for size in [16, MIB] {
            let bytes = u0266_bytes(size);
            let fixture = U0266::new("short-cooldown", &bytes);
            let server = RangeServer::new(vec![
                Scripted::status(429).with_headers(vec![("Retry-After", "1".into())]),
                Scripted::ok(&bytes, "\"done\""),
            ]);
            let start = std::time::Instant::now();
            assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap());
            assert!(start.elapsed() >= Duration::from_secs(1), "{size} bytes: {:?}", start.elapsed());
            assert_eq!(server.count(), 2);
        }

        for size in [16, MIB] {
            let bytes = u0266_bytes(size);
            let fixture = U0266::new("refused", &bytes);
            let server = RangeServer::new(vec![
                Scripted::status(404),
                Scripted::ok(&bytes, "\"unexpected\""),
            ]);
            assert!(block_on(fixture.run(&server, DownloadPolicy::Uncapped)).unwrap_err().contains("404"));
            assert_eq!(server.count(), 1);
        }
    }

    fn sidecar(fixture: &U0266) -> serde_json::Value {
        let name = format!("sha1-{}-{}.json", fixture.file.sha1, fixture.file.size.unwrap());
        serde_json::from_slice(&fs::read(fixture.store.root().join(name)).unwrap()).unwrap()
    }

    #[test]
    fn u0266_a_later_source_never_throws_away_bytes_an_earlier_source_added() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("protect", &bytes);
        // "bmclapi": the mirror adds 1 MiB, then fails; official's one try is cut too.
        let mirror = RangeServer::new(vec![Scripted::ok(&bytes, "\"m\"").cut(MIB), Scripted::status(503)]);
        let official = RangeServer::new(vec![Scripted::ok(&bytes, "\"o\"").cut(MIB / 2)]);
        let resolve = two_servers(&official, &mirror);
        assert!(block_on(run_routed(&fixture, &resolve, "bmclapi")).is_err());
        assert_eq!(official.header(0, "range"), None);
        let record = sidecar(&fixture);
        assert_eq!(record["done"], MIB as u64, "official fetched in one go and left the mirror's bytes");
        assert_eq!(record["validator"]["origin"], format!("http://{}", mirror.address));
        // Next run: the mirror continues its own bytes.
        drop((mirror, official));
        let mirror = RangeServer::new(vec![Scripted::partial(&bytes, MIB, "\"m\"")]);
        let official = RangeServer::new(vec![]);
        let resolve = two_servers(&official, &mirror);
        // The new server listens elsewhere: point the kept bytes at it, as the same host would be.
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
        let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
        let mut kept = vec![0u8; 0];
        part.hash_prefix(|piece| kept.extend_from_slice(piece)).unwrap();
        part.restart(crate::parts::Validator { origin: format!("http://{}", mirror.address), etag: Some("\"m\"".into()), last_modified: None }).unwrap();
        part.append(&kept).unwrap();
        drop(part);
        assert!(block_on(run_routed(&fixture, &resolve, "bmclapi")).unwrap());
        assert_eq!(mirror.header(0, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(mirror.header(0, "if-range").as_deref(), Some("\"m\""));
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_bytes_left_by_another_source_in_an_earlier_run_still_restart_from_zero() {
        let bytes = u0266_bytes(2 * MIB);
        let fixture = U0266::new("foreign", &bytes);
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &fixture.file.sha1, bytes.len() as u64).unwrap();
        let mut part = fixture.store.open(&key, bytes.len() as u64).unwrap().unwrap();
        part.restart(crate::parts::Validator { origin: "https://bmclapi2.bangbang93.com".into(), etag: Some("\"v1\"".into()), last_modified: None }).unwrap();
        part.append(&bytes[..MIB]).unwrap();
        drop(part);
        // "auto": official first. Its first try restarts the foreign part (not charged),
        // the second continues its own bytes.
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
        assert!(block_on(fixture.run_from(&server, DownloadPolicy::Uncapped, "auto")).unwrap());
        assert_eq!(server.count(), 2);
        assert!(server.header(0, ":path").unwrap().starts_with(OFFICIAL_PATH));
        assert!(server.header(1, ":path").unwrap().starts_with(OFFICIAL_PATH), "official kept its turn");
        assert_eq!(server.header(0, "range"), None);
        assert_eq!(server.header(1, "range").as_deref(), Some("bytes=1048576-"));
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }


    #[test]
    fn c11_a_large_game_file_is_fetched_in_parallel_ranges_on_the_task_connections() {
        let bytes = u0266_bytes(32 * MIB);
        let fixture = U0266::new("segments", &bytes);
        let server = RangeServer::repeating(vec![Scripted::ranged(&bytes, "\"v1\"").accepting_ranges()]);
        let control = crate::downloads::DownloadControl::default();
        control.set_concurrency(4);
        assert!(block_on(fixture.run(&server, DownloadPolicy::Foreground(&control))).unwrap());
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
        assert_eq!(server.count(), 4, "the first request and three segments");
        assert_eq!(control.connections().peak(), 4);
        assert_eq!(control.connections().in_use(), 0);
        assert_eq!(fixture.target_entries(), ["client.jar"], "no part beside the target");
        assert_eq!(crate::storage::left_behind(|| fixture.parts()), [""; 0]);
    }

    #[test]
    fn c11_a_preview_or_a_download_without_a_task_is_never_split() {
        let bytes = u0266_bytes(32 * MIB);
        for (label, preview) in [("preview", true), ("no task", false)] {
            let fixture = U0266::new(&format!("unsplit-{label}"), &bytes);
            let server = RangeServer::repeating(vec![Scripted::ranged(&bytes, "\"v1\"").accepting_ranges()]);
            let control = crate::downloads::DownloadControl::default();
            let policy = if preview { DownloadPolicy::Preview(&control) } else { DownloadPolicy::Uncapped };
            assert!(block_on(fixture.run(&server, policy)).unwrap(), "{label}");
            assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes, "{label}");
            assert_eq!(server.count(), 1, "{label}: one stream");
            assert_eq!(control.connections().peak(), 0, "{label}: no task connection was taken");
        }
    }

    #[test]
    fn c11_a_small_game_file_waits_for_a_task_connection() {
        // Below the part threshold the one-go download takes a permit too.
        let bytes = u0266_bytes(64 * 1024);
        let fixture = U0266::new("one-go-permit", &bytes);
        let server = RangeServer::repeating(vec![Scripted::ok(&bytes, "\"v1\"")]);
        let control = crate::downloads::DownloadControl::default();
        control.set_concurrency(1);
        let held = control.connections().try_acquire_spare().unwrap();
        block_on(async {
            let download = fixture.run(&server, DownloadPolicy::Foreground(&control));
            tokio::pin!(download);
            assert!(tokio::time::timeout(Duration::from_millis(300), &mut download).await.is_err(), "it waits for the held connection");
            assert_eq!(server.count(), 0, "nothing was sent while waiting");
            drop(held);
            assert!(download.await.unwrap());
        });
        assert_eq!(fs::read(&fixture.file.path).unwrap(), bytes);
    }

    #[test]
    fn u0266_a_rejected_strict_mirror_is_recorded_once() {
        let source = crate::storage::executable_source(include_str!("minecraft.rs"));
        let (_, body) = source.split_once("async fn ensure_download_with_policy(").unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        assert_eq!(body.matches("record_loader_mirror_fallback(").count(), 1);
        let record = body.find("record_loader_mirror_fallback(").unwrap();
        let attempts = body.find("while attempt < attempts").unwrap();
        let loop_end = body[attempts..].find("\n        }\n").map(|end| attempts + end).unwrap();
        assert!(record > loop_end, "after the candidate's tries, not inside them");
    }
}

#[cfg(test)]
mod managed_runtime_path_tests {
    use super::*;

    #[test]
    fn runtime_stage_cannot_shadow_an_existing_runtime_or_publish_missing_files() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
            ).unwrap();
            let data = fixture.path();
            let live = data.join("runtimes/java-runtime-gamma/17");
            let current = live.join("bin").join(JAVA_EXECUTABLE);
            fs::create_dir_all(current.parent().unwrap()).unwrap();
            fs::write(&current, b"previous").unwrap();
            let mut stage = create_runtime_stage(data).unwrap();
            let file = |path: PathBuf| Download {
                path, url: String::new(), size: Some(3), sha1: format!("{:x}", Sha1::digest(b"new")),
            };
            let manifest = file(stage.path().join("runtime-manifest.json"));
            let java = file(stage.path().join("bin").join(JAVA_EXECUTABLE));
            let library = file(stage.path().join("dependency.dll"));
            fs::create_dir_all(java.path.parent().unwrap()).unwrap();
            fs::write(&manifest.path, b"new").unwrap();
            fs::write(&java.path, b"new").unwrap();
            let found = java_candidates(&Config::default(), data);
            assert!(found.contains(&current));
            assert!(!found.contains(&java.path));
            let control = crate::downloads::DownloadControl::default();
            let files = [java, library];
            assert!(verify_runtime_files(&control, &manifest, &files).await.is_err());
            fs::write(&files[1].path, b"bad").unwrap();
            assert!(verify_runtime_files(&control, &manifest, &files).await.is_err());
            assert_eq!(fs::read(&current).unwrap(), b"previous");
            fs::write(&files[1].path, b"new").unwrap();
            verify_runtime_files(&control, &manifest, &files).await.unwrap();
            publish_runtime(&mut stage, &live).unwrap();
            assert_eq!(fs::read(&current).unwrap(), b"new");
            assert_eq!(fs::read(live.join("dependency.dll")).unwrap(), b"new");
            assert!(!stage.path().exists());
            let source = crate::storage::executable_source(include_str!("minecraft.rs"));
            let install = source.split_once("async fn install_official_java(").unwrap().1.split_once("\n}").unwrap().0;
            assert!(install.contains("let root = stage.path()"));
            assert!(install.find("verify_runtime_files(").unwrap() < install.find("inspect_java(").unwrap());
            assert!(install.find("inspect_java(").unwrap() < install.find("publish_runtime(").unwrap());
        });
    }

    #[test]
    fn runtime_cleanup_skips_active_recent_and_unrelated_folders() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let active = create_runtime_stage(fixture.path()).unwrap();
        let mut abandoned = create_runtime_stage(fixture.path()).unwrap();
        let old = abandoned.path().to_owned();
        abandoned.preserve();
        drop(abandoned);
        let parent = old.parent().unwrap();
        let other = parent.join("unrelated");
        fs::create_dir(&other).unwrap();
        let modified = fs::metadata(&old).unwrap().modified().unwrap();
        clean_runtime_stages(parent, modified + Duration::from_secs(24 * 3600));
        assert!(old.exists());
        clean_runtime_stages(parent, modified + Duration::from_secs(25 * 3600));
        assert!(!old.exists());
        assert!(!old.with_extension("lock").exists());
        assert!(active.path().is_dir() && other.is_dir());
    }

    #[test]
    fn java_discovery_sees_the_active_profile_runtime_without_executing_candidate() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(format!("managed-java-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        // Candidate bytes are deliberately not executable; discovery scans
        // filesystem locations independently of running java -version.
        let active = fixture.path().join("active-fallback");
        let game = fixture.path().join("isolated-game");
        let sentinels = [
            active.join("runtimes/java-runtime-gamma/fixture/bin").join(JAVA_EXECUTABLE),
            game.join("runtime/fixture/bin").join(JAVA_EXECUTABLE),
            fixture.path().join("nominal-primary/runtimes/fixture/bin").join(JAVA_EXECUTABLE),
        ];
        for file in &sentinels {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file,b"test path only").unwrap();
        }
        let config = Config { game_directory: game.to_string_lossy().into_owned(), ..Config::default() };
        let found = java_candidates(&config, &active);
        assert!(found.contains(&sentinels[0]));
        assert!(!found.contains(&sentinels[1]), "a game folder is not permission to probe executables");
        assert!(!found.contains(&sentinels[2]));
    }

    #[cfg(windows)]
    #[test]
    fn managed_java_aliases_share_one_candidate_and_cannot_bypass_verification() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                    .join(format!("java-alias-{}", uuid::Uuid::new_v4())),
            ).unwrap();
            let data = fixture.path().join("José");
            let relative = Path::new("runtimes/java-runtime-gamma/17.0.8");
            let root = data.join(relative);
            let java = root.join("bin").join(JAVA_EXECUTABLE);
            fs::create_dir_all(java.parent().unwrap()).unwrap();
            fs::write(&java, b"java").unwrap();
            let manifest = json!({"files": {"lib/security/cacerts": {
                "type":"file", "downloads":{"raw":{"url":"", "size":4, "sha1":format!("{:x}", Sha1::digest(b"cert"))}},
            }}});
            fs::write(root.join("runtime-manifest.json"), manifest.to_string()).unwrap();
            let alias = fixture.path().join("JOSÉ").join(relative).join("bin").join(JAVA_EXECUTABLE);
            assert!(alias.is_file());
            let managed = JavaRuntime {
                path: java.display().to_string(), version: "17.0.8".into(), major: 17, is_64bit: true,
            };
            let other = JavaRuntime { path: alias.display().to_string(), ..managed.clone() };
            let constraint = java_constraint(&json!({"javaVersion":{"majorVersion":17}}), None);
            let auto = Config::default();
            let selected = pick_intact_java(vec![managed, other.clone()], &auto, &data, &constraint).await;
            assert!(needs_official_install(&auto, &selected, &constraint), "the alias hid a missing certificate store");

            // Supply the same alternate spelling as the first discovery candidate.
            let pinned = Config { java_path: other.path, ..auto };
            let found = java_candidates(&pinned, &data);
            assert!(found.contains(&alias));
            assert!(!found.contains(&java), "probed the same runtime under both spellings");

            // The executable itself can disappear between discovery and selection.
            fs::remove_file(&java).unwrap();
            assert!(managed_runtime_root(&data, alias.to_str().unwrap()).is_some());
        });
    }

    #[test]
    fn h1_long_path_does_not_hide_managed_java() {
        let data = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                .join(format!("long-path-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let java = data.path().join("runtimes/java-runtime-gamma/17/bin").join(JAVA_EXECUTABLE);
        fs::create_dir_all(java.parent().unwrap()).unwrap();
        fs::write(&java, b"java").unwrap();
        let paths = std::env::join_paths((0..81).map(|i| data.path().join(format!("missing-{i}")))).unwrap();
        let found = java_candidates_with_path(&Config::default(), data.path(), Some(paths));
        assert!(found.contains(&java));
    }

    #[test]
    fn a_managed_runtime_that_lost_a_listed_file_is_not_reused() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                    .join(format!("damaged-java-{}", uuid::Uuid::new_v4())),
            ).unwrap();
            let data = crate::storage::to_process_path(&fixture.path().canonicalize().unwrap()).unwrap();
            let root = data.join("runtimes/java-runtime-gamma/17.0.8");
            let entry = |bytes: &[u8]| json!({"type": "file", "downloads": {"raw": {
                "url": "https://piston-data.mojang.com/v1/objects/fixture", "size": bytes.len(),
                "sha1": format!("{:x}", Sha1::digest(bytes)),
            }}});
            let manifest = json!({"files": {
                "bin": {"type": "directory"},
                "bin/java.exe": entry(b"java"),
                "bin/javaw.exe": entry(b"javaw"),
                "lib/security/cacerts": entry(b"certificates"),
            }});
            for (path, bytes) in [
                ("bin/java.exe", b"java".as_slice()),
                ("bin/javaw.exe", b"javaw".as_slice()),
                ("lib/security/cacerts", b"certificates"),
                ("runtime-manifest.json", &serde_json::to_vec(&manifest).unwrap()),
            ] {
                fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
                fs::write(root.join(path), bytes).unwrap();
            }
            let managed = JavaRuntime {
                path: root.join("bin").join(JAVA_EXECUTABLE).to_string_lossy().into_owned(),
                version: "17.0.8".into(),
                major: 17,
                is_64bit: true,
            };
            let system = JavaRuntime { path: "C:/java/21/bin/java.exe".into(), version: "21".into(), major: 21, is_64bit: true };
            let runtimes = vec![managed.clone(), system];
            let metadata = json!({"javaVersion": {"majorVersion": 17}});
            let constraint = java_constraint(&metadata, None);
            let auto = Config { java_auto_download: true, ..Config::default() };
            let pick = |config: Config| {
                let (runtimes, data, constraint) = (runtimes.clone(), &data, &constraint);
                async move { pick_intact_java(runtimes, &config, data, constraint).await }
            };
            assert_eq!(pick(auto.clone()).await.unwrap().path, managed.path);
            assert_eq!(pick(Config { java_path: managed.path.clone(), ..auto.clone() }).await.unwrap().major, 17);

            fs::remove_file(root.join("lib/security/cacerts")).unwrap();
            let selected = pick(auto.clone()).await;
            assert_eq!(selected.as_ref().unwrap().major, 21);
            // The required runtime is installed again through the staged path.
            assert!(needs_official_install(&auto, &selected, &constraint));
            let pinned = Config { java_path: managed.path.clone(), ..auto.clone() };
            let damaged = pick(pinned).await.unwrap_err();
            assert_eq!(crate::errors::expected(damaged.to_string()).code, "java.managedDamaged");
            #[cfg(windows)]
            {
                let windowed = JavaRuntime {
                    path: root.join("bin/javaw.exe").to_string_lossy().into_owned(),
                    ..managed.clone()
                };
                let pin = Config { java_path: windowed.path.clone(), ..auto.clone() };
                let error = pick_intact_java(vec![windowed], &pin, &data, &constraint).await.unwrap_err();
                assert_eq!(crate::errors::expected(error.to_string()).code, "java.managedDamaged");
            }
            let external = Config { java_path: runtimes[1].path.clone(), ..auto.clone() };
            assert_eq!(pick(external).await.unwrap().major, 21);
            // A path can still exist and no longer be a readable file.
            fs::create_dir(root.join("lib/security/cacerts")).unwrap();
            assert_eq!(pick(auto.clone()).await.unwrap().major, 21);
            fs::remove_dir(root.join("lib/security/cacerts")).unwrap();
            fs::write(root.join("lib/security/cacerts"), b"certificates").unwrap();
            let manifest = root.join("runtime-manifest.json");
            fs::remove_file(&manifest).unwrap();
            assert_eq!(pick(auto.clone()).await.unwrap().major, 21);
            fs::write(&manifest, br#"{"files":{}}"#).unwrap();
            assert_eq!(pick(auto.clone()).await.unwrap().major, 21);
            fs::remove_file(&manifest).unwrap();
            fs::create_dir(&manifest).unwrap();
            assert_eq!(pick(auto).await.unwrap().major, 21);
        });
    }

    const RUNTIME_MARKER_TEST: &str = ".voxelight-last-used";

    struct RuntimeSweepFixture {
        _holder: crate::instances::StagingDirectory,
        data: PathBuf,
        game: PathBuf,
    }

    impl RuntimeSweepFixture {
        fn new() -> Self {
            let holder = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target/core-tests")
                    .join(format!("runtime-sweep-{}", uuid::Uuid::new_v4())),
            )
            .unwrap();
            let data = holder.path().join("data");
            let game = holder.path().join("game");
            fs::create_dir_all(data.join("runtimes")).unwrap();
            fs::create_dir_all(&game).unwrap();
            Self { _holder: holder, data, game }
        }

        fn state(
            &self,
            mutate: impl FnOnce(&mut crate::models::Persisted),
        ) -> crate::storage::LauncherState {
            let config = crate::models::Config {
                game_directory: self.game.to_string_lossy().into_owned(),
                java_auto_download: true,
                ..crate::models::Config::default()
            };
            let mut config = config;
            config.normalize_game_folders();
            let mut persisted = crate::models::Persisted { config, ..Default::default() };
            mutate(&mut persisted);
            crate::storage::LauncherState::test_fixture(
                self.data.clone(),
                persisted,
                crate::storage::test_client(),
            )
        }

        fn runtime(&self, component: &str, version: &str, age: Option<Duration>) -> PathBuf {
            let root = self.data.join("runtimes").join(component).join(version);
            fs::create_dir_all(root.join("bin")).unwrap();
            fs::write(root.join("bin").join(JAVA_EXECUTABLE), b"java-bytes").unwrap();
            if let Some(age) = age {
                let marker = root.join(RUNTIME_MARKER_TEST);
                fs::write(&marker, b"").unwrap();
                set_age(&marker, age);
            }
            root
        }

        fn game_version(&self, id: &str, java_major: u32) {
            let directory = self.game.join("versions").join(id);
            fs::create_dir_all(&directory).unwrap();
            let metadata = json!({
                "id": id,
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "majorVersion": java_major }
            });
            fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
        }
    }

    fn set_age(path: &Path, age: Duration) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(std::time::SystemTime::now() - age).unwrap();
    }

    fn sweep_runtimes(state: &crate::storage::LauncherState) {
        crate::modpacks::cleanup_stale_pack_staging(state);
    }

    fn recent_file(path: &Path) -> bool {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age < Duration::from_secs(60))
    }

    fn removing_stage_folders(root: &Path) -> Vec<PathBuf> {
        fs::read_dir(root.join("runtime-staging"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.strip_prefix("removing-")
                            .is_some_and(|token| uuid::Uuid::parse_str(token).is_ok())
                    })
            })
            .collect()
    }

    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        let text = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &text(link), &text(target)])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
    }

    #[test]
    fn runtime_sweep_removes_runtime_unused_for_31_days_and_logs_it() {
        let fixture = RuntimeSweepFixture::new();
        let old = fixture.runtime(
            "java-runtime-gamma",
            "17.0.8",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(!old.exists(), "an unused runtime is removed");
        assert!(removing_stage_folders(&fixture.data).is_empty());
        let log = fs::read_to_string(state.data_dir.join("logs/launcher-current.log"))
            .expect("the sweep writes an info line");
        let info: Vec<_> = log.lines().filter(|line| line.contains(" [info] ")).collect();
        assert_eq!(info.len(), 1, "one info line for the sweep: {log}");
        assert!(info[0].contains("runtimes/java-runtime-gamma/17.0.8"), "{}", info[0]);
        assert!(info[0].contains("（10 字节）"), "{}", info[0]);
    }

    #[test]
    fn runtime_sweep_keeps_runtime_used_29_days_ago() {
        let fixture = RuntimeSweepFixture::new();
        let recent = fixture.runtime(
            "java-runtime-gamma",
            "17.0.8",
            Some(Duration::from_secs(29 * 24 * 60 * 60)),
        );
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(recent.is_dir(), "a runtime used 29 days ago stays");
    }

    #[test]
    fn runtime_sweep_keeps_a_runtime_without_marker_and_writes_one() {
        let fixture = RuntimeSweepFixture::new();
        let root = fixture.runtime("java-runtime-gamma", "17.0.8", None);
        let marker = root.join(RUNTIME_MARKER_TEST);
        assert!(!marker.exists());
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(root.is_dir(), "a runtime without a marker is kept");
        assert!(marker.is_file(), "the sweep creates the missing marker");
        assert!(recent_file(&marker));
    }

    #[cfg(windows)]
    #[test]
    fn runtime_sweep_keeps_pinned_runtimes_with_verbatim_and_different_case_paths() {
        let fixture = RuntimeSweepFixture::new();
        let global = fixture.runtime(
            "java-runtime-gamma",
            "17.0.8",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let instance = fixture.runtime(
            "java-runtime-delta",
            "21.0.1",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let global_pin = format!(
            r"\\?\{}",
            global.join("bin").join(JAVA_EXECUTABLE).display()
        );
        let instance_pin = instance
            .join("bin")
            .join(JAVA_EXECUTABLE)
            .to_string_lossy()
            .to_ascii_uppercase();
        let state = fixture.state(|persisted| {
            persisted.config.java_path = global_pin;
            persisted.instances.push(crate::models::Instance {
                id: "pinned".into(),
                version_id: "1.20.4".into(),
                java_path: Some(instance_pin),
                ..Default::default()
            });
        });
        sweep_runtimes(&state);
        assert!(global.is_dir(), "a pinned runtime is kept with a verbatim path");
        assert!(instance.is_dir(), "a pinned runtime is kept with another case");
    }

    #[test]
    fn runtime_sweep_keeps_newest_needed_runtime_and_removes_older_unused_one() {
        let fixture = RuntimeSweepFixture::new();
        fixture.game_version("1.20.4", 17);
        let older = fixture.runtime(
            "java-runtime-gamma",
            "17.0.8",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let newest = fixture.runtime(
            "java-runtime-gamma",
            "17.0.9",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(newest.is_dir(), "the newest runtime of a needed component stays");
        assert!(!older.exists(), "the older unused runtime of the same component goes");
    }

    #[test]
    fn runtime_sweep_keeps_newest_runtime_needed_by_a_managed_server() {
        let fixture = RuntimeSweepFixture::new();
        let older = fixture.runtime(
            "java-runtime-delta",
            "21.0.1",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let newest = fixture.runtime(
            "java-runtime-delta",
            "21.0.9",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let id = uuid::Uuid::new_v4().to_string();
        let directory = fixture.data.join("servers").join(&id);
        fs::create_dir_all(&directory).unwrap();
        let definition = json!({
            "id": id,
            "name": "Server fixture",
            "versionId": "1.21.1",
            "createdAt": "2026-01-01T00:00:00Z",
            "settings": {},
            "javaMajor": 21
        });
        fs::write(directory.join("server.json"), definition.to_string()).unwrap();
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(newest.is_dir(), "the newest runtime needed by a server stays");
        assert!(!older.exists(), "the older runtime needed by nothing goes");
    }

    #[test]
    fn runtime_sweep_keeps_java_for_an_imported_server_without_a_recorded_major() {
        let fixture = RuntimeSweepFixture::new();
        let old_age = Duration::from_secs(31 * 24 * 60 * 60);
        let needed = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
        let unrelated = fixture.runtime("java-runtime-gamma", "17.0.8", Some(old_age));
        let id = uuid::Uuid::new_v4().to_string();
        let directory = fixture.data.join("servers").join(&id);
        let metadata = directory
            .join("metadata/versions/1.21.1/1.21.1.json");
        fs::create_dir_all(metadata.parent().unwrap()).unwrap();
        fs::write(
            &metadata,
            json!({
                "id": "1.21.1",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "majorVersion": 21 },
                "libraries": []
            })
            .to_string(),
        )
        .unwrap();
        let definition = json!({
            "id": id,
            "name": "Imported server",
            "versionId": "1.21.1",
            "createdAt": "2026-01-01T00:00:00Z",
            "settings": {},
            "source": "imported"
        });
        fs::write(directory.join("server.json"), definition.to_string()).unwrap();
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(needed.is_dir(), "the server's version metadata keeps its Java 21 runtime");
        assert!(!unrelated.exists(), "an unrelated older runtime still goes");
    }

    #[test]
    fn runtime_sweep_keeps_runtime_needed_by_an_instance_outside_configured_folders() {
        let fixture = RuntimeSweepFixture::new();
        let old_age = Duration::from_secs(31 * 24 * 60 * 60);
        let needed = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
        let unrelated = fixture.runtime("java-runtime-gamma", "17.0.8", Some(old_age));
        let external = fixture._holder.path().join("external-game");
        let profile = external.join("versions/pack/pack.json");
        fs::create_dir_all(profile.parent().unwrap()).unwrap();
        fs::write(
            &profile,
            json!({
                "id": "pack",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "javaVersion": { "majorVersion": 21 },
                "libraries": []
            })
            .to_string(),
        )
        .unwrap();
        let state = fixture.state(|persisted| {
            persisted.instances.push(crate::models::Instance {
                id: "outside".into(),
                name: "Outside".into(),
                version_id: "pack".into(),
                game_folder: external.to_string_lossy().into_owned(),
                ..Default::default()
            });
        });
        sweep_runtimes(&state);
        assert!(needed.is_dir(), "the instance's own game folder keeps its Java 21 runtime");
        assert!(!unrelated.exists(), "an unrelated older runtime still goes");
    }

    #[test]
    fn runtime_sweep_keeps_java_8_for_a_version_without_java_version() {
        let fixture = RuntimeSweepFixture::new();
        let old_age = Duration::from_secs(31 * 24 * 60 * 60);
        let directory = fixture.game.join("versions/default8");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("default8.json"),
            json!({
                "id": "default8",
                "type": "release",
                "mainClass": "net.minecraft.client.main.Main",
                "libraries": []
            })
            .to_string(),
        )
        .unwrap();
        let legacy = fixture.runtime("jre-legacy", "1.8.0", Some(old_age));
        let unrelated = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(legacy.is_dir(), "launch defaults a profile without javaVersion to Java 8");
        assert!(!unrelated.exists(), "an unrelated older runtime still goes");
    }

    #[test]
    fn runtime_sweep_keeps_every_runtime_when_a_java_requirement_is_unknown() {
        let fixture = RuntimeSweepFixture::new();
        let old_age = Duration::from_secs(31 * 24 * 60 * 60);
        let gamma = fixture.runtime("java-runtime-gamma", "17.0.8", Some(old_age));
        let delta = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
        let id = uuid::Uuid::new_v4().to_string();
        let directory = fixture.data.join("servers").join(&id);
        fs::create_dir_all(&directory).unwrap();
        let definition = json!({
            "id": id,
            "name": "Unknown server",
            "versionId": "1.21.1",
            "createdAt": "2026-01-01T00:00:00Z",
            "settings": {},
            "source": "imported"
        });
        fs::write(directory.join("server.json"), definition.to_string()).unwrap();
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(gamma.is_dir() && delta.is_dir(), "an unknown requirement keeps every runtime");
        drop(state);

        // A corrupt installed version profile is also unknown.
        let broken = fixture.game.join("versions/broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("broken.json"), b"{not json").unwrap();
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(gamma.is_dir() && delta.is_dir(), "an unresolved installed profile keeps every runtime");
    }

    #[test]
    fn runtime_sweep_keeps_unknown_components_without_a_known_major() {
        let fixture = RuntimeSweepFixture::new();
        let root = fixture.runtime(
            "java-runtime-unknown",
            "1.0.0",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(root.is_dir(), "a component whose major cannot be told is kept");
    }

    #[test]
    fn runtime_sweep_keeps_everything_when_java_auto_download_is_false() {
        let fixture = RuntimeSweepFixture::new();
        let old = fixture.runtime(
            "java-runtime-gamma",
            "17.0.8",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let leftover = fixture.data.join("runtime-staging").join(format!(
            "removing-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&leftover).unwrap();
        fs::write(leftover.join("keep"), b"left").unwrap();
        let state = fixture.state(|persisted| {
            persisted.config.java_auto_download = false;
        });
        sweep_runtimes(&state);
        assert!(old.is_dir());
        assert!(leftover.is_dir(), "the whole sweep is skipped");
    }

    #[cfg(windows)]
    #[test]
    fn runtime_sweep_keeps_a_runtime_with_bin_java_open_whole() {
        let fixture = RuntimeSweepFixture::new();
        let root = fixture.runtime(
            "java-runtime-gamma",
            "17.0.8",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let java = root.join("bin").join(JAVA_EXECUTABLE);
        let held = fs::OpenOptions::new().read(true).open(&java).unwrap();
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(root.is_dir(), "the runtime stays whole while Java is open");
        assert!(java.is_file());
        assert!(root.join(RUNTIME_MARKER_TEST).is_file());
        assert!(removing_stage_folders(&fixture.data).is_empty());
        drop(held);
        sweep_runtimes(&state);
        assert!(!root.exists(), "the released runtime is swept next time");
    }

    #[cfg(windows)]
    #[test]
    fn runtime_sweep_skips_component_and_version_junctions_and_never_follows_inner_links() {
        let fixture = RuntimeSweepFixture::new();
        let old_age = Duration::from_secs(31 * 24 * 60 * 60);
        let outside_component = fixture.data.join("outside-component");
        let hidden_runtime = outside_component.join("17.0.8");
        fs::create_dir_all(hidden_runtime.join("bin")).unwrap();
        fs::write(hidden_runtime.join("bin").join(JAVA_EXECUTABLE), b"keep").unwrap();
        fs::write(hidden_runtime.join(RUNTIME_MARKER_TEST), b"").unwrap();
        set_age(&hidden_runtime.join(RUNTIME_MARKER_TEST), old_age);
        let component_link = fixture.data.join("runtimes").join("java-runtime-gamma");
        junction(&component_link, &outside_component);

        let outside_version = fixture.data.join("outside-version");
        fs::create_dir_all(outside_version.join("bin")).unwrap();
        fs::write(outside_version.join("bin").join(JAVA_EXECUTABLE), b"keep").unwrap();
        fs::write(outside_version.join(RUNTIME_MARKER_TEST), b"").unwrap();
        set_age(&outside_version.join(RUNTIME_MARKER_TEST), old_age);
        let delta = fixture.data.join("runtimes").join("java-runtime-delta");
        fs::create_dir_all(&delta).unwrap();
        let version_link = delta.join("21.0.1");
        junction(&version_link, &outside_version);

        let outside_inner = fixture.data.join("outside-inner");
        fs::create_dir_all(&outside_inner).unwrap();
        fs::write(outside_inner.join("keep.txt"), b"keep").unwrap();
        let inner_runtime = fixture.runtime(
            "java-runtime-epsilon",
            "25.0.1",
            Some(old_age),
        );
        let inner_link = inner_runtime.join("linked");
        junction(&inner_link, &outside_inner);

        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(hidden_runtime.is_dir(), "a component junction is never followed");
        assert!(hidden_runtime.join("bin").join(JAVA_EXECUTABLE).is_file());
        assert!(version_link.is_dir(), "a version junction is skipped");
        assert!(outside_version.join("bin").join(JAVA_EXECUTABLE).is_file());
        assert!(!inner_runtime.exists(), "the real unused runtime is removed");
        assert_eq!(
            fs::read(outside_inner.join("keep.txt")).unwrap(),
            b"keep",
            "a junction inside the removed runtime is removed as a link, not walked"
        );
        let _ = fs::remove_dir(&component_link);
        let _ = fs::remove_dir(&version_link);
    }

    #[test]
    fn runtime_sweep_does_not_run_while_the_operation_lock_is_held() {
        let fixture = RuntimeSweepFixture::new();
        let old = fixture.runtime(
            "java-runtime-gamma",
            "17.0.8",
            Some(Duration::from_secs(31 * 24 * 60 * 60)),
        );
        let state = fixture.state(|_| {});
        let held = state.operation.try_lock().unwrap();
        sweep_runtimes(&state);
        assert!(old.is_dir(), "the runtime sweep does not run under the lock");
        drop(held);
        sweep_runtimes(&state);
        assert!(!old.exists(), "the sweep runs once the lock is free");
    }

    #[test]
    fn runtime_sweep_removes_only_removing_uuid_folders_from_runtime_staging() {
        let fixture = RuntimeSweepFixture::new();
        let staging = fixture.data.join("runtime-staging");
        let leftover = staging.join(format!("removing-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(leftover.join("bin")).unwrap();
        fs::write(leftover.join("bin").join(JAVA_EXECUTABLE), b"old").unwrap();
        let keeping = staging.join(format!("other-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&keeping).unwrap();
        fs::write(keeping.join("keep.txt"), b"keep").unwrap();
        let active = staging.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&active).unwrap();
        fs::write(active.join("part.bin"), b"active").unwrap();
        let note = staging.join("notes.txt");
        fs::write(&note, b"note").unwrap();
        let state = fixture.state(|_| {});
        sweep_runtimes(&state);
        assert!(!leftover.exists(), "the later sweep finishes a leftover removal");
        assert!(keeping.join("keep.txt").is_file(), "other folders are left alone");
        assert!(active.join("part.bin").is_file(), "active runtime stages stay");
        assert!(note.is_file());
    }

    #[test]
    fn picking_a_managed_runtime_refreshes_the_last_used_marker() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(format!("runtime-pick-{}", uuid::Uuid::new_v4())),
        )
        .unwrap();
        let data = fixture.path().join("data");
        let root = data.join("runtimes/java-runtime-gamma/17.0.8");
        let bytes = b"java";
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin").join(JAVA_EXECUTABLE), bytes).unwrap();
        let manifest = json!({"files": {
            "bin": {"type": "directory"},
            "bin/java.exe": {"type": "file", "downloads": {"raw": {
                "url": "",
                "size": bytes.len(),
                "sha1": format!("{:x}", Sha1::digest(bytes))
            }}}
        }});
        fs::write(root.join("runtime-manifest.json"), manifest.to_string()).unwrap();
        let marker = root.join(RUNTIME_MARKER_TEST);
        fs::write(&marker, b"").unwrap();
        set_age(&marker, Duration::from_secs(31 * 24 * 60 * 60));
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert!(runtime.block_on(managed_runtime_intact(&root)), "the marker is not part of the manifest");
        let managed = JavaRuntime {
            path: root.join("bin").join(JAVA_EXECUTABLE).to_string_lossy().into_owned(),
            version: "17.0.8".into(),
            major: 17,
            is_64bit: true,
        };
        let constraint = java_constraint(&json!({"javaVersion": {"majorVersion": 17}}), None);
        let auto = Config::default();
        let selected = runtime
            .block_on(pick_intact_java(vec![managed.clone()], &auto, &data, &constraint))
            .unwrap();
        assert_eq!(selected.path, managed.path);
        assert!(recent_file(&marker), "picking a managed runtime refreshes the marker");
    }
}
