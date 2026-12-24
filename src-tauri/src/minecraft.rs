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
            if matches!(&error, TransferError::Other(message) if message == crate::errors::network::Error::Authentication.code()) {
                return Err(crate::errors::network::Error::Authentication.code().into());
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
    if crate::errors::network::Error::is_code(error) || error == "Mojang 未提供此 Java 主版本的运行时组件" {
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
mod tests;

#[cfg(test)]
mod managed_runtime_path_tests;
