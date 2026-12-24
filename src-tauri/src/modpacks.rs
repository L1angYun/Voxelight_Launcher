//! Standards-based Modrinth and CurseForge pack import/export into new instances.
use crate::path_grants::{PathGrants, PathUse};
use crate::{
    instance_icon::{self, PackIconFormat, PACK_ICON_LIMIT, PACK_ICON_SUBDIRECTORY},
    instances::{self, checked_absolute, FileRecord},
    models::Instance,
    storage::{safe_join, validate_id, LauncherState},
};
use futures_util::StreamExt;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha512};
use std::path::PathBuf;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tauri::{AppHandle, State};
use tokio::io::AsyncWriteExt;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

#[path = "pack_update.rs"]
pub(crate) mod pack_update;

const MAX_PACK_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub(crate) const MAX_ZIP_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub(crate) const MAX_METADATA: usize = 16 * 1024 * 1024;
const API: &str = "https://api.modrinth.com/v2";

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackIndex {
    format_version: u32,
    game: String,
    version_id: String,
    name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    files: Vec<PackFile>,
    dependencies: BTreeMap<String, String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackFile {
    path: String,
    hashes: BTreeMap<String, String>,
    downloads: Vec<String>,
    file_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    env: Option<BTreeMap<String, String>>,
}
#[derive(Clone, Deserialize)]
struct ApiVersion {
    id: String,
    project_id: String,
    name: String,
    version_number: String,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    loaders: Vec<String>,
    date_published: String,
    files: Vec<ApiFile>,
}
#[derive(Clone, Deserialize)]
struct ApiFile {
    url: String,
    filename: String,
    primary: bool,
    size: u64,
    hashes: BTreeMap<String, String>,
}
#[derive(Deserialize)]
struct ApiProject {
    id: String,
    title: String,
    project_type: String,
    // Malformed optional artwork metadata must not stop a pack install.
    #[serde(default)]
    icon_url: Value,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackVersion {
    pub id: String,
    pub name: String,
    pub version_number: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub date_published: String,
    pub size: u64,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PackImportResult {
    pub instance: Instance,
    pub downloaded: usize,
    pub skipped_optional: usize,
    pub warnings: Vec<String>,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PackExportResult {
    pub path: String,
    pub download_files: usize,
    pub override_files: usize,
    pub warnings: Vec<String>,
}

fn identifier(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err("整合包项目或版本标识无效".into());
    }
    Ok(())
}
fn allowed_download(value: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(value).map_err(|_| "整合包下载地址无效")?;
    let allowed = [
        "cdn.modrinth.com",
        "github.com",
        "raw.githubusercontent.com",
        "gitlab.com",
        "objects.githubusercontent.com",
        "release-assets.githubusercontent.com",
        "github-releases.githubusercontent.com",
        "mediafilez.forgecdn.net",
        "edge.forgecdn.net",
        "media.forgecdn.net",
    ];
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || !allowed.contains(&url.host_str().unwrap_or(""))
    {
        return Err("整合包文件下载地址不在受信任 HTTPS 来源列表中".into());
    }
    Ok(url)
}
fn client(state: &LauncherState, download: bool) -> Result<reqwest::Client, String> {
    let policy = if download {
        crate::request_pacing::redirect_policy(
            |next, _| allowed_download(next).is_ok(),
            "下载重定向过多",
            "下载跳转到不受信任来源",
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
        .timeout(Duration::from_secs(if download { 900 } else { 60 }))
        .redirect(policy);
    crate::network::for_state_builder(state, builder)?
        .build()
        .map_err(|_| "无法创建整合包网络客户端".into())
}

fn project_icon_request(state: &LauncherState, url: Option<&str>) -> Option<reqwest::RequestBuilder> {
    let url = allowed_download(url?).ok()?;
    Some(client(state, true).ok()?.get(url))
}

async fn download_project_icon(request: reqwest::RequestBuilder) -> Option<(PackIconFormat, Vec<u8>)> {
    let mut response = request.timeout(Duration::from_secs(10)).send().await.ok()?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size > PACK_ICON_LIMIT as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > PACK_ICON_LIMIT {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some((PackIconFormat::from_bytes(&bytes)?, bytes))
}

async fn write_project_icon(
    directory: &Path,
    format: PackIconFormat,
    bytes: &[u8],
) -> Option<PathBuf> {
    let directory = checked_absolute(directory).ok()?;
    let file_name = format.file_name();
    let mut target = safe_join(&directory, file_name).ok()?;
    if target.exists() {
        // Keep the bytes from the pack override (and its lock checksum).
        let storage = safe_join(&directory, PACK_ICON_SUBDIRECTORY).ok()?;
        fs::create_dir_all(&storage).ok()?;
        target = safe_join(&storage, file_name).ok()?;
    }
    let part = safe_join(target.parent()?, &format!(".icon-{}.part", uuid::Uuid::new_v4())).ok()?;
    let mut part = crate::download_io::DownloadPart::create(part).ok()?;
    part.file().write_all(bytes).await.ok()?;
    part.file().flush().await.ok()?;
    part.publish_new(&target).ok()?;
    Some(target)
}

/// Run after registration. A missing, invalid or unwritable icon leaves the
/// successful install and its embedded icon (if any) intact.
async fn keep_project_icon(
    state: &LauncherState,
    result: &mut PackImportResult,
    request: Option<reqwest::RequestBuilder>,
) {
    let Some(request) = request else { return };
    let directory = Path::new(&result.instance.game_directory);
    if result.instance.icon_path.as_deref().is_some_and(|path| {
        instance_icon::pack_icon_relative(directory, Path::new(path)).is_none()
    }) {
        return;
    }
    let Some((format, bytes)) = download_project_icon(request).await else {
        return;
    };
    let Some(path) = write_project_icon(directory, format, &bytes).await else {
        return;
    };
    let saved = state.update(|data| {
        let instance = data.instances.iter_mut()
            .find(|instance| instance.id == result.instance.id)
            .ok_or("实例不存在")?;
        if !crate::storage::same_optional_profile_path(
            instance.icon_path.as_deref(),
            result.instance.icon_path.as_deref(),
        )
            || !crate::storage::same_profile_path(
                &instance.game_directory,
                &result.instance.game_directory,
            )
        {
            return Err(crate::errors::STORAGE_STATE_CHANGED.into());
        }
        instance.icon_path = Some(crate::storage::display_profile_path(&path));
        Ok(instance.clone())
    });
    match saved {
        Ok(instance) => result.instance = instance,
        Err(_) => {
            let _ = fs::remove_file(path);
        }
    }
}

pub(crate) const PLATFORM_UNREACHABLE: &str = "整合包平台连接失败，请检查网络";
pub(crate) const NOT_MRPACK: &str = "所选版本不是标准 .mrpack 文件";
/// Followed by the status and a hint.
pub(crate) const PLATFORM_REFUSED: &str = "整合包平台请求失败（HTTP ";
pub(crate) const PLATFORM_INTERRUPTED: &str = "整合包元数据传输失败";

async fn json_response<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T, String> {
    let response = crate::resources::send_modrinth(request, PLATFORM_UNREACHABLE).await?;
    json_body(response).await
}

/// Like `json_response`, with something the platform no longer has (404 or
/// 410) as `None`; every other failure is still an error.
async fn json_response_or_missing<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<Option<T>, String> {
    let response = crate::resources::send_modrinth(request, PLATFORM_UNREACHABLE).await?;
    if matches!(response.status().as_u16(), 404 | 410) {
        return Ok(None);
    }
    json_body(response).await.map(Some)
}

async fn json_body<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, String> {
    if !response.status().is_success() {
        return Err(format!(
            "{PLATFORM_REFUSED}{}）；CurseForge 请求请检查自己的 API Key 和分发权限",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_METADATA as u64)
    {
        return Err("整合包元数据过大".into());
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| PLATFORM_INTERRUPTED)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_METADATA {
            return Err("整合包元数据超过限制".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "整合包平台返回的数据格式无效".into())
}
fn primary(version: &ApiVersion) -> Result<&ApiFile, String> {
    version
        .files
        .iter()
        .find(|f| f.primary)
        .or_else(|| version.files.first())
        .ok_or_else(|| "整合包版本没有下载文件".into())
}
fn valid_hash(value: &str, size: usize) -> bool {
    value.len() == size && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn hashes(path: &Path) -> Result<(String, String, u64), String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut a = Sha1::new();
    let mut b = Sha512::new();
    let mut size = 0;
    let mut buffer = [0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        a.update(&buffer[..n]);
        b.update(&buffer[..n]);
    }
    Ok((
        format!("{:x}", a.finalize()),
        format!("{:x}", b.finalize()),
        size,
    ))
}

/// Marks a cache hit as used so the startup sweep keeps it for another 30 days.
fn touch_cache_file(path: &Path) {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.access_mode(0x100); // FILE_WRITE_ATTRIBUTES
    }
    #[cfg(not(windows))]
    options.write(true);
    if let Ok(file) = options.open(path) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// A path segment shaped like a Windows 8.3 short name (`~` then a digit).
/// Such a path may later resolve to another file through the alias, so the
/// lock never treats it as a managed download; matching too much only makes
/// the file an override, which is the safe side.
pub(crate) fn short_name_shaped(path: &str) -> bool {
    path.split('/').any(|part| {
        part.split('~')
            .skip(1)
            .any(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    })
}

struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Earlier versions kept every downloaded `<uuid>.mrpack`. Remove such files
/// once they are older than `min_age`; a younger one may still be importing in
/// another launcher that shares this data directory.
fn sweep_pack_downloads(directory: &Path, min_age: std::time::Duration) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        // A downloaded archive, or the copy stage_copy was making when the launcher stopped.
        let Some(id) = name.to_str().and_then(|name| {
            name.strip_suffix(".mrpack")
                .or_else(|| name.strip_suffix(".zip"))
                .or_else(|| name.strip_prefix(".pack-stage-").and_then(|rest| rest.strip_suffix(".part")))
        }) else {
            continue;
        };
        if !uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.hyphenated().to_string() == id) {
            continue;
        }
        let Ok(stat) = fs::symlink_metadata(entry.path()) else { continue };
        let old = stat
            .modified()
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age >= min_age);
        if stat.is_file() && old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// The receipt is taken from the copy in the stage, so neither a stale cache
/// entry nor a change between hashing and copying can produce a false receipt.
fn staged_receipt(
    target: &Path,
    downloaded: bool,
    matches: impl Fn(&(String, String, u64)) -> bool,
) -> Result<VerifiedPackFile, String> {
    let checked = (|| {
        let (sha1, sha512, size) = hashes(target)?;
        let sha256 = instances::sha256(target)?;
        Ok::<_, String>(((sha1, sha512, size), sha256))
    })();
    match checked {
        Ok((values, sha256)) if matches(&values) => {
            let mut receipt = VerifiedPackFile::receipt(downloaded, values);
            receipt.sha256 = sha256;
            Ok(receipt)
        }
        other => {
            let _ = fs::remove_file(target);
            Err(other.err().unwrap_or_else(|| "整合包文件复制后校验失败".into()))
        }
    }
}

struct VerifiedPackFile {
    downloaded: bool,
    sha1: String,
    sha512: String,
    sha256: String,
    size: u64,
}

impl VerifiedPackFile {
    fn receipt(downloaded: bool, (sha1, sha512, size): (String, String, u64)) -> Self {
        Self { downloaded, sha1, sha512, sha256: String::new(), size }
    }

    fn lock_entry(self, path: String) -> LockedPackFile {
        LockedPackFile {
            path,
            sha1: self.sha1,
            sha512: self.sha512,
            size: self.size,
            project_id: None,
            file_id: None,
            sha256: self.sha256,
        }
    }
}

async fn fetch_verified(
    state: &LauncherState,
    urls: &[String],
    target: &Path,
    size: u64,
    expected: &BTreeMap<String, String>,
) -> Result<VerifiedPackFile, String> {
    if size == 0 || size > MAX_ARCHIVE_BYTES {
        return Err("单个整合包文件大小无效或超过 2 GiB".into());
    }
    let sha512 = expected.get("sha512");
    let sha1 = expected.get("sha1");
    if sha512.is_none() && sha1.is_none() {
        return Err("文件没有可核验的 SHA-512 或 SHA-1，拒绝安装".into());
    }
    if sha512.is_some_and(|v| !valid_hash(v, 128)) || sha1.is_some_and(|v| !valid_hash(v, 40)) {
        return Err("文件校验值格式无效".into());
    }
    let matches = |values: &(String, String, u64)| {
        values.2 == size
            && sha1.is_none_or(|v| v.eq_ignore_ascii_case(&values.0))
            && sha512.is_none_or(|v| v.eq_ignore_ascii_case(&values.1))
    };
    let cache_root = checked_absolute(&state.data_dir.join("pack-cache"))?;
    fs::create_dir_all(&cache_root).map_err(|e| e.to_string())?;
    let cache_key = sha512
        .or(sha1)
        .ok_or("文件缺少校验值")?
        .to_ascii_lowercase();
    let cache = safe_join(&cache_root, &format!("{cache_key}.bin"))?;
    let cached = if cache.is_file() { Some(hashes(&cache)?) } else { None };
    if cached.filter(&matches).is_some() {
        touch_cache_file(&cache);
        return stage_copy(&cache, target, false, &matches).await;
    }
    let network = client(&state, true)?;
    // Parts of 1 MiB or more continue across attempts, cancels and restarts
    // (U0266); a part held by another download falls back to a part of our own.
    let parts = crate::parts::PartStore::new(cache_root.join(".parts"));
    let key = if size >= crate::parts::RESUME_MIN {
        match (sha512, sha1) {
            (Some(hex), _) => crate::parts::PartKey::new(crate::parts::Algo::Sha512, hex, size),
            (None, Some(hex)) => crate::parts::PartKey::new(crate::parts::Algo::Sha1, hex, size),
            (None, None) => None,
        }
    } else {
        None
    };
    let mut allowed = Vec::new();
    let mut rejected = None;
    for url in urls.iter().take(8) {
        match allowed_download(url) {
            Ok(url) => allowed.push(url),
            Err(error) => rejected = Some(error),
        }
    }
    let download = PackFileDownload { network: &network, parts: &parts, key: key.as_ref(), cache_root: &cache_root, cache: &cache, size };
    download.into_cache(&allowed, &state.control, &trusted_response, &matches, rejected).await?;
    stage_copy(&cache, target, true, &matches).await
}

/// Every try of one modpack file at one URL, including tries that continued its part.
const MAX_PACK_FILE_TRIES: usize = 12;

/// One modpack file on its way into the content-addressed cache.
struct PackFileDownload<'a> {
    network: &'a reqwest::Client,
    parts: &'a crate::parts::PartStore,
    key: Option<&'a crate::parts::PartKey>,
    cache_root: &'a Path,
    cache: &'a Path,
    size: u64,
}

impl PackFileDownload<'_> {
    /// Brings the verified file into the cache from `urls`. As for game files:
    /// a try that continued the part is free, a stall and a discarded part get
    /// one more try at the same URL, tries per URL are capped, and bytes an
    /// earlier URL wrote are not thrown away for another origin.
    async fn into_cache(
        &self,
        urls: &[reqwest::Url],
        control: &crate::downloads::DownloadControl,
        check: &ResponseCheck,
        matches: &(dyn Fn(&(String, String, u64)) -> bool + Sync),
        rejected: Option<String>,
    ) -> Result<(), String> {
        let mut slot = None;
        let mut last_error = rejected.unwrap_or_else(|| "整合包没有受支持的下载地址".to_owned());
        let mut written_here = false;
        for (index, url) in urls.iter().enumerate() {
            let origin = crate::parts::origin(url);
            // A server that asked to wait: another URL is tried at once, the
            // last one waits out a short wait.
            let budget = if index + 1 < urls.len() { Duration::ZERO } else { crate::request_pacing::RETRY_BUDGET };
            let (mut tries, mut refetched, mut restalled) = (0, false, false);
            loop {
                tries += 1;
                control.checkpoint().await?;
                if slot.is_none() {
                    slot = self.key.and_then(|key| self.parts.open(key, self.size).ok().flatten());
                }
                let protect = written_here && slot.as_ref().is_some_and(|part| part.holds_bytes_from_another(&origin));
                // A complete part is verified and published without a request.
                if protect || !slot.as_ref().is_some_and(crate::parts::ResumablePart::complete) {
                    let wait = crate::request_pacing::wait_for_origin(&origin, budget);
                    if let Err(failure) = control.during_cancellable_io(wait).await? {
                        last_error = format!("整合包文件下载失败（HTTP {}）", failure.status);
                        break;
                    }
                }
                let before = slot.as_ref().map(crate::parts::ResumablePart::mark);
                let result = if slot.is_some() && !protect {
                    match fetch_part(self.network, url, &mut slot, self.size, control, check).await {
                        Ok(values) => self.publish_part(&mut slot, &values, matches).await,
                        Err(error) => Err(error),
                    }
                } else {
                    let whole = fetch_whole(self.network, url, self.cache_root, self.cache, self.size, control, check, &|values: &(String, String, u64)| matches(values)).await;
                    if whole.is_ok() && protect {
                        if let Some(part) = slot.take() {
                            part.discard();
                        }
                    }
                    whole.map(|_| ())
                };
                let error = match result {
                    Ok(()) => return Ok(()),
                    Err(error) if error == crate::network::Error::Authentication.code() => return Err(error),
                    Err(error) => error,
                };
                let after = slot.as_ref().map(crate::parts::ResumablePart::mark);
                let progressed = crate::parts::progressed(before.as_ref(), after.as_ref());
                written_here = slot.is_some() && (written_here || crate::parts::wrote(before.as_ref(), after.as_ref()));
                let discarded = before.is_some() && slot.is_none();
                let stalled = error == crate::parts::STALLED;
                let again = progressed || (discarded && !refetched) || (stalled && !restalled);
                refetched |= discarded;
                restalled |= stalled;
                last_error = error;
                control.checkpoint().await?;
                if !again || tries >= MAX_PACK_FILE_TRIES {
                    break;
                }
                control.during_cancellable_io(tokio::time::sleep(std::time::Duration::from_millis(500))).await?;
            }
        }
        Err(last_error)
    }

    /// Checks the whole part and moves it into the cache; a part that fails is discarded.
    async fn publish_part(
        &self,
        slot: &mut Option<crate::parts::ResumablePart>,
        values: &(String, String, u64),
        matches: &(dyn Fn(&(String, String, u64)) -> bool + Sync),
    ) -> Result<(), String> {
        let part = slot.take().ok_or("下载分片不可用")?;
        if !matches(values) {
            part.discard();
            return Err("整合包文件哈希或大小校验失败".into());
        }
        checked_absolute(self.cache)?;
        crate::parts::publish_off_task(part, self.cache).await.map_err(|e| e.to_string())
    }
}

/// The modpack client's transfers use the task's cancel, pause, throttle and stall limit.
impl crate::parts::Hooks for &crate::downloads::DownloadControl {
    async fn cancellable<F: std::future::Future>(&self, future: F) -> Result<F::Output, String> {
        self.during_cancellable_io(future).await
    }
    async fn checkpoint(&self) -> Result<(), String> {
        crate::downloads::DownloadControl::checkpoint(self).await
    }
    async fn throttle(&self, bytes: usize) -> Result<(), String> {
        crate::downloads::DownloadControl::throttle(self, bytes).await
    }
    fn stall_limit(&self) -> std::time::Duration {
        crate::downloads::DownloadControl::stall_limit(self)
    }
    async fn wait_for_stall(&self) {
        crate::downloads::DownloadControl::wait_for_stall(self).await
    }
    fn connections(&self) -> Option<&crate::downloads::Connections> {
        Some(crate::downloads::DownloadControl::connections(self))
    }
}

/// Where a response came from after redirects; tests pass a local server.
type ResponseCheck = dyn Fn(&reqwest::Response) -> Result<(), String> + Sync;

fn trusted_response(response: &reqwest::Response) -> Result<(), String> {
    allowed_download(response.url().as_str()).map(|_| ())
}

/// One attempt through the resumable part; returns the hashes of the whole part.
async fn fetch_part(
    network: &reqwest::Client,
    url: &reqwest::Url,
    slot: &mut Option<crate::parts::ResumablePart>,
    size: u64,
    control: &crate::downloads::DownloadControl,
    check: &ResponseCheck,
) -> Result<(String, String, u64), String> {
    let mut a = Sha1::new();
    let mut b = Sha512::new();
    crate::parts::transfer(network.get(url.clone()), url, slot, size, &control, check, &mut |bytes| {
        a.update(bytes);
        b.update(bytes);
    })
    .await?;
    Ok((format!("{:x}", a.finalize()), format!("{:x}", b.finalize()), size))
}

/// One attempt in one go (small files, or a part held elsewhere). The part is
/// owned before the first await and removed however the attempt ends.
async fn fetch_whole(
    network: &reqwest::Client,
    url: &reqwest::Url,
    cache_root: &Path,
    cache: &Path,
    size: u64,
    control: &crate::downloads::DownloadControl,
    check: &ResponseCheck,
    matches: &impl Fn(&(String, String, u64)) -> bool,
) -> Result<(String, String, u64), String> {
    use crate::parts::within_stall;
    let request = network.get(url.clone()).timeout(crate::parts::TRANSFER_TIMEOUT);
    let origin = crate::parts::origin(url);
    let _connection = crate::parts::connection(&control).await?;
    // Another request may have been asked to wait while this one waited for its connection.
    if let Some(failure) = crate::request_pacing::cooldown(&origin) {
        return Err(format!("整合包文件下载失败（HTTP {}）", failure.status));
    }
    let response = crate::parts::transfer_response(within_stall(&control, request.send()).await?)
        .map_err(|error| if error == crate::network::Error::Authentication.code() {
            error
        } else {
            "整合包文件下载失败".into()
        })?;
    if !response.status().is_success() {
        // The wait the server asks for holds for every later request to it.
        let failure = crate::request_pacing::HttpFailure::from_response(&response);
        failure.record(&crate::parts::origin(response.url()), Duration::from_millis(500));
        return Err(format!("整合包文件下载失败（HTTP {}）", failure.status));
    }
    check(&response)?;
    if response.content_length().is_some_and(|n| n != size) {
        return Err("整合包文件声明大小不一致".into());
    }
    let mut part = crate::download_io::DownloadPart::create_locked(safe_join(
        cache_root,
        &format!(".pack-download-{}.part", uuid::Uuid::new_v4()),
    )?)
    .map_err(|e| e.to_string())?;
    let mut stream = response.bytes_stream();
    let mut a = Sha1::new();
    let mut b = Sha512::new();
    let mut count = 0u64;
    while let Some(chunk) = within_stall(&control, stream.next()).await? {
        control.checkpoint().await?;
        let chunk = chunk.map_err(|_| "整合包文件传输中断")?;
        control.throttle(chunk.len()).await?;
        count = count.saturating_add(chunk.len() as u64);
        if count > size {
            return Err("整合包文件超过声明大小".into());
        }
        a.update(&chunk);
        b.update(&chunk);
        part.file().write_all(&chunk).await.map_err(|e| e.to_string())?;
    }
    part.file().sync_all().await.map_err(|e| e.to_string())?;
    let values = (format!("{:x}", a.finalize()), format!("{:x}", b.finalize()), count);
    if !matches(&values) {
        return Err("整合包文件哈希或大小校验失败".into());
    }
    checked_absolute(cache)?;
    part.publish(cache).map_err(|e| e.to_string())?;
    Ok(values)
}

/// Copies a verified cache file into the stage without replacing anything
/// there (H08): through a part beside the target, then a no-replace move.
async fn stage_copy(
    cache: &Path,
    target: &Path,
    downloaded: bool,
    matches: &impl Fn(&(String, String, u64)) -> bool,
) -> Result<VerifiedPackFile, String> {
    let parent = target.parent().ok_or("整合包文件目标缺少父目录")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut part = crate::download_io::DownloadPart::create(parent.join(format!(".pack-stage-{}.part", uuid::Uuid::new_v4())))
        .map_err(|e| e.to_string())?;
    let mut input = tokio::fs::File::open(cache).await.map_err(|e| e.to_string())?;
    tokio::io::copy(&mut input, part.file()).await.map_err(|e| e.to_string())?;
    part.file().sync_all().await.map_err(|e| e.to_string())?;
    part.publish_new(target).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "整合包目标文件已存在，拒绝覆盖".to_owned()
        } else {
            error.to_string()
        }
    })?;
    staged_receipt(target, downloaded, matches)
}

/// Validate all ZIP member paths, case collisions, symlinks and total expanded size before extraction.
#[cfg(test)]
fn inspect_zip(archive: &Path) -> Result<(), String> {
    inspect_zip_limits(archive, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES)
}
#[cfg(test)]
fn inspect_zip_limits(
    archive: &Path,
    archive_limit: u64,
    total_limit: u64,
    file_limit: u64,
) -> Result<(), String> {
    inspect_zip_limits_controlled(archive, archive_limit, total_limit, file_limit, None)
}

pub(crate) fn inspect_zip_limits_controlled(
    archive: &Path,
    archive_limit: u64,
    total_limit: u64,
    file_limit: u64,
    state: Option<&LauncherState>,
) -> Result<(), String> {
    checked_absolute(archive)?;
    if fs::metadata(archive).map_err(|e| e.to_string())?.len() > archive_limit {
        return Err("压缩包大小超过此导入类型的限制".into());
    }
    let mut zip = open_zip_checked(archive)?;
    inspect_zip_reader(&mut zip, total_limit, file_limit, state)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZipPreflightError {
    TooManyEntries,
    DirectoryTooLarge,
    Invalid,
}

#[derive(Debug, Clone, Copy)]
struct ZipDeclaration {
    entries: u64,
    directory_offset: u64,
    directory_size: u64,
}

/// Reads the ZIP end records before the parser builds its index, so a forged
/// header cannot request a large allocation or point outside the real file.
pub(crate) fn preflight_zip_file(
    file: &mut fs::File,
    max_entries: u64,
    max_directory_size: u64,
) -> Result<(), ZipPreflightError> {
    let declaration = declared_zip_directory(file)?;
    if declaration.entries > max_entries {
        return Err(ZipPreflightError::TooManyEntries);
    }
    if declaration.directory_size > max_directory_size {
        return Err(ZipPreflightError::DirectoryTooLarge);
    }
    let length = file.metadata().map_err(|_| ZipPreflightError::Invalid)?.len();
    if declaration.directory_offset > length
        || declaration.directory_size > length - declaration.directory_offset
    {
        return Err(ZipPreflightError::Invalid);
    }
    Ok(())
}

fn declared_zip_directory(file: &mut fs::File) -> Result<ZipDeclaration, ZipPreflightError> {
    const END: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
    const LOCATOR: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
    let length = file.metadata().map_err(|_| ZipPreflightError::Invalid)?.len();
    // The reader searches the last 22 bytes plus the 64 KiB comment window and
    // tolerates a little trailing garbage. Include the locator and enough of
    // that window that a maximum-length comment still resolves its locator.
    let tail = length.min(22 + 65_535 + 20 + 1024) as usize;
    if tail < 22 {
        return Err(ZipPreflightError::Invalid);
    }
    let mut bytes = vec![0u8; tail];
    file.seek(SeekFrom::End(-(tail as i64))).map_err(|_| ZipPreflightError::Invalid)?;
    file.read_exact(&mut bytes).map_err(|_| ZipPreflightError::Invalid)?;
    let base = length - tail as u64;
    let at = (0..=tail - 22)
        .rev()
        .find(|&index| {
            bytes[index..index + 4] == END
                && index
                    + 22
                    + usize::from(u16::from_le_bytes([bytes[index + 20], bytes[index + 21]]))
                    <= tail
        })
        .ok_or(ZipPreflightError::Invalid)?;
    let entries_on_disk = u16::from_le_bytes([bytes[at + 8], bytes[at + 9]]);
    let mut entries = u64::from(u16::from_le_bytes([bytes[at + 10], bytes[at + 11]]));
    let mut directory_size =
        u64::from(u32::from_le_bytes(bytes[at + 12..at + 16].try_into().expect("four bytes")));
    let mut directory_offset =
        u64::from(u32::from_le_bytes(bytes[at + 16..at + 20].try_into().expect("four bytes")));
    let uses_zip64 = entries_on_disk == 0xFFFF
        || entries == 0xFFFF
        || directory_size == 0xFFFF_FFFF
        || directory_offset == 0xFFFF_FFFF;
    if uses_zip64 {
        if let Some(locator) = at
            .checked_sub(20)
            .filter(|&index| bytes[index..index + 4] == LOCATOR)
        {
            let locator_disk =
                u32::from_le_bytes(bytes[locator + 4..locator + 8].try_into().expect("four bytes"));
            let record_offset = u64::from_le_bytes(
                bytes[locator + 8..locator + 16].try_into().expect("eight bytes"),
            );
            let number_of_disks =
                u32::from_le_bytes(bytes[locator + 16..locator + 20].try_into().expect("four bytes"));
            let absolute_locator = base + locator as u64;
            if number_of_disks > 1
                || record_offset >= absolute_locator
                || record_offset > length
                || length - record_offset < 56
            {
                return Err(ZipPreflightError::Invalid);
            }
            let record =
                find_zip64_end_record(file, record_offset, absolute_locator, locator_disk)?;
            entries = record.entries;
            directory_size = record.directory_size;
            directory_offset = record.directory_offset;
        }
    }
    file.seek(SeekFrom::Start(0)).map_err(|_| ZipPreflightError::Invalid)?;
    Ok(ZipDeclaration { entries, directory_offset, directory_size })
}

/// The locator stores the ZIP64 end record offset relative to the start of the
/// ZIP image, which a self-extracting prefix shifts. Scan the range between
/// that relative offset and the locator for the record the reader accepts.
fn find_zip64_end_record(
    file: &mut fs::File,
    start: u64,
    end: u64,
    locator_disk: u32,
) -> Result<ZipDeclaration, ZipPreflightError> {
    const END64: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
    const CHUNK: usize = 64 * 1024;
    let mut position = start;
    let mut carry: Vec<u8> = Vec::new();
    let mut fallback: Option<ZipDeclaration> = None;
    while position < end {
        let window_base = position - carry.len() as u64;
        let to_read = (end - position).min(CHUNK as u64) as usize;
        let mut chunk = vec![0u8; to_read];
        file.seek(SeekFrom::Start(position)).map_err(|_| ZipPreflightError::Invalid)?;
        file.read_exact(&mut chunk).map_err(|_| ZipPreflightError::Invalid)?;
        let mut window = Vec::with_capacity(carry.len() + chunk.len());
        window.extend_from_slice(&carry);
        window.extend_from_slice(&chunk);
        let mut offset = 0;
        while let Some(found) = window[offset..].windows(4).position(|bytes| bytes == END64) {
            let candidate = window_base + (offset + found) as u64;
            if candidate < end && candidate.checked_add(56).is_some_and(|take| take <= end) {
                let mut record = [0u8; 56];
                file.seek(SeekFrom::Start(candidate)).map_err(|_| ZipPreflightError::Invalid)?;
                file.read_exact(&mut record).map_err(|_| ZipPreflightError::Invalid)?;
                let record_size =
                    u64::from_le_bytes(record[4..12].try_into().expect("eight bytes"));
                let expected = end - candidate;
                if record[..4] == END64
                    && record_size >= 44
                    && record_size.saturating_add(12) == expected
                    && u32::from_le_bytes(record[16..20].try_into().expect("four bytes")) == 0
                    && u32::from_le_bytes(record[20..24].try_into().expect("four bytes"))
                        == locator_disk
                {
                    let entries_on_disk =
                        u64::from_le_bytes(record[24..32].try_into().expect("eight bytes"));
                    let entries =
                        u64::from_le_bytes(record[32..40].try_into().expect("eight bytes"));
                    if entries_on_disk == entries {
                        let declaration = ZipDeclaration {
                            entries,
                            directory_offset: u64::from_le_bytes(
                                record[48..56].try_into().expect("eight bytes"),
                            ),
                            directory_size: u64::from_le_bytes(
                                record[40..48].try_into().expect("eight bytes"),
                            ),
                        };
                        // Match the reader: a ZIP64 end record must be able to
                        // contain its declared central directory before itself.
                        // A decoy record in a self-extracting prefix is skipped.
                        let fits = entries
                            .checked_mul(46)
                            .and_then(|bytes| bytes.checked_add(declaration.directory_offset))
                            .is_some_and(|minimum| candidate >= minimum);
                        if fits {
                            return Ok(declaration);
                        }
                        fallback.get_or_insert(declaration);
                    }
                }
            }
            offset += found + 1;
        }
        let keep = window.len().min(3);
        carry = window[window.len() - keep..].to_vec();
        position += to_read as u64;
    }
    fallback.ok_or(ZipPreflightError::Invalid)
}

fn zip_preflight_message(error: ZipPreflightError) -> String {
    match error {
        ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".into(),
        ZipPreflightError::DirectoryTooLarge | ZipPreflightError::Invalid => {
            "文件不是有效 ZIP 压缩包".into()
        }
    }
}

fn open_zip_checked(path: &Path) -> Result<ZipArchive<fs::File>, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    preflight_zip_file(&mut file, MAX_ZIP_ENTRIES as u64, u64::MAX)
        .map_err(zip_preflight_message)?;
    ZipArchive::new(file).map_err(|_| "文件不是有效 ZIP 压缩包".into())
}

pub(crate) fn inspect_zip_reader<R: std::io::Read + std::io::Seek>(
    zip: &mut ZipArchive<R>, total_limit: u64, file_limit: u64, state: Option<&LauncherState>,
) -> Result<(), String> {
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err("ZIP 文件数量超过限制".into());
    }
    let mut total = 0u64;
    let mut compressed_total = 0u64;
    let mut ratio_total = 0u64;
    let mut seen = HashSet::new();
    for n in 0..zip.len() {
        if let Some(state) = state { instances::sync_checkpoint(state)?; }
        let file = zip.by_index(n).map_err(|e| e.to_string())?;
        let entry_name = file.name().map_err(|e| e.to_string())?;
        let name = entry_name.trim_end_matches('/');
        if name.is_empty() {
            continue;
        }
        archive_relative(name)?;
        safe_join(Path::new("archive-validation-root"), name)?;
        if file
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("ZIP 包含符号链接，已拒绝导入".into());
        }
        if !seen.insert(name.to_lowercase()) {
            return Err("ZIP 包含重复或大小写冲突的路径".into());
        }
        total = total.checked_add(file.size()).ok_or("ZIP 大小溢出")?;
        if total > total_limit || file.size() > file_limit {
            return Err("ZIP 解压大小超过限制".into());
        }
        if file.compressed_size() > 0 {
            ratio_total = ratio_total.checked_add(file.size()).ok_or("ZIP 大小溢出")?;
            compressed_total = compressed_total
                .checked_add(file.compressed_size())
                .ok_or("ZIP 大小溢出")?;
        }
        if suspicious_ratio(file.size(), file.compressed_size()) {
            return Err("ZIP 压缩比例异常，拒绝解压".into());
        }
    }
    if suspicious_ratio(ratio_total, compressed_total) {
        return Err("ZIP 压缩比例异常，拒绝解压".into());
    }
    Ok(())
}

pub(crate) const MAX_ZIP_ENTRIES: usize = 100_000;

/// Entries above 1 MiB that expand more than 1000:1 (integer ratio) are refused.
pub(crate) fn suspicious_ratio(size: u64, compressed: u64) -> bool {
    size > 1024 * 1024 && compressed > 0 && size / compressed > 1000
}
pub(crate) fn archive_relative(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err("压缩包或清单包含不规范的相对路径".into());
    }
    for part in value.split('/') {
        validate_id(part)?;
    }
    Ok(())
}

#[cfg(test)]
fn extract_zip_layer(
    archive: &Path,
    destination: &Path,
    prefix: &str,
    skip: &[&str],
) -> Result<(), String> {
    extract_zip_controlled(archive, destination, prefix, skip, None)
}
pub(crate) fn extract_zip_controlled(
    archive: &Path,
    destination: &Path,
    prefix: &str,
    skip: &[&str],
    state: Option<&LauncherState>,
) -> Result<(), String> {
    extract_zip_tracking(archive, destination, prefix, skip, state, None)
}

fn extract_zip_tracking(
    archive: &Path,
    destination: &Path,
    prefix: &str,
    skip: &[&str],
    state: Option<&LauncherState>,
    mut written_paths: Option<&mut HashSet<String>>,
) -> Result<(), String> {
    inspect_zip_limits_controlled(archive, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES, state)?;
    checked_absolute(destination)?;
    let mut zip = open_zip_checked(archive)?;
    for n in 0..zip.len() {
        if let Some(state) = state {
            tokio::runtime::Handle::current().block_on(state.control.checkpoint())?;
        }
        let mut entry = zip.by_index(n).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.into_owned();
        let Some(relative) = name.strip_prefix(prefix) else {
            continue;
        };
        let relative = relative.trim_end_matches('/');
        if relative.is_empty() || skip.contains(&relative) {
            continue;
        }
        let path = safe_join(destination, relative)?;
        if entry.is_dir() {
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        let expected = entry.size();
        let actual = std::io::copy(&mut (&mut entry).take(expected + 1), &mut output)
            .map_err(|_| "ZIP 文件读取或 CRC 校验失败")?;
        if actual != expected {
            return Err("ZIP 条目大小不一致".into());
        }
        if let Some(paths) = written_paths.as_deref_mut() {
            paths.insert(relative.to_lowercase());
        }
    }
    Ok(())
}
fn zip_json<T: DeserializeOwned>(archive: &Path, name: &str) -> Result<T, String> {
    let mut zip = open_zip_checked(archive)?;
    let mut file = zip
        .by_name(name)
        .map_err(|_| format!("压缩包缺少 {name}"))?;
    if file.size() > MAX_METADATA as u64 {
        return Err("整合包清单过大".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_METADATA as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_METADATA {
        return Err("整合包清单解压后超过限制".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("整合包清单格式错误：{e}"))
}
fn has_entry(path: &Path, name: &str) -> Result<bool, String> {
    let mut zip = open_zip_checked(path)?;
    let found = zip.by_name(name).is_ok();
    Ok(found)
}

pub(crate) fn dependencies(
    values: &BTreeMap<String, String>,
) -> Result<(String, Option<(String, String)>), String> {
    let minecraft = values
        .get("minecraft")
        .ok_or(MISSING_GAME_VERSION)?
        .clone();
    validate_id(&minecraft)?;
    let mut loader = None;
    for (key, value) in values {
        if key == "minecraft" {
            continue;
        }
        let kind = match key.as_str() {
            "fabric-loader" => "fabric",
            "quilt-loader" => "quilt",
            "forge" => "forge",
            "neoforge" => "neoforge",
            _ => return Err(format!("整合包要求尚不支持的依赖 {key}")),
        };
        if loader.is_some() {
            return Err(CONFLICTING_LOADERS.into());
        }
        validate_id(value)?;
        loader = Some((kind.into(), value.clone()));
    }
    Ok((minecraft, loader))
}

// An installed pack's lock can still name an unsupported build.
fn check_incoming_dependencies(values: &BTreeMap<String, String>) -> Result<(), String> {
    let (game, loader) = dependencies(values)?;
    if let Some((kind, version)) = loader {
        crate::loaders::refuse_unsupported_build(&kind, &game, &version)?;
    }
    Ok(())
}

/// A test's stand-in for the Minecraft and loader install of an import, run
/// when the import has no window (never in a release build).
#[cfg(test)]
type ImportInstall = Box<dyn FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String>>;

#[cfg(test)]
thread_local! {
    static IMPORT_INSTALL: std::cell::RefCell<Option<ImportInstall>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_import_install(
    install: impl FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String> + 'static,
) {
    IMPORT_INSTALL.with(|slot| *slot.borrow_mut() = Some(Box::new(install)));
}

pub(crate) async fn install_dependencies(
    state: &LauncherState,
    app: Option<&AppHandle>,
    values: &BTreeMap<String, String>,
) -> Result<(String, String, String), String> {
    let (minecraft, loader) = dependencies(values)?;
    state.control.checkpoint().await?;
    const NO_WINDOW: &str = "安装整合包依赖需要启动器窗口";
    #[cfg(test)]
    let test_install = || {
        let install = IMPORT_INSTALL.with(|slot| slot.borrow_mut().take()).ok_or(NO_WINDOW)?;
        install(values)
    };
    if let Some((kind, version)) = loader {
        let result = match app {
            Some(app) => crate::loaders::install_loader_inner(state, app, &kind, &minecraft, &version).await?,
            #[cfg(test)]
            None => {
                let (version_id, loader, loader_version) = test_install()?;
                crate::loaders::LoaderInstallResult { version_id, loader, loader_version, backup_id: None }
            }
            #[cfg(not(test))]
            None => return Err(NO_WINDOW.into()),
        };
        Ok((result.version_id, kind, result.loader_version))
    } else {
        #[cfg(test)]
        if app.is_none() {
            return test_install();
        }
        crate::minecraft::install(state, app.ok_or(NO_WINDOW)?, &minecraft).await?;
        Ok((minecraft, "vanilla".into(), String::new()))
    }
}

/// The files of `index` this client installs, checked: the format and game,
/// the dependencies, at most 20 000 files, safe paths without duplicates, a
/// valid client environment, sha1 and sha512 on every installed file and at
/// most 8 GiB in all. The second value counts optional files left out.
fn pack_selection(index: &PackIndex, optional: bool) -> Result<(Vec<&PackFile>, usize), String> {
    if index.format_version != 1 || index.game != "minecraft" {
        return Err("不支持此 Modrinth 整合包格式或游戏".into());
    }
    check_incoming_dependencies(&index.dependencies)?;
    if index.files.len() > 20_000 {
        return Err("整合包文件数量超过限制".into());
    }
    let mut total = 0u64;
    let mut paths = HashSet::new();
    let mut skipped = 0;
    let mut selected = Vec::new();
    for file in &index.files {
        archive_relative(&file.path)?;
        if !paths.insert(file.path.to_lowercase()) {
            return Err("整合包清单包含重复目标路径".into());
        }
        let client_env = file
            .env
            .as_ref()
            .and_then(|env| env.get("client"))
            .map(String::as_str)
            .unwrap_or("required");
        match client_env {
            "unsupported" => continue,
            "optional" if !optional => {
                skipped += 1;
                continue;
            }
            "required" | "optional" => {}
            _ => return Err("整合包客户端环境声明无效".into()),
        }
        for (name, length) in [("sha1", 40), ("sha512", 128)] {
            if file
                .hashes
                .get(name)
                .is_none_or(|hash| !valid_hash(hash, length))
            {
                return Err(format!("文件 {} 缺少有效 {name} 校验", file.path));
            }
        }
        // As the download would: refused here, so a plan never records a
        // file no lock can hold.
        if file.file_size == 0 || file.file_size > MAX_ARCHIVE_BYTES {
            return Err("单个整合包文件大小无效或超过 2 GiB".into());
        }
        total = total.checked_add(file.file_size).ok_or("整合包大小溢出")?;
        if total > MAX_PACK_BYTES {
            return Err("整合包下载总大小超过 8 GiB".into());
        }
        selected.push(file);
    }
    Ok((selected, skipped))
}

async fn mrpack_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    optional: bool,
) -> Result<StagedPack, String> {
    let mut index: PackIndex = zip_json(archive, "modrinth.index.json")?;
    index.name = pack_display_name(&index.name);
    let (selected, skipped) = pack_selection(&index, optional)?;
    let mut downloaded = 0;
    let mut files = Vec::new();
    for file in selected {
        state.control.checkpoint().await?;
        let target = safe_join(stage, &file.path)?;
        let materialized = fetch_verified(
            state,
            &file.downloads,
            &target,
            file.file_size,
            &file.hashes,
        )
        .await?;
        if materialized.downloaded {
            downloaded += 1;
        }
        files.push(materialized.lock_entry(file.path.clone()));
    }
    let override_paths = extract_pack_overrides(state, archive, stage,
        vec!["overrides/".into(), "client-overrides/".into()]).await?;
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!("按选择跳过 {skipped} 个可选客户端文件"));
    }
    Ok(StagedPack { index, downloaded, skipped, warnings, files, override_paths })
}

async fn extract_pack_overrides(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    prefixes: Vec<String>,
) -> Result<HashSet<String>, String> {
    let state = state.clone();
    let archive = archive.to_owned();
    let stage = stage.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut paths = HashSet::new();
        for prefix in prefixes {
            extract_zip_tracking(&archive, &stage, &prefix, &[], Some(&state), Some(&mut paths))?;
        }
        Ok(paths)
    }).await.map_err(|error| error.to_string())?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseManifest {
    manifest_type: String,
    manifest_version: u32,
    name: String,
    minecraft: CurseMinecraft,
    files: Vec<CurseEntry>,
    #[serde(default)]
    overrides: String,
}

impl CurseManifest {
    fn override_prefix(&self) -> Result<&str, String> {
        let prefix = self.overrides.trim_end_matches('/');
        if !self.overrides.is_empty() {
            archive_relative(prefix)?;
        }
        Ok(prefix)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseMinecraft {
    version: String,
    mod_loaders: Vec<CurseLoader>,
}
#[derive(Deserialize)]
struct CurseLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}
#[derive(Deserialize)]
struct CurseEntry {
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
    #[serde(default = "default_true")]
    required: bool,
}
fn default_true() -> bool {
    true
}
/// A detail prefix: an install needs files the launcher may not download.
/// Followed by the list.
pub(crate) const MANUAL_DOWNLOAD: &str = "以下文件的作者不允许第三方应用下载，已停止，没有做任何改动。请在各自页面手动下载：";
/// A CurseForge file that is not a release (maps to `modpack.versionMismatch`).
pub(crate) const NOT_RELEASE: &str = "所选 CurseForge 整合包文件不是正式版";
/// A manifest entry CurseForge does not return (the file, or its project).
pub(crate) const MANIFEST_FILE_MISSING: &str = "CurseForge 清单引用的文件不存在";
pub(crate) const MANIFEST_PROJECT_MISSING: &str = "CurseForge 清单引用的项目不存在";

/// A manifest entry resolved through the API.
struct CurseResolved {
    project_id: u64,
    file_id: u64,
    /// `<mods|resourcepacks|shaderpacks>/<fileName>` by the project's class
    /// (6, 12, 6552; others refused).
    path: String,
    /// Lowercase 40-hex SHA-1.
    sha1: String,
    size: u64,
    /// None: the launcher may not download it (project not distributable, or
    /// no CDN url).
    download: Option<String>,
    name: String,
    page: String,
}

fn curse_folder(class_id: Option<u64>) -> Result<&'static str, String> {
    match class_id {
        Some(6) => Ok("mods"),
        Some(12) => Ok("resourcepacks"),
        Some(6552) => Ok("shaderpacks"),
        _ => Err("CurseForge 清单包含不支持的文件类别".into()),
    }
}

/// A CurseForge client failure in a modpack flow as the modpack platform's
/// (codes the UI explains: check the network, your own key), a 404 included.
/// `curseforge_pack_file` maps the selected file's 404 to the version mismatch
/// itself. Other texts pass through.
fn cf_platform(error: String) -> String {
    use crate::curseforge::{CF_HTTP_FAILED, CF_RATE_LIMITED, CF_READ_FAILED, CF_REFUSED, CF_UNREACHABLE, NOT_FOUND};
    let refused = |status: &str| format!("{PLATFORM_REFUSED}{status}）；CurseForge 请求请检查自己的 API Key 和分发权限");
    match error.as_str() {
        CF_UNREACHABLE | CF_READ_FAILED => PLATFORM_UNREACHABLE.to_owned(),
        CF_REFUSED => refused("401/403"),
        CF_RATE_LIMITED => refused("429"),
        NOT_FOUND => "discover.projectNotFound".to_owned(),
        other => match other.strip_prefix(CF_HTTP_FAILED).and_then(|rest| rest.strip_suffix('）')) {
            Some(status) => refused(status),
            None => error,
        },
    }
}

/// A file that passes `curseforge_pack_file`'s file checks, so the version list
/// and the update check never offer one it refuses for its own form. Whether
/// the launcher may download it is left to the install (which then lists the
/// page to download it from) and the plan (`PACK_NOT_DOWNLOADABLE`): such a
/// version still exists and is worth showing.
fn installable(file: &crate::curseforge::PackFile) -> bool {
    file.release
        && file.file_name.to_ascii_lowercase().ends_with(".zip")
        && file.sha1.is_some()
        && (1..=MAX_ARCHIVE_BYTES).contains(&file.size)
        && file.label.len() <= 256
}

/// The dependencies of a CurseForge manifest (the loader mapping `curse_into`
/// always used).
fn curse_dependencies(minecraft: &CurseMinecraft) -> Result<BTreeMap<String, String>, String> {
    let mut deps = BTreeMap::from([("minecraft".into(), minecraft.version.clone())]);
    let loaders = &minecraft.mod_loaders;
    if loaders.len() > 1 {
        return Err("CurseForge 整合包包含多个加载器，请手动选择并转换格式".into());
    }
    if let Some(loader) = loaders.first() {
        let _is_primary = loader.primary;
        let (kind, version) = loader
            .id
            .split_once('-')
            .ok_or("CurseForge 加载器标识无效")?;
        let key = match kind {
            "fabric" => "fabric-loader",
            "quilt" => "quilt-loader",
            "forge" => "forge",
            "neoforge" => "neoforge",
            _ => return Err(format!("不支持此 CurseForge 加载器 {kind}")),
        };
        deps.insert(key.into(), version.into());
    }
    check_incoming_dependencies(&deps)?;
    Ok(deps)
}

/// Resolves every manifest entry with ONE `manifest_files` call (all entries,
/// so optional ones are known too). Returns the selected entries (required,
/// plus optional ones when `optional`), in manifest order, and the lowercase
/// paths of optional entries left out (only those that resolved).
async fn resolve_manifest(
    state: &LauncherState,
    session: &crate::curseforge::CfSession,
    manifest: &CurseManifest,
    optional: bool,
) -> Result<(Vec<CurseResolved>, HashSet<String>), String> {
    if manifest.files.len() > 20_000 {
        return Err("CurseForge 整合包文件数量超过限制".into());
    }
    let ids: Vec<u64> = manifest.files.iter().map(|item| item.file_id).collect();
    let (files, projects) = crate::curseforge::manifest_files(state, session, &ids).await.map_err(cf_platform)?;
    let mut selected = Vec::new();
    let mut excluded = HashSet::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for item in &manifest.files {
        let file = files.get(&item.file_id);
        if !item.required && !optional {
            if let Some(file) = file {
                if file.id == item.file_id && file.project_id == item.project_id {
                    if let Some(project) = projects.get(&file.project_id) {
                        if let Ok(folder) = curse_folder(project.class_id) {
                            if validate_id(&file.file_name).is_ok() {
                                excluded.insert(format!("{folder}/{}", file.file_name).to_lowercase());
                            }
                        }
                    }
                }
            }
            continue;
        }
        let file = file.ok_or(MANIFEST_FILE_MISSING)?;
        if file.id != item.file_id || file.project_id != item.project_id || !file.available {
            return Err("CurseForge 文件身份或可用状态校验失败".into());
        }
        if !file.game_versions.is_empty() && !file.game_versions.contains(&manifest.minecraft.version) {
            return Err(format!(
                "CurseForge 文件 {} 与 Minecraft 版本不兼容",
                file.file_name
            ));
        }
        let project = projects
            .get(&file.project_id)
            .ok_or(MANIFEST_PROJECT_MISSING)?;
        let folder = curse_folder(project.class_id)?;
        validate_id(&file.file_name)?;
        let path = format!("{folder}/{}", file.file_name);
        if !seen.insert(path.to_lowercase()) {
            return Err("CurseForge 清单文件名冲突".into());
        }
        let sha1 = file.sha1.clone().ok_or("CurseForge 文件没有 SHA-1，无法校验")?;
        if file.size == 0 || file.size > MAX_ARCHIVE_BYTES {
            return Err("单个整合包文件大小无效或超过 2 GiB".into());
        }
        total = total.checked_add(file.size).ok_or("整合包大小溢出")?;
        if total > MAX_PACK_BYTES {
            return Err("整合包总大小超过 8 GiB".into());
        }
        selected.push(CurseResolved {
            project_id: item.project_id,
            file_id: item.file_id,
            path,
            sha1,
            size: file.size,
            download: file.url.clone().filter(|_| project.distributable),
            name: project.name.clone(),
            page: project.page.clone(),
        });
    }
    Ok((selected, excluded))
}

/// `MANUAL_DOWNLOAD` followed by "「name」 → path（page）" entries joined with "；".
fn manual_download_error(files: &[&CurseResolved]) -> String {
    format!(
        "{MANUAL_DOWNLOAD}{}",
        files
            .iter()
            .map(|file| format!("「{}」 → {}（{}）", file.name, file.path, file.page))
            .collect::<Vec<_>>()
            .join("；")
    )
}

async fn curse_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    key: Option<String>,
    optional: bool,
) -> Result<StagedPack, String> {
    let manifest: CurseManifest = zip_json(archive, "manifest.json")?;
    if manifest.manifest_type != "minecraftModpack" || manifest.manifest_version != 1 {
        return Err("不支持此 CurseForge 清单格式".into());
    }
    let prefix = manifest.override_prefix()?;
    if !prefix.is_empty() {
        safe_join(stage, prefix)?;
    }
    let name = pack_display_name(&manifest.name);
    let deps = curse_dependencies(&manifest.minecraft)?;
    let session = crate::curseforge::CfSession::new(state, key.as_deref())?;
    let skipped = manifest
        .files
        .iter()
        .filter(|item| !item.required && !optional)
        .count();
    let (resolved, _optional_paths) = resolve_manifest(state, &session, &manifest, optional).await?;
    let restricted: Vec<&CurseResolved> = resolved
        .iter()
        .filter(|file| file.download.is_none())
        .collect();
    // Nothing is downloaded when any selected file may not be.
    if !restricted.is_empty() {
        return Err(manual_download_error(&restricted));
    }
    let mut downloaded = 0;
    let mut files = Vec::new();
    for resolved in resolved {
        state.control.checkpoint().await?;
        let url = resolved
            .download
            .ok_or("CurseForge 文件没有可用的下载地址")?;
        let target = safe_join(stage, &resolved.path)?;
        let expected = BTreeMap::from([("sha1".into(), resolved.sha1.clone())]);
        let materialized = fetch_verified(state, &[url], &target, resolved.size, &expected).await?;
        if materialized.downloaded {
            downloaded += 1;
        }
        let mut entry = materialized.lock_entry(resolved.path);
        entry.project_id = Some(resolved.project_id);
        entry.file_id = Some(resolved.file_id);
        files.push(entry);
    }
    let override_paths = if prefix.is_empty() {
        HashSet::new()
    } else {
        extract_pack_overrides(state, archive, stage, vec![format!("{prefix}/")]).await?
    };
    let warnings = if skipped > 0 {
        vec![format!("按选择跳过 {skipped} 个可选文件")]
    } else {
        Vec::new()
    };
    Ok(StagedPack {
        index: PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id: "curseforge-import".into(),
            name,
            summary: None,
            files: Vec::new(),
            dependencies: deps,
        },
        downloaded,
        skipped,
        warnings,
        files,
        override_paths,
    })
}

/// The project and release file a CurseForge modpack install uses, and the URL
/// of its pack ZIP.
async fn curseforge_pack_file(
    state: &LauncherState,
    session: &crate::curseforge::CfSession,
    project_id: u64,
    file_id: u64,
) -> Result<(crate::curseforge::PackProject, crate::curseforge::PackFile, String), String> {
    let project = crate::curseforge::in_task(state, crate::curseforge::pack_project(session, project_id)).await.map_err(cf_platform)?;
    if project.class_id != Some(4471) {
        return Err("所选项目不是整合包".into());
    }
    let file = crate::curseforge::in_task(state, crate::curseforge::pack_file(session, project_id, file_id))
        .await
        .map_err(cf_platform)?;
    if !file.release {
        return Err(NOT_RELEASE.into());
    }
    if !file.file_name.to_ascii_lowercase().ends_with(".zip") {
        return Err("所选 CurseForge 整合包文件不是 .zip 文件".into());
    }
    let sha1 = file
        .sha1
        .clone()
        .ok_or("CurseForge 文件没有 SHA-1，无法校验")?;
    if file.size == 0 || file.size > MAX_ARCHIVE_BYTES {
        return Err("单个整合包文件大小无效或超过 2 GiB".into());
    }
    if file.label.len() > 256 {
        return Err("整合包版本名称过长".into());
    }
    let pack = CurseResolved {
        project_id,
        file_id,
        path: file.file_name.clone(),
        sha1,
        size: file.size,
        download: file.url.clone().filter(|_| project.distributable),
        name: project.name.clone(),
        page: project.page.clone(),
    };
    let Some(url) = pack.download.clone() else {
        return Err(manual_download_error(&[&pack]));
    };
    Ok((project, file, url))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum PackOrigin {
    Modrinth {
        project_id: String,
        version_id: String,
        version_number: String,
    },
    Curseforge {
        project_id: u64,
        file_id: u64,
        version_number: String,
    },
}

impl PackOrigin {
    /// Only the platform's own manifest may carry its origin (a Modrinth index
    /// wins when both exist).
    fn matches_archive(&self, modrinth: bool, curse: bool) -> bool {
        match self {
            Self::Modrinth { .. } => modrinth,
            Self::Curseforge { .. } => curse && !modrinth,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LockedPackFile {
    path: String,
    sha1: String,
    sha512: String,
    size: u64,
    /// Set for files of a CurseForge manifest; Modrinth locks omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_id: Option<u64>,
    /// Used only to match the staged inventory; not part of the lock format.
    #[serde(skip)]
    sha256: String,
}

struct StagedPack {
    index: PackIndex,
    downloaded: usize,
    skipped: usize,
    warnings: Vec<String>,
    files: Vec<LockedPackFile>,
    override_paths: HashSet<String>,
}

fn write_import_lock(
    stage: &Path,
    staged: &StagedPack,
    origin: Option<&PackOrigin>,
    inventory: &[FileRecord],
    include_optional: bool,
) -> Result<FileRecord, String> {
    const LOCK: &str = ".launcher-pack.json";
    let mut paths = HashSet::new();
    for record in inventory {
        let key = record.relative.to_lowercase();
        if key == LOCK || !paths.insert(key) {
            return Err("整合包的文件路径与锁文件冲突或大小写重复".into());
        }
    }
    // Classify by what the stage actually holds. A downloaded file stays managed
    // only if the stage still has exactly its verified bytes at that path; an
    // override layer, an alias spelling or any other change makes it an override.
    let receipts: HashMap<String, &LockedPackFile> = staged
        .files
        .iter()
        .map(|file| (file.path.to_lowercase(), file))
        .collect();
    let mut files = Vec::new();
    let mut overrides = Vec::new();
    for record in inventory {
        let key = record.relative.to_lowercase();
        let managed = receipts.get(&key).filter(|file| {
            !staged.override_paths.contains(&key)
                && !short_name_shaped(&key)
                && file.size == record.size
                && file.sha256.eq_ignore_ascii_case(&record.sha256)
        });
        match managed {
            Some(file) => files.push(*file),
            None => overrides.push(record),
        }
    }
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let mut payload = json!({
        "formatVersion": 2,
        "name": staged.index.name,
        "dependencies": staged.index.dependencies,
        "files": files,
        "overrides": overrides,
        "includeOptional": include_optional,
    });
    if let Some(origin) = origin {
        // Reinstalling the same release must produce a distinct receipt.
        payload["installationId"] = json!(uuid::Uuid::new_v4());
        payload["source"] = serde_json::to_value(origin).map_err(|e| e.to_string())?;
    }
    pack_update::write_pack_lock(stage, &payload)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MultiMcPack {
    #[serde(default)]
    pub(crate) format_version: u32,
    #[serde(default)]
    pub(crate) components: Vec<MultiMcComponent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MultiMcComponent {
    pub(crate) uid: String,
    #[serde(default)]
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) disabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct McbbsManifest {
    #[serde(default)]
    manifest_type: String,
    #[serde(default)]
    manifest_version: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    addons: Vec<McbbsAddon>,
    #[serde(default)]
    files: Vec<McbbsFile>,
}

#[derive(Deserialize)]
struct McbbsAddon {
    id: String,
    version: String,
}

#[derive(Deserialize)]
struct McbbsFile {
    #[serde(rename = "projectID")]
    project_id: Option<u64>,
    #[serde(rename = "fileID")]
    file_id: Option<u64>,
    #[serde(default = "default_true")]
    force: bool,
}

/// Locate `mmc-pack.json` at the ZIP root or inside a single top-level wrapper folder.
fn find_multimc_prefix(path: &Path) -> Result<Option<String>, String> {
    let mut zip = open_zip_checked(path)?;
    if zip.by_name("mmc-pack.json").is_ok() {
        return Ok(Some(String::new()));
    }
    let mut common_root: Option<String> = None;
    for n in 0..zip.len() {
        let entry = zip.by_index(n).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?;
        let directory = entry.is_dir() || name.ends_with('/');
        let trimmed = name.trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        // 7-Zip and Windows Explorer add an explicit `TechPack/` entry, and
        // macOS adds `__MACOSX/` metadata. A directory entry without a slash
        // is still the candidate wrapper root, not a reason to give up.
        let first = match trimmed.split_once('/') {
            Some((first, _)) => first,
            None if directory => trimmed,
            None if matches!(trimmed, ".DS_Store" | "Thumbs.db" | "desktop.ini") => continue,
            None => return Ok(None),
        };
        if first == "__MACOSX" {
            continue;
        }
        match &common_root {
            None => common_root = Some(first.to_owned()),
            Some(existing) if existing == first => {}
            Some(_) => return Ok(None),
        }
    }
    if let Some(root) = common_root {
        let candidate = format!("{root}/mmc-pack.json");
        if zip.by_name(&candidate).is_ok() {
            return Ok(Some(format!("{root}/")));
        }
    }
    Ok(None)
}

fn has_mcbbs_manifest(path: &Path) -> Result<Option<&'static str>, String> {
    if has_entry(path, "mcbbs.packmeta")? {
        return Ok(Some("mcbbs.packmeta"));
    }
    if has_entry(path, "manifest.json")? {
        if let Ok(value) = zip_json::<Value>(path, "manifest.json") {
            if value.get("addons").and_then(Value::as_array).is_some()
                && value.get("minecraft").is_none()
            {
                return Ok(Some("manifest.json"));
            }
        }
    }
    Ok(None)
}

fn multimc_instance_cfg_name(archive: &Path, prefix: &str) -> Option<String> {
    let mut zip = open_zip_checked(archive).ok()?;
    let mut file = zip.by_name(&format!("{prefix}instance.cfg")).ok()?;
    if file.size() > 64 * 1024 {
        return None;
    }
    let mut text = String::new();
    (&mut file).take(64 * 1024).read_to_string(&mut text).ok()?;
    text.lines().find_map(|line| {
        let trimmed = line.trim();
        let value = trimmed.strip_prefix("name=")?.trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

fn pack_display_name(name: &str) -> String {
    let name = crate::adopt::clean_display_name(name);
    if name.trim().is_empty() {
        "Imported Modpack".into()
    } else {
        name
    }
}

fn fallback_pack_name(archive: &Path, prefix: &str) -> String {
    let from_prefix = prefix.trim_end_matches('/');
    if !from_prefix.is_empty() {
        return from_prefix.to_owned();
    }
    archive
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Imported Modpack")
        .to_owned()
}

pub(crate) const MISSING_GAME_VERSION: &str = "modpack.missingGameVersion";
pub(crate) const CONFLICTING_LOADERS: &str = "modpack.conflictingLoaders";
pub(crate) const UNSUPPORTED_MMC_FORMAT: &str = "modpack.unsupportedMmcFormat";

pub(crate) fn multimc_dependencies(pack: &MultiMcPack) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    if pack.format_version != 1 {
        return Err(UNSUPPORTED_MMC_FORMAT.into());
    }
    let mut deps = BTreeMap::new();
    let mut warnings = Vec::new();
    for component in &pack.components {
        if component.disabled || component.version.trim().is_empty() {
            continue;
        }
        let version = component.version.trim().to_owned();
        match component.uid.as_str() {
            "net.minecraft" => {
                deps.insert("minecraft".into(), version);
            }
            "net.fabricmc.fabric-loader" => {
                deps.insert("fabric-loader".into(), version);
            }
            "org.quiltmc.quilt-loader" => {
                deps.insert("quilt-loader".into(), version);
            }
            "net.minecraftforge" => {
                deps.insert("forge".into(), version);
            }
            "net.neoforged" => {
                deps.insert("neoforge".into(), version);
            }
            "net.fabricmc.intermediary"
            | "org.quiltmc.hashed"
            | "org.lwjgl"
            | "org.lwjgl3"
            | "net.minecraft.java" => {}
            other => {
                warnings.push(format!("已忽略未映射的 MultiMC 组件：{other}"));
            }
        }
    }
    dependencies(&deps)?;
    Ok((deps, warnings))
}

async fn multimc_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    prefix: &str,
) -> Result<StagedPack, String> {
    let pack: MultiMcPack = zip_json(archive, &format!("{prefix}mmc-pack.json"))?;
    let (deps, warnings) = multimc_dependencies(&pack)?;
    check_incoming_dependencies(&deps)?;
    let name = multimc_instance_cfg_name(archive, prefix)
        .unwrap_or_else(|| fallback_pack_name(archive, prefix));
    let name = pack_display_name(&name);
    let override_paths = extract_pack_overrides(
        state,
        archive,
        stage,
        vec![format!("{prefix}.minecraft/"), format!("{prefix}minecraft/")],
    )
    .await?;
    Ok(StagedPack {
        index: PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id: "multimc-import".into(),
            name,
            summary: None,
            files: Vec::new(),
            dependencies: deps,
        },
        downloaded: 0,
        skipped: 0,
        warnings,
        files: Vec::new(),
        override_paths,
    })
}

fn mcbbs_dependencies(manifest: &McbbsManifest) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    if !manifest.manifest_type.is_empty() && manifest.manifest_type != "minecraftModpack" {
        return Err("不支持此 MCBBS 整合包格式".into());
    }
    if manifest.manifest_version > 2 {
        return Err("不支持此 MCBBS 整合包清单版本".into());
    }
    let mut deps = BTreeMap::new();
    let mut warnings = Vec::new();
    for addon in &manifest.addons {
        let version = addon.version.trim().to_owned();
        if version.is_empty() {
            continue;
        }
        match addon.id.to_ascii_lowercase().as_str() {
            "game" => {
                deps.insert("minecraft".into(), version);
            }
            "fabric" => {
                deps.insert("fabric-loader".into(), version);
            }
            "quilt" => {
                deps.insert("quilt-loader".into(), version);
            }
            "forge" => {
                deps.insert("forge".into(), version);
            }
            "neoforge" => {
                deps.insert("neoforge".into(), version);
            }
            "optifine" => {
                warnings.push(format!("整合包声明了 OptiFine {version}，可在实例设置或加载器中单独安装"));
            }
            other => {
                warnings.push(format!("已忽略未映射的 MCBBS 组件：{other}"));
            }
        }
    }
    check_incoming_dependencies(&deps)?;
    Ok((deps, warnings))
}

async fn mcbbs_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    entry_name: &str,
    key: Option<String>,
    optional: bool,
) -> Result<StagedPack, String> {
    let manifest: McbbsManifest = zip_json(archive, entry_name)?;
    let (deps, mut warnings) = mcbbs_dependencies(&manifest)?;
    let name = if manifest.name.trim().is_empty() {
        pack_display_name(&fallback_pack_name(archive, ""))
    } else {
        pack_display_name(&manifest.name)
    };
    let cf_files: Vec<CurseEntry> = manifest
        .files
        .iter()
        .filter_map(|file| {
            Some(CurseEntry {
                project_id: file.project_id?,
                file_id: file.file_id?,
                required: file.force,
            })
        })
        .collect();
    let mut downloaded = 0usize;
    let mut skipped = 0usize;
    let mut files = Vec::new();
    if !cf_files.is_empty() {
        let session = crate::curseforge::CfSession::new(state, key.as_deref())?;
        skipped = cf_files.iter().filter(|item| !item.required && !optional).count();
        let synthetic = CurseManifest {
            manifest_type: "minecraftModpack".into(),
            manifest_version: 1,
            name: manifest.name.clone(),
            minecraft: CurseMinecraft {
                version: deps.get("minecraft").cloned().unwrap_or_default(),
                mod_loaders: Vec::new(),
            },
            files: cf_files,
            overrides: "overrides".into(),
        };
        let (resolved, _) = resolve_manifest(state, &session, &synthetic, optional).await?;
        let restricted: Vec<&CurseResolved> = resolved.iter().filter(|f| f.download.is_none()).collect();
        if !restricted.is_empty() {
            return Err(manual_download_error(&restricted));
        }
        for resolved in resolved {
            state.control.checkpoint().await?;
            let url = resolved.download.ok_or("CurseForge 文件没有可用的下载地址")?;
            let target = safe_join(stage, &resolved.path)?;
            let expected = BTreeMap::from([("sha1".into(), resolved.sha1.clone())]);
            let materialized = fetch_verified(state, &[url], &target, resolved.size, &expected).await?;
            if materialized.downloaded {
                downloaded += 1;
            }
            let mut entry = materialized.lock_entry(resolved.path);
            entry.project_id = Some(resolved.project_id);
            entry.file_id = Some(resolved.file_id);
            files.push(entry);
        }
        if skipped > 0 {
            warnings.push(format!("按选择跳过 {skipped} 个可选文件"));
        }
    }
    let override_paths = extract_pack_overrides(state, archive, stage, vec!["overrides/".into()]).await?;
    let version_id = if manifest.version.trim().is_empty() {
        "mcbbs-import".into()
    } else {
        manifest.version.trim().to_owned()
    };
    Ok(StagedPack {
        index: PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id,
            name,
            summary: None,
            files: Vec::new(),
            dependencies: deps,
        },
        downloaded,
        skipped,
        warnings,
        files,
        override_paths,
    })
}

/// A backup marker alone must not relax another format's limits.
#[derive(Debug, Default)]
struct ImportMarkers {
    personal_only: bool,
    modrinth: bool,
    curse: bool,
    mcbbs_entry: Option<&'static str>,
    multimc_prefix: Option<String>,
}

fn inspect_import_archive(
    source: &Path,
    state: Option<&LauncherState>,
) -> Result<ImportMarkers, String> {
    // First a structural pass under the personal-backup ceiling. Nothing is
    // extracted during detection, so this only bounds inspection work.
    inspect_zip_limits_controlled(source, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES, state)?;
    let personal = has_entry(source, "launcher-backup.json")?;
    let modrinth = has_entry(source, "modrinth.index.json")?;
    let mcbbs_entry = has_mcbbs_manifest(source)?;
    let has_manifest = has_entry(source, "manifest.json")?;
    let curse = has_manifest && mcbbs_entry != Some("manifest.json");
    let multimc_prefix = find_multimc_prefix(source)?;
    // The branch actually taken decides the budget. Every non-personal
    // branch extracts into the instance root, so it must fit the archive and
    // expanded limits before any file is written.
    let personal_only = personal
        && !modrinth
        && !curse
        && mcbbs_entry.is_none()
        && multimc_prefix.is_none();
    if personal && !personal_only {
        // A backup can contain a profile called manifest.json. Check the
        // inventory here and verify its hashes in the personal import.
        let manifest: Value = zip_json(source, "launcher-backup.json")?;
        if manifest["instance"]["versionId"].as_str().is_some_and(|id| !id.is_empty()) {
            let files: Vec<FileRecord> = serde_json::from_value(manifest["files"].clone())
                .map_err(|_| "个人备份缺少文件校验清单")?;
            let mut zip = open_zip_checked(source)?;
            if manifest["formatVersion"] != 1 || zip.len() != files.len() + 1
                || files.iter().any(|file| !zip.by_name(&file.relative).is_ok_and(|entry| entry.size() == file.size))
            {
                return Err("个人备份内容校验失败，现有实例未改变".into());
            }
            return Ok(ImportMarkers { personal_only: true, ..Default::default() });
        }
    }
    if !personal_only {
        inspect_zip_limits_controlled(source, MAX_ARCHIVE_BYTES, MAX_PACK_BYTES, MAX_ARCHIVE_BYTES, state)?;
    }
    Ok(ImportMarkers { personal_only, modrinth, curse, mcbbs_entry, multimc_prefix })
}

/// Import staging lives beside `versions/`, not inside it: PCL and HMCL list
/// every folder in `versions/`, and a crash must not leave a fake instance
/// there. It stays on the same volume so publishing is a rename.
pub(crate) const PACK_STAGING_DIRECTORY: &str = ".voxelight-staging";

/// A disposable but exclusively owned staging directory for pack extraction.
pub(crate) fn pack_staging_directory(root: &Path) -> Result<instances::StagingDirectory, String> {
    let parent = safe_join(root, PACK_STAGING_DIRECTORY)?;
    std::fs::create_dir_all(&parent)
        .map_err(|error| format!("无法创建整合包暂存目录：{error}"))?;
    instances::StagingDirectory::create_locked(safe_join(
        &parent,
        &format!(".pack-staging-{}", uuid::Uuid::new_v4()),
    )?)
}

/// A complete stage that could not be published is renamed to this prefix
/// (or, if even that fails, marked with `KEPT_STAGE_MARKER`). The startup
/// sweep removes only `.pack-staging-*` and `.copy-*` without the marker, so
/// the folder an error message names is still there after a restart.
pub(crate) const KEPT_STAGE_PREFIX: &str = ".kept-";
pub(crate) const KEPT_STAGE_MARKER: &str = ".voxelight-kept";

/// Keep a finished stage the final rename could not publish, and return where
/// it now is.
pub(crate) fn keep_unpublished_stage(stage: &Path) -> PathBuf {
    let name = stage
        .file_name()
        .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
        .unwrap_or_default();
    if let Some(parent) = stage.parent().filter(|_| !name.is_empty()) {
        if let Ok(kept) = safe_join(parent, &format!("{KEPT_STAGE_PREFIX}{name}")) {
            if std::fs::rename(stage, &kept).is_ok() {
                return kept;
            }
        }
    }
    let _ = std::fs::write(stage.join(KEPT_STAGE_MARKER), b"");
    stage.to_owned()
}

/// Publish a finished stage at `target`. A failure keeps the complete stage
/// out of the startup sweep's reach and reports where it is.
fn publish_stage(
    stage: &mut instances::StagingDirectory,
    target: &Path,
) -> Result<(), (PathBuf, String)> {
    stage
        .publish(target)
        .map_err(|error| (keep_unpublished_stage(stage.path()), error.to_string()))
}

/// The folder name an import will receive. It must check the real
/// `<game folder>/versions/` (not `versions/versions/`), so importing the same
/// pack twice yields `<name>-2`.
fn import_folder_name(
    state: &LauncherState,
    config: &crate::models::Config,
    root: &Path,
    desired: &str,
    fallback: &str,
) -> Result<String, String> {
    // An unfinished restore or pack update keeps its parked folder's name.
    let name = crate::commands::unique_version_folder_name_unless(root, desired, fallback, |name| {
        instances::require_version_available(state, root, name).is_err_and(|error| {
            matches!(error.as_str(), crate::errors::RESTORE_PENDING | crate::errors::CONVERSION_PENDING)
        })
    });
    crate::commands::require_non_official_folder_name(state, config, &name)?;
    instances::require_version_available(state, root, &name)?;
    Ok(name)
}

/// Older launchers did not lock one-shot files. Give them the same grace
/// period as legacy stages, and leave all resumable parts and cache hits alone.
fn sweep_one_shot_downloads(state: &LauncherState) {
    let Ok(cache) = checked_absolute(&state.data_dir.join("pack-cache")) else { return };
    let Ok(entries) = fs::read_dir(cache) else { return };
    for entry in entries.flatten() {
        let owned = entry.file_name().to_str()
            .and_then(|name| name.strip_suffix(".part"))
            .and_then(|stem| instances::stage_token(stem, ".pack-download-")).is_some();
        let path = entry.path();
        if !owned || !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && !crate::resources::linked(&meta))
        {
            continue;
        }
        let Ok(file) = fs::OpenOptions::new().write(true).open(&path) else { continue };
        if file.try_lock().is_ok() && instances::old_stage(&path) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Cached modpack files unused for this long are removed at startup.
const PACK_CACHE_KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The cache is trimmed to this total size, least recently used first.
const PACK_CACHE_CAP: u64 = 1024 * 1024 * 1024;

fn cache_file_name(name: &str) -> bool {
    name.strip_suffix(".bin").is_some_and(|stem| {
        !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

fn ordinary_cache_file(metadata: &fs::Metadata) -> bool {
    metadata.is_file() && !crate::resources::linked(metadata)
}

/// Removes one cache entry only while no other handle has it open. A file a
/// download is copying or writing is skipped; removal failures are ignored.
fn remove_unused_cache_file(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = fs::OpenOptions::new();
        options.read(true);
        // DELETE access with only FILE_SHARE_DELETE: an open reader or writer
        // makes this fail, and holding the handle covers the removal itself.
        options.access_mode(0x0001_0000).share_mode(0x0000_0004);
        options.custom_flags(0x0020_0000);
        let Ok(handle) = options.open(path) else { return false };
        let removed = fs::remove_file(path).map_or_else(
            |error| error.kind() == std::io::ErrorKind::NotFound,
            |()| true,
        );
        drop(handle);
        removed
    }
    #[cfg(not(windows))]
    {
        fs::remove_file(path).map_or_else(
            |error| error.kind() == std::io::ErrorKind::NotFound,
            |()| true,
        )
    }
}

fn sweep_pack_cache_directory(
    cache: &Path,
    now: std::time::SystemTime,
    keep: Duration,
    cap: u64,
) {
    let Ok(entries) = fs::read_dir(cache) else { return };
    let mut kept = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !cache_file_name(name) {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
        if !ordinary_cache_file(&metadata) {
            continue;
        }
        let Ok(modified) = metadata.modified() else { continue };
        let expired = now
            .duration_since(modified)
            .is_ok_and(|age| age >= keep);
        if expired && remove_unused_cache_file(&path) {
            continue;
        }
        kept.push((path, modified, metadata.len()));
    }
    let mut total = kept
        .iter()
        .fold(0u64, |total, (_, _, size)| total.saturating_add(*size));
    if total <= cap {
        return;
    }
    kept.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    for (path, _, size) in kept {
        if total <= cap {
            break;
        }
        if remove_unused_cache_file(&path) {
            total = total.saturating_sub(size);
        }
    }
}

/// Drops cached modpack downloads unused for 30 days, then the least recently
/// used ones while the cache is still above 1 GiB. Only plain `<hex>.bin`
/// files are candidates; metadata only, and open files or failed removals are
/// left alone.
fn sweep_pack_cache(state: &LauncherState) {
    let Ok(cache) = checked_absolute(&state.data_dir.join("pack-cache")) else { return };
    sweep_pack_cache_directory(
        &cache,
        std::time::SystemTime::now(),
        PACK_CACHE_KEEP,
        PACK_CACHE_CAP,
    );
}

fn cleanup_stale_pack_staging_unlocked(state: &LauncherState) {
    sweep_one_shot_downloads(state);
    sweep_pack_cache(state);
    crate::minecraft::sweep_unused_runtimes(state);
    crate::server_manager::import::sweep_import_stages(state);
    let Ok(data) = state.snapshot() else { return };
    let mut swept = std::collections::HashSet::new();
    // An unreadable intent can refer to any restore stage.
    let pending = std::cell::OnceCell::new();
    let unreferenced = |name: &str| {
        instances::stage_token(name, ".restore-").is_some_and(|token| {
            pending.get_or_init(|| instances::pending_restore_tokens(state))
                .as_ref().is_some_and(|tokens| !tokens.contains(&token))
        })
    };
    for folder in data.config.game_folder_roots() {
        let Ok(root) = crate::processes::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        if let Ok(parent) = safe_join(&root, PACK_STAGING_DIRECTORY) {
            instances::sweep_stages(state, &parent, true, |name| {
                [".pack-staging-", ".copy-", ".copy-adopt-"].iter()
                    .any(|prefix| instances::stage_token(name, prefix).is_some())
                    || unreferenced(name)
            });
            swept.insert(parent);
        }
        if let Ok(parent) = safe_join(&root, "instances") {
            instances::sweep_stages(state, &parent, true, |name| {
                instances::stage_token(name, ".clone-").is_some() || unreferenced(name)
            });
            swept.insert(parent);
        }
    }
    // A managed instance can live outside the configured roots. Only a lock
    // establishes ownership of a stage in an arbitrary parent directory.
    for item in data.instances.iter().filter(|item| !item.is_version_folder()) {
        let Ok(live) = crate::minecraft::game_directory(&data.config, &item.version_id, Some(item)) else {
            continue;
        };
        let Ok(parent) = instances::restore_stage_parent(&live) else { continue };
        if swept.insert(parent.clone()) {
            instances::sweep_stages(state, &parent, false, unreferenced);
        }
    }
}

/// The startup sweep: once per launcher process and only while no operation
/// (import, copy, restore, install, launch preparation) owns the lock. A
/// bootstrap called by a reload while an import runs must leave its stage alone.
pub(crate) fn cleanup_stale_pack_staging_at_startup(state: &LauncherState) {
    #[cfg(test)]
    SWEEP_THREADS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((state.data_dir.clone(), std::thread::current().id()));
    if state
        .startup_sweep_attempted
        .swap(true, std::sync::atomic::Ordering::AcqRel)
    {
        return;
    }
    let Ok(_operation) = state.operation.try_lock() else {
        return;
    };
    cleanup_stale_pack_staging_unlocked(state);
    crate::commands::cleanup_stale_world_copies(state);
    crate::commands::cleanup_stale_profile_backups(state);
    crate::resources::recover_interrupted_deletions(state);
}

/// Test-only record of the thread each startup sweep ran on, keyed by data
/// folder so tests running in parallel do not see each other's sweeps.
#[cfg(test)]
pub(crate) static SWEEP_THREADS: std::sync::Mutex<Vec<(PathBuf, std::thread::ThreadId)>> =
    std::sync::Mutex::new(Vec::new());

/// Kept for targeted tests: sweep without the once-per-process gate.
#[cfg(test)]
pub(crate) fn cleanup_stale_pack_staging(state: &LauncherState) {
    let Ok(_operation) = state.operation.try_lock() else {
        return;
    };
    cleanup_stale_pack_staging_unlocked(state);
    crate::commands::cleanup_stale_world_copies(state);
    crate::commands::cleanup_stale_profile_backups(state);
    crate::resources::recover_interrupted_deletions(state);
}

async fn import_inner(
    app: Option<&AppHandle>,
    state: &Arc<LauncherState>,
    archive: &Path,
    name: Option<String>,
    key: Option<String>,
    optional: bool,
    origin: Option<PackOrigin>,
) -> Result<PackImportResult, String> {
    // Every import ends with a version or loader install into the configured
    // root (H06); refuse before staging and downloading instead of at the end.
    crate::minecraft::require_install_root_stopped(state, &state.snapshot()?.config)?;
    let source = archive.to_owned();
    let inspect_state = state.clone();
    let markers = tokio::task::spawn_blocking(move || {
        instances::sync_checkpoint(&inspect_state)?;
        let markers = inspect_import_archive(&source, Some(&inspect_state))?;
        instances::sync_checkpoint(&inspect_state)?;
        Ok::<_, String>(markers)
    }).await.map_err(|error| error.to_string())??;
    let ImportMarkers { personal_only: personal, modrinth, curse, mcbbs_entry, multimc_prefix } = markers;
    let config = state.snapshot()?.config;
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    let versions = safe_join(&root, "versions")?;
    tokio::fs::create_dir_all(&versions)
        .await
        .map_err(|error| format!("无法创建版本目录：{error}"))?;
    // An online install names its project and version; only the platform's own
    // manifest may carry that baseline, so no other format is tried.
    if origin.as_ref().is_some_and(|origin| !origin.matches_archive(modrinth, curse)) {
        return Err(match origin.as_ref() {
            Some(PackOrigin::Curseforge { .. }) => "CurseForge 整合包缺少 manifest.json，已停止导入".into(),
            _ => "Modrinth 整合包缺少 modrinth.index.json，已停止导入".into(),
        });
    }
    let name = name.as_deref().map(pack_display_name);
    let mut owned_stage = pack_staging_directory(&root)?;
    let stage = owned_stage.path();
    let staged = if modrinth {
        mrpack_into(state, archive, stage, optional).await?
    } else if origin.is_some() && curse {
        curse_into(state, archive, stage, key, optional).await?
    } else if let Some(entry_name) = mcbbs_entry {
        mcbbs_into(state, archive, stage, entry_name, key, optional).await?
    } else if curse {
        curse_into(state, archive, stage, key, optional).await?
    } else if let Some(prefix) = multimc_prefix.as_deref() {
        multimc_into(state, archive, stage, prefix).await?
    } else if personal {
        return import_personal_backup(
            app,
            state,
            archive,
            &mut owned_stage,
            &root,
            name,
        )
        .await;
    } else {
        return Err("无法识别整合包。支持 .mrpack、CurseForge、MultiMC/Prism、MCBBS 整合包和本启动器带清单的个人备份 ZIP；普通未知 ZIP 不会盲目覆盖游戏目录。".into());
    };
    let inventory_state = state.clone();
    let inventory_stage = stage.to_owned();
    let mut inventory = tokio::task::spawn_blocking(move || {
        instances::collect_files_controlled(&inventory_stage, Some(&inventory_state))
    }).await.map_err(|error| error.to_string())??;
    let expanded = inventory.iter().map(|f| f.size).sum::<u64>();
    let index = &staged.index;
    if expanded > MAX_PACK_BYTES {
        return Err("整合包下载与覆盖文件合计超过 8 GiB".into());
    }
    let lock = write_import_lock(stage, &staged, origin.as_ref(), &inventory, optional)?;
    let online_lock = origin.as_ref().map(|_| lock.sha256.clone());
    inventory.push(lock);
    let parents = crate::commands::LoaderParents::before_install(state, &root, &config.game_directory);
    let (version_id, loader, loader_version) =
        install_dependencies(state, app, &index.dependencies).await?;
    state.control.checkpoint().await?;
    // Every import becomes versions/<name>/, with a profile that inherits the
    // installed vanilla base exactly like PCL and HMCL.
    let base = crate::resources::version_context(&root, &version_id)
        .map(|(base, _)| base)
        .unwrap_or_else(|_| version_id.clone());
    let desired = name.as_deref().unwrap_or(&index.name);
    let folder = import_folder_name(state, &config, &root, desired, &base)?;
    let final_dir = safe_join(&versions, &folder)?;
    if final_dir.exists() {
        return Err("整合包目标已存在".into());
    }
    crate::commands::write_instance_profile_at(
        state,
        &root,
        stage,
        &folder,
        &base,
        &version_id,
        &loader,
    )?;
    // Publish only after every inventoried file and both generated manifest
    // files are still present. A concurrent cleanup or failed write must never
    // turn into a successful registration with silently missing mods.
    let profile_relative = format!("{folder}.json");
    let profile = fs::read(safe_join(stage, &profile_relative)?).map_err(|e| e.to_string())?;
    let mut expected_inventory = inventory.clone();
    expected_inventory.push(instances::FileRecord {
        relative: profile_relative,
        size: profile.len() as u64,
        sha256: instances::sha256_bytes(&profile),
    });
    instances::verify_staged_files(stage, &expected_inventory)?;
    instances::require_staged_file(stage, &format!("{folder}.json"))?;
    instances::require_staged_file(stage, ".launcher-pack.json")?;
    crate::commands::prepare_isolated_folders(stage)?;
    let mut instance = instances::build_version_instance(
        desired,
        &folder,
        &final_dir,
        &config.game_directory,
        &loader,
        &loader_version,
    )?;
    if staged.override_paths.contains("icon.png")
        && instance_icon::read_bounded(&stage.join("icon.png"), PACK_ICON_LIMIT)
            .is_some_and(|bytes| PackIconFormat::from_bytes(&bytes).is_some())
    {
        instance.icon_path = Some(Path::new(&instance.game_directory).join("icon.png").to_string_lossy().into_owned());
    }
    // The loader folder this import installed is hidden behind the pack.
    instance.derived_from = parents.derived_from(&version_id, &folder);
    let StagedPack { downloaded, skipped, warnings, .. } = staged;
    // Cancelling while the lock is written must still leave only the disposable stage.
    state.control.checkpoint().await?;
    let task = online_lock.map(|hash| state.control.prepare_pack_install(&instance, hash)).transpose()?;
    instances::require_directory_available(state, &final_dir)?;
    if let Err((kept, error)) = publish_stage(&mut owned_stage, &final_dir) {
        return Err(format!("{PACK_STAGE_KEPT} {}：{error}", kept.display()));
    }
    let instance = instances::register_version_instance(state, instance)
        .map_err(|e| format!("{PACK_FILES_KEPT} {}，登记失败：{e}", final_dir.display()))?;
    if let Some(id) = task {
        // Both online callers fetch an optional icon after this returns.
        state.control.finish_with_result(&id, Ok(&instance));
    }
    Ok(PackImportResult {
        instance,
        downloaded,
        skipped_optional: skipped,
        warnings,
    })
}
async fn import_personal_backup(
    app: Option<&AppHandle>,
    state: &Arc<LauncherState>,
    archive: &Path,
    owned_stage: &mut instances::StagingDirectory,
    root: &Path,
    name: Option<String>,
) -> Result<PackImportResult, String> {
    let stage = owned_stage.path();
    let arc = state.clone();
    let path = archive.to_owned();
    let destination = stage.to_owned();
    let metadata: Value = tokio::task::spawn_blocking(move || {
        let metadata: Value = zip_json(&path, "launcher-backup.json")?;
        if metadata["formatVersion"] != 1 {
            return Err("不支持此个人备份格式".into());
        }
        let files: Vec<FileRecord> = serde_json::from_value(metadata["files"].clone())
            .map_err(|_| "个人备份缺少文件校验清单")?;
        extract_zip_controlled(&path, &destination, "", &["launcher-backup.json"], Some(&arc))?;
        if instances::collect_files_controlled(&destination, Some(&arc))? != files {
            return Err("个人备份内容校验失败，现有实例未改变".into());
        }
        Ok::<_, String>(metadata)
    }).await.map_err(|error| error.to_string())??;
    let old: Instance =
        serde_json::from_value(metadata["instance"].clone()).map_err(|_| "个人备份缺少实例信息")?;
    let mut backed_up_files: Vec<instances::FileRecord> = serde_json::from_value(metadata["files"].clone())
        .map_err(|_| "个人备份缺少文件校验清单")?;
    // A version-folder instance's backup carries its own profile (and, for a
    // vanilla folder, its client jar) at the top level. The import writes a
    // fresh profile for its new folder, so the old ones leave the stage and the
    // file list it checks, before anything is downloaded.
    if old.is_version_folder() {
        drop_old_profile_files(owned_stage.path(), &old.version_id, &mut backed_up_files)?;
    }
    let old_value = serde_json::to_value(&old).map_err(|e| e.to_string())?;
    let deps=serde_json::from_value::<BTreeMap<String,String>>(metadata["dependencies"].clone()).ok().filter(|v|!v.is_empty())
        .or_else(|| {
            let loader=old_value["loader"].as_str().unwrap_or("vanilla");
            if loader.is_empty()||loader=="vanilla" {Some(BTreeMap::from([("minecraft".into(),old.version_id.clone())]))}else{None}
        }).ok_or("此旧个人备份缺少加载器依赖元数据，无法保证正确安装。请先在原启动器重新导出带依赖的新备份。")?;
    let parents =
        crate::commands::LoaderParents::before_install(state, root, &state.snapshot()?.config.game_directory);
    let (version_id, loader, loader_version) = install_dependencies(state, app, &deps).await?;
    state.control.checkpoint().await?;
    let config = state.snapshot()?.config;
    let versions = safe_join(root, "versions")?;
    let base = crate::resources::version_context(root, &version_id)
        .map(|(base, _)| base)
        .unwrap_or_else(|_| version_id.clone());
    let desired = name.as_deref().unwrap_or(&old.name);
    let folder = import_folder_name(state, &config, root, desired, &base)?;
    let final_dir = safe_join(&versions, &folder)?;
    if final_dir.exists() {
        return Err("个人备份目标已存在".into());
    }
    crate::commands::write_instance_profile_at(
        state,
        root,
        owned_stage.path(),
        &folder,
        &base,
        &version_id,
        &loader,
    )?;
    let profile_relative = format!("{folder}.json");
    let profile = fs::read(safe_join(owned_stage.path(), &profile_relative)?)
        .map_err(|e| e.to_string())?;
    let mut expected_backup = backed_up_files.clone();
    expected_backup.push(instances::FileRecord {
        relative: profile_relative,
        size: profile.len() as u64,
        sha256: instances::sha256_bytes(&profile),
    });
    instances::verify_staged_files(owned_stage.path(), &expected_backup)?;
    instances::require_staged_file(owned_stage.path(), &format!("{folder}.json"))?;
    crate::commands::prepare_isolated_folders(owned_stage.path())?;
    let mut instance = instances::build_version_instance(
        desired,
        &folder,
        &final_dir,
        &config.game_directory,
        &loader,
        &loader_version,
    )?;
    // The loader folder this import installed is hidden behind the instance.
    instance.derived_from = parents.derived_from(&version_id, &folder);
    if let Some(relative) = old.icon_path.as_deref().and_then(|icon| {
        instance_icon::pack_icon_relative(Path::new(&old.game_directory), Path::new(icon))
    }) {
        if instance_icon::read_bounded(&owned_stage.path().join(relative), PACK_ICON_LIMIT)
            .is_some_and(|bytes| PackIconFormat::from_bytes(&bytes).is_some())
        {
            instance.icon_path = Some(Path::new(&instance.game_directory).join(relative).to_string_lossy().into_owned());
        }
    }
    state.control.checkpoint().await?;
    instances::require_directory_available(state, &final_dir)?;
    if let Err((kept, error)) = publish_stage(owned_stage, &final_dir) {
        return Err(format!(
            "无法提交个人备份，完整暂存目录保留在 {}：{error}",
            kept.display()
        ));
    }
    let instance = instances::register_version_instance(state, instance).map_err(|error| {
        format!("个人备份已完整保留在 {}，登记失败：{error}", final_dir.display())
    })?;
    Ok(PackImportResult {
        instance,
        downloaded: 0,
        skipped_optional: 0,
        warnings: Vec::new(),
    })
}

/// Leave a version-folder backup's own `<id>.json`, `<id>.jar` and
/// `<id>.json.backup-<uuid>` (top level) out of the stage
/// and out of `files`. The import writes a new profile for its own folder.
fn drop_old_profile_files(stage: &Path, old_id: &str, files: &mut Vec<FileRecord>) -> Result<(), String> {
    let profile = format!("{old_id}.json").to_ascii_lowercase();
    let jar = format!("{old_id}.jar").to_ascii_lowercase();
    let private_jar = format!(".voxelight-client/{jar}");
    let old_file = |relative: &str| {
        let lower = relative.to_ascii_lowercase();
        lower == private_jar || !relative.contains('/') && (lower == profile || lower == jar
            || crate::commands::profile_backup_token(relative, old_id).is_some())
    };
    for record in files.iter().filter(|record| old_file(&record.relative)) {
        let path = safe_join(stage, &record.relative)?;
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
            fs::remove_file(&path).map_err(|error| format!("无法移除个人备份中的旧版本配置：{error}"))?;
        }
    }
    files.retain(|record| !old_file(&record.relative));
    Ok(())
}

/// The Modrinth API base; tests point it at a local server.
fn modrinth_api() -> String {
    #[cfg(test)]
    if let Some(endpoints) = crate::resources::test_endpoints() {
        return endpoints.modrinth_api;
    }
    API.to_owned()
}

/// The versions of a Modrinth modpack project (it must be a modpack).
async fn fetch_pack_versions(state: &LauncherState, project_id: &str) -> Result<Vec<ApiVersion>, String> {
    identifier(project_id)?;
    let api = client(state, false)?;
    let base = modrinth_api();
    let project: ApiProject = json_response(api.get(format!("{base}/project/{project_id}"))).await?;
    if project.project_type != "modpack" {
        return Err("所选项目不是整合包".into());
    }
    json_response(
        api.get(format!("{base}/project/{}/version", project.id))
            .query(&[("include_changelog", "false")]),
    )
    .await
}

/// Release files of a modpack project newer than `installed` (all releases
/// when the installed file is gone: the bool), newest first. Up to 10 pages of
/// 50; stops on a short page or one that holds the installed file. Not wrapped
/// in `in_task`: the update check is not a task.
async fn curseforge_pack_versions(
    state: &LauncherState,
    project_id: u64,
    installed: Option<u64>,
) -> Result<(Vec<ModpackVersion>, bool), String> {
    let session = crate::curseforge::CfSession::new(state, None)?;
    let project = crate::curseforge::pack_project(&session, project_id).await.map_err(cf_platform)?;
    if project.class_id != Some(4471) {
        return Err("所选项目不是整合包".into());
    }
    let mut releases = Vec::new();
    let mut current = None;
    for page in 0..10 {
        let mut files = crate::curseforge::pack_files_page(&session, project_id, page * 50).await.map_err(cf_platform)?;
        let short = files.len() < 50;
        if let Some(id) = installed {
            if let Some(position) = files.iter().position(|file| file.id == id) {
                current = Some(files.remove(position));
            }
        }
        releases.extend(files.into_iter().filter(installable));
        if short || current.is_some() {
            break;
        }
    }
    let mut missing = false;
    if let Some(id) = installed {
        if current.is_none() {
            match crate::curseforge::pack_file(&session, project_id, id).await {
                Ok(file) => current = Some(file),
                Err(error) if error == crate::curseforge::NOT_FOUND => missing = true,
                Err(error) => return Err(cf_platform(error)),
            }
        }
    }
    if let Some(current) = current.as_ref() {
        releases.retain(|file| file.id != current.id && crate::curseforge::pack_newer(file, current));
    }
    releases.sort_by(|a, b| {
        if crate::curseforge::pack_newer(a, b) {
            std::cmp::Ordering::Less
        } else if crate::curseforge::pack_newer(b, a) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    let versions = releases
        .into_iter()
        .map(|file| {
            let loaders = file
                .game_versions
                .iter()
                .filter_map(|tag| match tag.to_ascii_lowercase().as_str() {
                    "fabric" => Some("fabric".into()),
                    "quilt" => Some("quilt".into()),
                    "forge" => Some("forge".into()),
                    "neoforge" => Some("neoforge".into()),
                    _ => None,
                })
                .collect();
            ModpackVersion {
                id: file.id.to_string(),
                name: file.label.clone(),
                version_number: file.label,
                game_versions: file
                    .game_versions
                    .iter()
                    .filter(|tag| tag.starts_with(|c: char| c.is_ascii_digit()))
                    .cloned()
                    .collect(),
                loaders,
                date_published: file.file_date,
                size: file.size,
            }
        })
        .collect();
    Ok((versions, missing))
}

#[tauri::command]
pub async fn list_modpack_versions(state: State<'_, Arc<LauncherState>>, project_id: String) -> crate::errors::AppResult<Vec<ModpackVersion>> {
    let mut versions = fetch_pack_versions(&state, &project_id).await?;
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    versions
        .into_iter()
        .map(|v| {
            let size = primary(&v)?.size;
            Ok(ModpackVersion {
                id: v.id,
                name: v.name,
                version_number: v.version_number,
                game_versions: v.game_versions,
                loaders: v.loaders,
                date_published: v.date_published,
                size,
            })
        })
        .collect()
}

#[tauri::command]
pub async fn list_curseforge_modpack_versions(
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
) -> crate::errors::AppResult<Vec<ModpackVersion>> {
    let project_id = crate::curseforge::project_id(&project_id)?;
    Ok(curseforge_pack_versions(&state, project_id, None).await?.0)
}
#[tauri::command]
pub async fn import_modpack(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    path: String,
    name: Option<String>,
    curseforge_api_key: Option<String>,
    include_optional: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackImportResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let path = crate::storage::display_profile_path(&grants.consume(PathUse::PackRead, &path, &window)?);
            let archive = checked_absolute(Path::new(&path))?;
            if !archive.is_file()
                || archive
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_none_or(|s| !["zip", "mrpack"].contains(&s.to_ascii_lowercase().as_str()))
            {
                return Err("请选择 .mrpack 或 .zip 文件".into());
            }
            let _operation = state.operation.lock().await;
            let task = state.control.begin("modpack", &path, "导入整合包")?;
            let result = import_inner(
                Some(&app),
                state.inner(),
                &archive,
                name,
                curseforge_api_key,
                include_optional.unwrap_or(false),
                None,
            )
            .await;
            state.control.finish_with_result(&task, result.as_ref().map(|pack| &pack.instance));
            result.map_err(crate::errors::expected)
        })
        .await
}
#[tauri::command]
pub async fn install_modrinth_modpack(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
    modpack_version_id: String,
    name: Option<String>,
    include_optional: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackImportResult> {
    let shared = state.inner().clone();
    let install_state = shared.clone();
    let install_project = project_id.clone();
    let install_version = modpack_version_id.clone();
    let install_name = name.clone();
    let optional = include_optional.unwrap_or(false);
    let install = async move {
        install_modrinth_modpack_body(
            &app,
            &install_state,
            &install_project,
            &install_version,
            install_name,
            optional,
        )
        .await
    };
    run_modrinth_modpack_command(
        &shared,
        request_id.as_deref(),
        project_id,
        modpack_version_id,
        name,
        optional,
        install,
    )
    .await
}

async fn run_modrinth_modpack_command<F>(
    state: &Arc<LauncherState>,
    request_id: Option<&str>,
    project_id: String,
    modpack_version_id: String,
    name: Option<String>,
    include_optional: bool,
    install: F,
) -> crate::errors::AppResult<PackImportResult>
where
    F: std::future::Future<Output = Result<PackImportResult, String>>,
{
    state
        .request_ledger
        .once(request_id, async {
            identifier(&project_id)?;
            identifier(&modpack_version_id)?;
            let _operation = state.operation.lock().await;
            let display = name.as_deref().map(str::trim).filter(|name| !name.is_empty());
            let retry = crate::downloads::RetryRequest::ModrinthModpack {
                project_id: project_id.clone(),
                modpack_version_id: modpack_version_id.clone(),
                name: name.clone(),
                include_optional,
            };
            let task = state.control.begin_recorded("modpack", &project_id, "安装 Modrinth 整合包", display, retry)?;
            let result = install.await;
            forget_retry_when_kept(state, &task, &result);
            state.control.finish_with_result(&task, result.as_ref().map(|pack| &pack.instance));
            result.map_err(crate::errors::expected)
        })
        .await
}

#[tauri::command]
pub async fn install_curseforge_modpack(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
    file_id: u64,
    name: Option<String>,
    include_optional: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackImportResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            crate::curseforge::project_id(&project_id)?;
            if file_id == 0 || file_id > u32::MAX as u64 {
                return Err("CurseForge 文件标识超出范围".into());
            }
            let _operation = state.operation.lock().await;
            let display = name.as_deref().map(str::trim).filter(|name| !name.is_empty());
            let retry = crate::downloads::RetryRequest::CurseforgeModpack {
                project_id: project_id.clone(),
                file_id,
                name: name.clone(),
                include_optional: include_optional.unwrap_or(false),
            };
            let task = state.control.begin_recorded("modpack", &project_id, "安装 CurseForge 整合包", display, retry)?;
            let result = install_curseforge_modpack_body(&app, &state, &project_id, file_id, name, include_optional.unwrap_or(false)).await;
            forget_retry_when_kept(&state, &task, &result);
            state.control.finish_with_result(&task, result.as_ref().map(|pack| &pack.instance));
            result.map_err(crate::errors::expected)
        })
        .await
}

/// A CurseForge modpack install retried from the Downloads page: queued behind
/// the operation lock, then the same install as the interactive one. The
/// journal never holds a key, so the retry uses the saved or built-in one.
pub(crate) async fn run_queued_curseforge_modpack(
    app: AppHandle,
    state: Arc<LauncherState>,
    task: String,
    project_id: String,
    file_id: u64,
    name: Option<String>,
    include_optional: bool,
) {
    let result = state
        .control
        .run_queued(&state.operation, &task, || async {
            let result = install_curseforge_modpack_body(&app, &state, &project_id, file_id, name, include_optional).await;
            forget_retry_when_kept(&state, &task, &result);
            result.inspect(|pack| state.control.record_instance(&task, &pack.instance))
        })
        .await;
    if let Some(Err(error)) = result {
        crate::minecraft::log(&app, &state, "error", error);
    }
}

/// A Modrinth modpack install retried from the Downloads page: queued behind
/// the operation lock, then the same install as the interactive one.
pub(crate) async fn run_queued_modpack(
    app: AppHandle,
    state: Arc<LauncherState>,
    task: String,
    project_id: String,
    modpack_version_id: String,
    name: Option<String>,
    include_optional: bool,
) {
    let result = state
        .control
        .run_queued(&state.operation, &task, || async {
            let result = install_modrinth_modpack_body(&app, &state, &project_id, &modpack_version_id, name, include_optional).await;
            forget_retry_when_kept(&state, &task, &result);
            result.inspect(|pack| state.control.record_instance(&task, &pack.instance))
        })
        .await;
    if let Some(Err(error)) = result {
        crate::minecraft::log(&app, &state, "error", error);
    }
}

/// A failure after the pack was staged or published keeps those files; a
/// second run would make another copy, so such a task is not offered again.
fn forget_retry_when_kept<T>(state: &LauncherState, task: &str, result: &Result<T, String>) {
    if result.as_ref().err().is_some_and(|error| error.starts_with(PACK_STAGE_KEPT) || error.starts_with(PACK_FILES_KEPT)) {
        state.control.set_retry(task, None);
    }
}

pub(crate) const PACK_STAGE_KEPT: &str = "无法提交整合包，完整暂存目录保留在";
pub(crate) const PACK_FILES_KEPT: &str = "整合包文件已完整保留在";

async fn install_modrinth_modpack_body(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    project_id: &str,
    modpack_version_id: &str,
    name: Option<String>,
    include_optional: bool,
) -> Result<PackImportResult, String> {
    async {
        // A retried install reads these from the journal on disk, so both
        // callers pass this check before any request is built from them.
        identifier(project_id)?;
        identifier(modpack_version_id)?;
        // The operation lock is held from here to the dependency install, so
        // refusing now is final and saves downloading a pack that cannot install.
        crate::minecraft::require_install_root_stopped(&state, &state.snapshot()?.config)?;
        let api = client(&state, false)?;
        let project: ApiProject =
            crate::resources::task_metadata(state, json_response(api.get(format!("{API}/project/{project_id}")))).await?;
        if project.project_type != "modpack" {
            return Err("所选项目不是整合包".into());
        }
        let version: ApiVersion =
            crate::resources::task_metadata(state, json_response(api.get(format!("{API}/version/{modpack_version_id}")))).await?;
        if version.project_id != project.id {
            return Err("整合包版本不属于所选项目".into());
        }
        let file = primary(&version)?;
        if !file.filename.to_ascii_lowercase().ends_with(".mrpack") {
            return Err(NOT_MRPACK.into());
        }
        let name = pack_display_name(name.as_deref().unwrap_or(&project.title));
        let directory = checked_absolute(&state.data_dir.join("pack-downloads"))?;
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        sweep_pack_downloads(&directory, std::time::Duration::from_secs(24 * 60 * 60));
        let archive = safe_join(&directory, &format!("{}.mrpack", uuid::Uuid::new_v4()))?;
        // The verified bytes stay in pack-cache; this copy only feeds the import.
        let _downloaded = RemoveOnDrop(archive.clone());
        fetch_verified(
            &state,
            &[file.url.clone()],
            &archive,
            file.size,
            &file.hashes,
        )
        .await?;
        let mut result = import_inner(
            Some(app),
            state,
            &archive,
            Some(name),
            None,
            include_optional,
            Some(PackOrigin::Modrinth {
                project_id: project.id,
                version_id: version.id,
                version_number: version.version_number,
            }),
        )
        .await?;
        let icon = project_icon_request(state, project.icon_url.as_str());
        keep_project_icon(state, &mut result, icon).await;
        Ok(result)
    }
    .await
}

async fn install_curseforge_modpack_body(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    project_id: &str,
    file_id: u64,
    name: Option<String>,
    include_optional: bool,
) -> Result<PackImportResult, String> {
    // A retried install reads these from the journal on disk, so both callers
    // pass this check before any request is built from them.
    let project_id = crate::curseforge::project_id(project_id)?;
    if file_id == 0 || file_id > u32::MAX as u64 {
        return Err("CurseForge 文件标识超出范围".into());
    }
    // The operation lock is held from here to the dependency install, so
    // refusing now is final and saves downloading a pack that cannot install.
    crate::minecraft::require_install_root_stopped(&state, &state.snapshot()?.config)?;
    // Never a key from the journal: a retry uses the saved or built-in key.
    let session = crate::curseforge::CfSession::new(state, None)?;
    let (project, file, url) = curseforge_pack_file(state, &session, project_id, file_id).await?;
    let name = pack_display_name(name.as_deref().unwrap_or(&project.name));
    let sha1 = file.sha1.clone().ok_or("CurseForge 文件没有 SHA-1，无法校验")?;
    let directory = checked_absolute(&state.data_dir.join("pack-downloads"))?;
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    sweep_pack_downloads(&directory, std::time::Duration::from_secs(24 * 60 * 60));
    let archive = safe_join(&directory, &format!("{}.zip", uuid::Uuid::new_v4()))?;
    // The verified bytes stay in pack-cache; this copy only feeds the import.
    let _downloaded = RemoveOnDrop(archive.clone());
    fetch_verified(
        &state,
        &[url],
        &archive,
        file.size,
        &BTreeMap::from([("sha1".into(), sha1)]),
    )
    .await?;
    let mut result = import_inner(
        Some(app),
        state,
        &archive,
        Some(name),
        None,
        include_optional,
        Some(PackOrigin::Curseforge {
            project_id,
            file_id,
            version_number: file.label,
        }),
    )
    .await?;
    let icon = project_icon_request(state, project.icon_url.as_deref());
    keep_project_icon(state, &mut result, icon).await;
    Ok(result)
}

pub(crate) fn export_dependencies(
    state: &LauncherState,
    instance: &Instance,
) -> Result<BTreeMap<String, String>, String> {
    instance_dependencies(state, instance)
        .map_err(|error| format!("{}{error}", crate::errors::EXPORT_DEPENDENCIES_PREFIX))
}

pub(crate) fn instance_dependencies(
    state: &LauncherState,
    instance: &Instance,
) -> Result<BTreeMap<String, String>, String> {
    let data = state.snapshot()?;
    let root = crate::minecraft::metadata_root(&data, Some(instance))?;
    let mut current = instance.version_id.clone();
    let mut visited = HashSet::new();
    let mut loader = None;
    for _ in 0..16 {
        if !visited.insert(current.clone()) {
            return Err("版本继承关系循环".into());
        }
        let path = safe_join(&root, &format!("versions/{current}/{current}.json"))?;
        // Managed vanilla records can name the base directly. Older records may
        // have only a pack lock and no loader fields.
        if visited.len() == 1 && !instance.is_version_folder()
            && matches!(instance.loader.as_str(), "" | "vanilla") && instance.loader_version.is_empty()
            && matches!(path.try_exists(), Ok(false))
        {
            let directory = crate::minecraft::game_directory(&data.config, &current, Some(instance))?;
            let local = checked_absolute(&directory.join(".launcher-pack.json"))?;
            if instance.loader == "vanilla" || !local.try_exists().map_err(|error| error.to_string())? {
                validate_id(&current)?;
                return Ok(BTreeMap::from([("minecraft".into(), current)]));
            }
            let value: Value = serde_json::from_slice(&fs::read(local).map_err(|e| e.to_string())?)
                .map_err(|_| "实例整合包元数据无效")?;
            let deps: BTreeMap<String, String> = serde_json::from_value(value["dependencies"].clone())
                .map_err(|_| "实例整合包依赖无效")?;
            if dependencies(&deps)?.0 == current {
                return Ok(deps);
            }
            return Err("实例版本与整合包依赖不一致".into());
        }
        let value: Value = serde_json::from_slice(
            &fs::read(path).map_err(|_| "缺少版本元数据，无法生成准确的整合包依赖")?,
        )
        .map_err(|_| "版本元数据无效")?;
        if !value.is_object() || value.get("inheritsFrom").is_some_and(|parent| !parent.is_string()) {
            return Err("版本元数据无效".into());
        }
        let value = crate::merged_profile::normalized(value);
        if loader.is_none() {
            loader = crate::resources::profile_loader(&value);
        }
        match crate::merged_profile::parent(&value, &current) {
            Some(parent) => {
                validate_id(parent)?;
                current = parent.into();
            }
            None => {
                // A complete version has a name of its own; a pack needs the
                // Minecraft version inside it.
                let current = crate::merged_profile::contained_version(&value, &root, &current).unwrap_or(current);
                let mut deps = BTreeMap::from([("minecraft".into(), current.clone())]);
                let (kind, version) = loader.unwrap_or((&instance.loader, String::new()));
                // The pack formats have no key for OptiFine.
                if !matches!(kind, "" | "vanilla" | "optifine") {
                    let key = match kind {
                        "fabric" => "fabric-loader",
                        "quilt" => "quilt-loader",
                        _ => kind,
                    };
                    let mut version = version.as_str();
                    if version.is_empty() && instance.loader == kind {
                        version = &instance.loader_version;
                    }
                    if version.is_empty() {
                        return Err("缺少加载器版本，无法生成准确的整合包依赖".into());
                    }
                    if matches!(kind, "forge" | "neoforge") {
                        version = version.strip_prefix(&format!("{current}-")).unwrap_or(version);
                    }
                    deps.insert(key.to_owned(), version.to_owned());
                }
                dependencies(&deps)?;
                return Ok(deps);
            }
        }
    }
    Err("版本继承关系过深".into())
}
fn credential_path(relative: &str) -> bool {
    relative.split('/').any(|part| {
        let part = part.to_ascii_lowercase();
        [
            "account",
            "token",
            "secret",
            "password",
            "credential",
            "auth",
            "cookie",
            "session",
        ]
        .iter()
        .any(|word| part.contains(word))
    })
}
fn include_shared_config(record: &FileRecord, include_configs: Option<bool>) -> bool {
    include_configs.unwrap_or(false) && ["config/", "defaultconfigs/", "kubejs/", "scripts/"].iter().any(|prefix| record.relative.starts_with(prefix))
}

fn without_disabled(value: &str) -> &str {
    if value.to_ascii_lowercase().ends_with(".disabled") {
        &value[..value.len() - 9]
    } else {
        value
    }
}
fn is_mod(relative: &str) -> bool {
    relative.starts_with("mods/")
        && without_disabled(relative)
            .to_ascii_lowercase()
            .ends_with(".jar")
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SharedExportOptions {
    include_configs: bool,
    include_resource_packs: bool,
    include_shader_packs: bool,
    include_saves: bool,
    include_owned_assets: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExcludedExportFile {
    path: String,
    reason: &'static str,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedExportPreview {
    download_references: Vec<String>,
    bundled_files: Vec<String>,
    excluded_files: Vec<ExcludedExportFile>,
    fingerprint: String,
}

struct SharedExportPlan {
    preview: SharedExportPreview,
    files: Vec<FileRecord>,
    index_files: Vec<PackFile>,
    raw_files: Vec<FileRecord>,
}

fn shareable_extra(record: &FileRecord, options: SharedExportOptions) -> Result<bool, &'static str> {
    let name = &record.relative;
    if credential_path(name) { return Err("credentialName"); }
    let allow = include_shared_config(record, Some(options.include_configs))
        || options.include_saves && name.starts_with("saves/");
    if allow && without_disabled(name).to_ascii_lowercase().ends_with(".jar") {
        return Err("unmappedJar");
    }
    Ok(allow)
}

async fn build_shared_export_plan(
    state: &LauncherState,
    instance: &Instance,
    root: &Path,
    options: SharedExportOptions,
) -> Result<SharedExportPlan, String> {
    instances::require_no_pending_restore_for(state, instance)?;
    let root_for_scan = root.to_path_buf();
    let files = tokio::task::spawn_blocking(move || {
        instances::collect_instance_files_controlled(&root_for_scan, None)
    })
        .await.map_err(|error| error.to_string())??;
    let mut hash_matches = HashMap::<String, Vec<(FileRecord, String)>>::new();
    let mut excluded_files = Vec::new();
    let mut raw_files = Vec::new();
    for record in &files {
        let path = &record.relative;
        if credential_path(path) {
            excluded_files.push(ExcludedExportFile { path: path.clone(), reason: "credentialName" });
        } else if is_mod(path)
            || options.include_resource_packs && path.starts_with("resourcepacks/")
            || options.include_shader_packs && path.starts_with("shaderpacks/") {
            state.control.checkpoint().await?;
            let file = safe_join(root, path)?;
            let (sha1, sha512, size) = tokio::task::spawn_blocking(move || hashes(&file))
                .await.map_err(|error| error.to_string())??;
            if size != record.size { return Err("导出期间资源文件发生变化".into()); }
            hash_matches.entry(sha512).or_default().push((record.clone(), sha1));
        } else {
            match shareable_extra(record, options) {
                Ok(true) => raw_files.push(record.clone()),
                Ok(false) => excluded_files.push(ExcludedExportFile { path: path.clone(), reason: "notSelected" }),
                Err(reason) => excluded_files.push(ExcludedExportFile { path: path.clone(), reason }),
            }
        }
    }
    let api = client(&state, false)?;
    let hashes: Vec<_> = hash_matches.keys().cloned().collect();
    let mut mappings = HashMap::<String, ApiVersion>::new();
    for chunk in hashes.chunks(100) {
        let request = api.post(format!("{API}/version_files"))
            .json(&json!({"algorithm":"sha512","hashes":chunk}));
        let result: HashMap<String, ApiVersion> = crate::resources::task_metadata(state, json_response(request)).await?;
        mappings.extend(result);
    }
    let mut index_files = Vec::new();
    for (hash, records) in hash_matches {
        let mapped = mappings.get(&hash).and_then(|version| version.files.iter()
            .find(|file| file.hashes.get("sha512").is_some_and(|value| value.eq_ignore_ascii_case(&hash))));
        for (record, sha1) in records {
            if let Some(file) = mapped {
                allowed_download(&file.url)?;
                index_files.push(PackFile { path: record.relative, hashes: BTreeMap::from([("sha1".into(), sha1), ("sha512".into(), hash.clone())]),
                    downloads: vec![file.url.clone()], file_size: record.size, env: None });
            } else if !is_mod(&record.relative) && options.include_owned_assets {
                raw_files.push(record);
            } else {
                excluded_files.push(ExcludedExportFile { path: record.relative, reason: "unmapped" });
            }
        }
    }
    index_files.sort_by(|a, b| a.path.cmp(&b.path));
    raw_files.sort_by(|a, b| a.relative.cmp(&b.relative));
    excluded_files.sort_by(|a, b| a.path.cmp(&b.path));
    // The confirmation covers export inventory hashes, actual reference URLs
    // and content choices; a change between approval and export must be shown again.
    let fingerprint = format!("{:x}", sha2::Sha256::digest(serde_json::to_vec(&(
        &instance.id, &instance.version_id, options, &files, &index_files, &raw_files, &excluded_files,
    )).map_err(|error| error.to_string())?));
    let preview = SharedExportPreview {
        download_references: index_files.iter().map(|file| file.path.clone()).collect(),
        bundled_files: std::iter::once("modrinth.index.json".to_owned()).chain(raw_files.iter()
            .map(|file| format!("overrides/{}", file.relative))).collect(),
        excluded_files, fingerprint,
    };
    Ok(SharedExportPlan { preview, files, index_files, raw_files })
}

#[tauri::command]
pub async fn plan_modrinth_export(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    options: SharedExportOptions,
    request_id: Option<String>,
) -> crate::errors::AppResult<SharedExportPreview> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state.operation.lock().await;
            let data = state.snapshot()?;
            let instance = instances::instance(&data, &instance_id)?;
            let directory = crate::minecraft::game_directory(&data.config, &instance.version_id, Some(&instance))?;
            let root = state.games.require_directory_stopped(&directory, Some(&instance_id), false)?;
            let task = state.control.begin_with_display("export", &instance_id, "检查共享整合包清单", &instance.name)?;
            let result = build_shared_export_plan(&state, &instance, &root, options).await;
            state.control.finish(&task, result.as_ref().err().map(String::as_str));
            Ok(result?.preview)
        })
        .await
}

#[tauri::command]
pub async fn export_modrinth_modpack(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    output_path: String,
    name: Option<String>,
    options: SharedExportOptions,
    confirmed_fingerprint: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackExportResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let output = grants.consume(PathUse::PackWrite, &output_path, &window)?;
            let _operation = state.operation.lock().await;
            let instance = instances::instance(&state.snapshot()?, &instance_id)?;
            let task = state.control.begin_with_display(
                "export",
                &instance_id,
                "导出 Modrinth 整合包",
                &instance.name,
            )?;
            let result = export_confirmed_shared_pack(
                &state,
                &instance,
                &output,
                name,
                options,
                &confirmed_fingerprint,
            )
            .await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result.map_err(crate::errors::expected)
        })
        .await
}

fn check_export_size(size: u64, limit: u64) -> Result<(), String> {
    if size > limit {
        return Err(format!("{}{size}\t{limit}", crate::errors::SHARED_EXPORT_SIZE_PREFIX));
    }
    Ok(())
}

async fn export_confirmed_shared_pack(
    state: &Arc<LauncherState>,
    instance: &Instance,
    output: &Path,
    name: Option<String>,
    options: SharedExportOptions,
    confirmed_fingerprint: &str,
) -> Result<PackExportResult, String> {
    let config = state.snapshot()?.config;
    let directory = crate::minecraft::game_directory(&config, &instance.version_id, Some(instance))?;
    let root = state.games.require_directory_stopped(&directory, Some(&instance.id), false)?;
    let output = checked_absolute(output)?;
    if output
        .extension()
        .and_then(|s| s.to_str())
        .is_none_or(|s| !s.eq_ignore_ascii_case("mrpack"))
    {
        return Err("整合包导出路径须以 .mrpack 结尾".into());
    }
    if output.exists() || output.starts_with(&root) {
        return Err("导出目标已存在或位于实例内部，请另选文件名和目录".into());
    }
    let plan = build_shared_export_plan(state, instance, &root, options).await?;
    if plan.preview.fingerprint != confirmed_fingerprint {
        return Err("instance.exportPreviewChanged".into());
    }
    let SharedExportPlan {
        preview,
        files,
        index_files,
        raw_files,
    } = plan;
    let warnings = preview
        .excluded_files
        .iter()
        .filter(|file| file.reason != "notSelected")
        .map(|file| file.path.clone())
        .collect::<Vec<_>>();
    let index=PackIndex{format_version:1,game:"minecraft".into(),version_id:uuid::Uuid::new_v4().to_string(),name:name.unwrap_or_else(||instance.name.clone()),
            summary:Some("Exported by VoxelightLauncher; mods are download references, never bundled without permission.".into()),files:index_files,dependencies:export_dependencies(state,instance)?};
    let metadata = serde_json::to_vec_pretty(&index).map_err(|e| e.to_string())?;
    check_export_size(metadata.len() as u64, MAX_METADATA as u64)?;
    let bundled = raw_files.iter().map(|file| file.size).sum::<u64>();
    let downloads = index.files.iter().map(|file| file.file_size).sum::<u64>();
    for size in raw_files.iter().map(|file| file.size).chain(index.files.iter().map(|file| file.file_size)) {
        check_export_size(size, MAX_ARCHIVE_BYTES)?;
    }
    // The ZIP contains the index, while the installed pack contains its downloads.
    check_export_size(bundled + metadata.len() as u64, MAX_PACK_BYTES)?;
    check_export_size(bundled + downloads, MAX_PACK_BYTES)?;
    pack_selection(&index, false)?;
    let parent = output.parent().ok_or("导出目录无效")?;
    checked_absolute(parent)?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temporary = safe_join(
        parent,
        &format!(".mrpack-export-{}.part", uuid::Uuid::new_v4()),
    )?;
    let result = PackExportResult {
        path: crate::storage::display_profile_path(&output),
        download_files: index.files.len(),
        override_files: raw_files.len(),
        warnings,
    };
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        instances::sync_checkpoint(&state)?;
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        let _cleanup = RemoveOnDrop(temporary.clone());
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644);
        zip.start_file("modrinth.index.json", options)
            .map_err(|e| e.to_string())?;
        zip.write_all(&metadata).map_err(|e| e.to_string())?;
        for record in &raw_files {
            instances::sync_checkpoint(&state)?;
            zip.start_file(
                format!("overrides/{}", record.relative),
                options.large_file(record.size >= u32::MAX as u64),
            )
            .map_err(|e| e.to_string())?;
            let input = fs::File::open(safe_join(&root, &record.relative)?).map_err(|e| e.to_string())?;
            crate::content::copy_content(&state, input, &mut zip)?;
        }
        zip.finish()
            .map_err(|e| e.to_string())?
            .sync_all()
            .map_err(|e| e.to_string())?;
        check_export_size(fs::metadata(&temporary).map_err(|e| e.to_string())?.len(), MAX_ARCHIVE_BYTES)?;
        inspect_zip_limits_controlled(
            &temporary, MAX_ARCHIVE_BYTES, MAX_PACK_BYTES, MAX_ARCHIVE_BYTES, Some(&state),
        )?;
        let latest = instances::collect_instance_files_controlled(&root, Some(&state))?;
        if latest != files {
            return Err("导出期间实例发生变化，请关闭游戏后重试".into());
        }
        if output.exists() {
            return Err("导出期间出现同名文件，现有文件未覆盖".into());
        }
        instances::sync_checkpoint(&state)?;
        instances::publish_archive_file(&temporary, &output).map_err(|e| e.to_string())
    }).await.map_err(|error| error.to_string())??;
    Ok(result)
}

#[cfg(test)]
mod tests;
