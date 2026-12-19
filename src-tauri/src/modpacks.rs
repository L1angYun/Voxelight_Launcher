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
mod tests {
    use super::*;

    fn zip_in_memory(build: impl FnOnce(&mut ZipWriter<std::io::Cursor<Vec<u8>>>)) -> ZipArchive<std::io::Cursor<Vec<u8>>> {
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        build(&mut zip);
        let bytes = zip.finish().unwrap().into_inner();
        ZipArchive::new(std::io::Cursor::new(bytes)).unwrap()
    }

    fn write_zip_entries(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    /// Rewrites an entry's declared uncompressed size in both headers, leaving
    /// the archive tiny on disk. The import inspections read these declared
    /// sizes, so a >8 GiB expansion can be tested without writing it.
    fn declare_uncompressed_size(path: &Path, name: &str, declared: u32) {
        let mut bytes = fs::read(path).unwrap();
        let mut at = 0usize;
        let mut patched = false;
        while let Some(found) = bytes[at..].windows(4).position(|window| window == b"PK\x01\x02") {
            let central = at + found;
            let name_len = u16::from_le_bytes([bytes[central + 28], bytes[central + 29]]) as usize;
            let extra_len = u16::from_le_bytes([bytes[central + 30], bytes[central + 31]]) as usize;
            let comment_len = u16::from_le_bytes([bytes[central + 32], bytes[central + 33]]) as usize;
            let entry_name = &bytes[central + 46..central + 46 + name_len];
            if entry_name == name.as_bytes() {
                bytes[central + 24..central + 28].copy_from_slice(&declared.to_le_bytes());
                let local = u32::from_le_bytes([
                    bytes[central + 42],
                    bytes[central + 43],
                    bytes[central + 44],
                    bytes[central + 45],
                ]) as usize;
                if bytes.get(local..local + 4) == Some(b"PK\x03\x04") {
                    bytes[local + 22..local + 26].copy_from_slice(&declared.to_le_bytes());
                }
                patched = true;
            }
            at = central + 46 + name_len + extra_len + comment_len;
        }
        assert!(patched, "entry {name} not found");
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn c6_zip_entry_cap_is_inclusive_at_the_limit() {
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let archive = |count: usize| {
            zip_in_memory(|zip| {
                for n in 0..count {
                    zip.start_file(format!("f{n}"), stored).unwrap();
                }
            })
        };
        let mut at_limit = archive(MAX_ZIP_ENTRIES);
        assert_eq!(inspect_zip_reader(&mut at_limit, u64::MAX, u64::MAX, None), Ok(()));
        let mut over = archive(MAX_ZIP_ENTRIES + 1);
        assert_eq!(
            inspect_zip_reader(&mut over, u64::MAX, u64::MAX, None),
            Err("ZIP 文件数量超过限制".into())
        );
    }

    fn forged_zip64(entries: u64, directory_size: u64, directory_offset: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PK\x06\x06");
        bytes.extend_from_slice(&44u64.to_le_bytes());
        bytes.extend_from_slice(&45u16.to_le_bytes());
        bytes.extend_from_slice(&45u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&entries.to_le_bytes());
        bytes.extend_from_slice(&directory_size.to_le_bytes());
        bytes.extend_from_slice(&directory_offset.to_le_bytes());
        bytes.extend_from_slice(b"PK\x06\x07");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(b"PK\x05\x06");
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
        bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
        bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes
    }

    #[test]
    fn forged_zip_end_records_are_refused_before_opening() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/pack-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let huge_entries = root.join("huge-entries.zip");
        fs::write(&huge_entries, forged_zip64(1_000_000, 0, 0)).unwrap();
        assert_eq!(
            inspect_zip_limits_controlled(
                &huge_entries,
                MAX_ZIP_BYTES,
                MAX_ZIP_BYTES,
                MAX_ZIP_BYTES,
                None,
            )
            .unwrap_err(),
            "ZIP 文件数量超过限制"
        );
        let directory_past_end = root.join("directory-past-end.zip");
        fs::write(&directory_past_end, forged_zip64(0, 1_000_000, 0)).unwrap();
        assert_eq!(
            inspect_zip_limits_controlled(
                &directory_past_end,
                MAX_ZIP_BYTES,
                MAX_ZIP_BYTES,
                MAX_ZIP_BYTES,
                None,
            )
            .unwrap_err(),
            "文件不是有效 ZIP 压缩包"
        );
        fs::remove_dir_all(root).unwrap();
    }

    fn classic_zip_with_exact_entry_count(count: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut central = Vec::new();
        for index in 0..count {
            let name = format!("f{index:05}");
            let offset = bytes.len() as u32;
            bytes.extend_from_slice(b"PK\x03\x04");
            bytes.extend_from_slice(&20u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&(name.len() as u16).to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(name.as_bytes());

            central.extend_from_slice(b"PK\x01\x02");
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let directory_offset = bytes.len() as u32;
        let directory_size = central.len() as u32;
        bytes.extend_from_slice(&central);
        bytes.extend_from_slice(b"PK\x05\x06");
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes.extend_from_slice(&(count as u16).to_le_bytes());
        bytes.extend_from_slice(&(count as u16).to_le_bytes());
        bytes.extend_from_slice(&directory_size.to_le_bytes());
        bytes.extend_from_slice(&directory_offset.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        bytes
    }

    fn stored_zip64_archive(prefix: &[u8], comment: &[u8], trailing: &[u8]) -> Vec<u8> {
        let name = b"entry.txt";
        let data = b"hello";
        let mut image = Vec::new();
        image.extend_from_slice(b"PK\x03\x04");
        image.extend_from_slice(&20u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&(data.len() as u32).to_le_bytes());
        image.extend_from_slice(&(data.len() as u32).to_le_bytes());
        image.extend_from_slice(&(name.len() as u16).to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(name);
        image.extend_from_slice(data);

        let directory_offset = image.len() as u64;
        image.extend_from_slice(b"PK\x01\x02");
        image.extend_from_slice(&20u16.to_le_bytes());
        image.extend_from_slice(&20u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&(data.len() as u32).to_le_bytes());
        image.extend_from_slice(&(data.len() as u32).to_le_bytes());
        image.extend_from_slice(&(name.len() as u16).to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(name);
        let directory_size = image.len() as u64 - directory_offset;
        let record_offset = image.len() as u64;

        image.extend_from_slice(b"PK\x06\x06");
        image.extend_from_slice(&44u64.to_le_bytes());
        image.extend_from_slice(&45u16.to_le_bytes());
        image.extend_from_slice(&45u16.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&1u64.to_le_bytes());
        image.extend_from_slice(&1u64.to_le_bytes());
        image.extend_from_slice(&directory_size.to_le_bytes());
        image.extend_from_slice(&directory_offset.to_le_bytes());
        image.extend_from_slice(b"PK\x06\x07");
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&record_offset.to_le_bytes());
        image.extend_from_slice(&1u32.to_le_bytes());

        image.extend_from_slice(b"PK\x05\x06");
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&0u16.to_le_bytes());
        image.extend_from_slice(&1u16.to_le_bytes());
        image.extend_from_slice(&1u16.to_le_bytes());
        image.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        image.extend_from_slice(&(directory_offset as u32).to_le_bytes());
        image.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        image.extend(comment);

        let mut bytes = prefix.to_vec();
        bytes.extend(image);
        bytes.extend(trailing);
        bytes
    }

    #[test]
    fn classic_zip_with_65535_entries_passes_preflight() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/pack-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let path = root.join("classic-65535.zip");
        fs::write(&path, classic_zip_with_exact_entry_count(65_535)).unwrap();
        let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(reader.len(), 65_535);
        assert!(
            open_zip_checked(&path).is_ok(),
            "preflight refused a classic 65,535-entry archive accepted by ZipArchive::new"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prefixed_zip64_archive_passes_preflight() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/pack-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let path = root.join("prefixed-zip64.zip");
        let mut prefix = vec![0x90u8; 4096];
        prefix[..2].copy_from_slice(b"MZ");
        fs::write(&path, stored_zip64_archive(&prefix, b"", b"")).unwrap();
        let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(reader.len(), 1);
        assert!(
            open_zip_checked(&path).is_ok(),
            "preflight refused a prefixed ZIP64 archive accepted by ZipArchive::new"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prefixed_zip64_archive_ignores_an_earlier_decoy_end_record() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/pack-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let path = root.join("prefixed-zip64-decoy.zip");
        let mut prefix = vec![0x90u8; 4096];
        prefix[..2].copy_from_slice(b"MZ");
        let mut bytes = stored_zip64_archive(&prefix, b"", b"");
        // The locator's record offset is relative to the ZIP image. Put a decoy
        // ZIP64 end record earlier in the self-extracting prefix; the reader
        // rejects it as inconsistent and keeps searching for the real record.
        let locator = bytes.len() - 22 - 20;
        let decoy = 512usize;
        let record_size = (locator - decoy - 12) as u64;
        bytes[decoy..decoy + 4].copy_from_slice(b"PK\x06\x06");
        bytes[decoy + 4..decoy + 12].copy_from_slice(&record_size.to_le_bytes());
        bytes[decoy + 12..decoy + 14].copy_from_slice(&45u16.to_le_bytes());
        bytes[decoy + 14..decoy + 16].copy_from_slice(&45u16.to_le_bytes());
        bytes[decoy + 16..decoy + 20].copy_from_slice(&0u32.to_le_bytes());
        bytes[decoy + 20..decoy + 24].copy_from_slice(&0u32.to_le_bytes());
        bytes[decoy + 24..decoy + 32].copy_from_slice(&1_000_000u64.to_le_bytes());
        bytes[decoy + 32..decoy + 40].copy_from_slice(&1_000_000u64.to_le_bytes());
        bytes[decoy + 40..decoy + 48].copy_from_slice(&0u64.to_le_bytes());
        bytes[decoy + 48..decoy + 56].copy_from_slice(&0u64.to_le_bytes());
        fs::write(&path, &bytes).unwrap();
        let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(reader.len(), 1);
        assert!(
            open_zip_checked(&path).is_ok(),
            "preflight refused a prefixed ZIP64 archive accepted by ZipArchive::new"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zip64_archive_with_long_comment_passes_preflight() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/pack-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let path = root.join("long-comment-zip64.zip");
        let comment = vec![b'c'; 65_535];
        fs::write(&path, stored_zip64_archive(&[], &comment, &[0u8; 8])).unwrap();
        let reader = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(reader.len(), 1);
        assert_eq!(reader.comment().len(), comment.len());
        assert!(
            open_zip_checked(&path).is_ok(),
            "preflight refused a ZIP64 archive with a maximum-length comment accepted by ZipArchive::new"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn c6_compression_ratio_boundaries() {
        const MIB: u64 = 1024 * 1024;
        assert!(!suspicious_ratio(MIB, 1), "1 MiB itself is never checked");
        assert!(!suspicious_ratio(MIB + 1000, (MIB + 1000) / 1000), "exactly 1000:1 is allowed");
        assert!(suspicious_ratio(1001 * 2 * MIB, 2 * MIB), "1001:1 is refused");
        assert!(!suspicious_ratio(16 * MIB, 0), "a zero compressed size is not a ratio");

        let zeros = vec![0u8; 16 * MIB as usize];
        let entry = |method| {
            zip_in_memory(|zip| {
                zip.start_file("zeros.bin", SimpleFileOptions::default().compression_method(method))
                    .unwrap();
                std::io::Write::write_all(zip, &zeros).unwrap();
            })
        };
        let mut deflated = entry(CompressionMethod::Deflated);
        {
            let file = deflated.by_index(0).unwrap();
            assert!(
                file.size() / file.compressed_size() > 1000,
                "fixture precondition: deflated zeros exceed 1000:1"
            );
        }
        assert_eq!(
            inspect_zip_reader(&mut deflated, u64::MAX, u64::MAX, None),
            Err("ZIP 压缩比例异常，拒绝解压".into())
        );
        let mut stored = entry(CompressionMethod::Stored);
        assert_eq!(inspect_zip_reader(&mut stored, u64::MAX, u64::MAX, None), Ok(()));
    }

    #[test]
    fn c6_import_requires_a_modrinth_index_for_online_installs_and_checks_cancel_before_publish() {
        let source = crate::storage::executable_source(include_str!("modpacks.rs"));
        let (_, body) = source.split_once("async fn import_inner(").unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let origin = body.find("if origin.as_ref().is_some_and(|origin| !origin.matches_archive(modrinth, curse)) {").unwrap();
        let stage = body.find("pack_staging_directory(&root)?").unwrap();
        assert!(origin < stage, "a non-Modrinth archive with a Modrinth origin stops before staging");
        let lock = body.find("write_import_lock(").unwrap();
        let publish = body.find("publish_stage(&mut owned_stage, &final_dir)").unwrap();
        let checkpoint = body[lock..publish].rfind("state.control.checkpoint().await?;").map(|at| lock + at);
        assert!(checkpoint.is_some_and(|at| at > lock), "cancellation is checked after the lock and before publishing");
    }

    const IMPORT_FABRIC: &str = "fabric-loader-0.16.9-1.21.1";

    /// An empty game folder under `root` and its launcher state.
    pub(super) fn import_fixture(root: &Path) -> Arc<LauncherState> {
        let game = root.join("game");
        fs::create_dir_all(&game).unwrap();
        let mut config = crate::models::Config {
            game_directory: game.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        Arc::new(LauncherState::test_fixture(
            root.join("data"),
            crate::models::Persisted { config, ..Default::default() },
            crate::storage::test_client(),
        ))
    }

    /// What the Fabric 1.21.1 install writes into `game`: the vanilla base and
    /// the loader folder, each only if it is not there yet.
    fn import_fabric_install(
        game: PathBuf,
    ) -> impl FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String> {
        move |deps| {
            assert_eq!(deps.get("minecraft").map(String::as_str), Some("1.21.1"));
            assert_eq!(deps.get("fabric-loader").map(String::as_str), Some("0.16.9"));
            for (id, metadata) in [
                ("1.21.1", json!({ "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main" })),
                (IMPORT_FABRIC, json!({
                    "id": IMPORT_FABRIC, "inheritsFrom": "1.21.1",
                    "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                    "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" },
                    "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
                })),
            ] {
                let directory = game.join("versions").join(id);
                if !directory.exists() {
                    fs::create_dir_all(&directory).unwrap();
                    fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
                }
            }
            Ok((IMPORT_FABRIC.into(), "fabric".into(), "0.16.9".into()))
        }
    }

    /// The names of the regular files directly in `directory`, sorted.
    fn top_level_files(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_type().unwrap().is_file())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    const PACK_ICON_PNG: &[u8] = include_bytes!("../icons/32x32.png");

    #[test]
    fn modrinth_project_icon_is_optional_and_uses_the_download_allowlist() {
        let root = test_root();
        let state = import_fixture(&root);
        let mut metadata = json!({"id": "fixture", "title": "Fixture", "project_type": "modpack"});
        let parse_icon = |metadata: &Value| {
            let project: ApiProject = serde_json::from_value(metadata.clone()).unwrap();
            project_icon_request(&state, project.icon_url.as_str()).map(|request| request.build().unwrap().url().to_string())
        };
        assert_eq!(parse_icon(&metadata), None);
        metadata["icon_url"] = json!("https://cdn.modrinth.com/data/fixture/icon.png");
        assert_eq!(parse_icon(&metadata).as_deref(), metadata["icon_url"].as_str());
        metadata["icon_url"] = json!("https://cdn.modrinth.com.example.test/icon.png");
        assert_eq!(parse_icon(&metadata), None);
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_import_accepts_no_override_layer_and_ignores_unselected_files() {
        let root = test_root();
        let state = import_fixture(&root);
        c12_save_key(&state);
        let archive = root.join("pack.zip");
        let stage = root.join("stage");
        fs::create_dir(&stage).unwrap();
        let mut manifest = json!({
            "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Fixture",
            "minecraft": {"version": "1.21.1", "modLoaders": []}, "files": []
        });
        for _ in 0..2 {
            write_zip_entries(&archive, &[
                ("manifest.json", manifest.to_string().as_bytes()),
                ("overrides/ignored.txt", b"no layer"),
            ]);
            let pack = block_on(curse_into(&state, &archive, &stage, None, false)).unwrap();
            assert!(pack.override_paths.is_empty());
            assert!(top_level_files(&stage).is_empty());
            manifest["overrides"] = json!("");
        }
        manifest["overrides"] = json!("../invalid");
        manifest["files"] = json!([{"projectID": 1, "fileID": 1, "required": true}]);
        write_zip_entries(&archive, &[("manifest.json", manifest.to_string().as_bytes())]);
        let api = RangeServer::new(vec![c12_json(json!({"data": []}))]);
        let _endpoints = c12_endpoints(&state, &api);
        let error = block_on(curse_into(&state, &archive, &stage, None, false)).err().unwrap();
        assert_eq!(error, archive_relative("../invalid").unwrap_err());
        assert_eq!(api.count(), 0, "an unsafe prefix stops before manifest resolution");
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn c26_registered_online_pack_is_complete_before_the_icon_and_after_restart() {
        use crate::downloads::{DownloadControl, RetryRequest};
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let root = holder.path();
        let mut state = import_fixture(root);
        let data_dir = state.data_dir.clone();
        Arc::get_mut(&mut state).unwrap().control = DownloadControl::load(data_dir.clone(), 0, &Default::default()).unwrap();
        let archive = root.join("pack.mrpack");
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
            "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
        });
        write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
        let task = state.control.begin_recorded("modpack", "pack", "Pack", None, RetryRequest::ModrinthModpack {
            project_id: "pack".into(), modpack_version_id: "v1".into(), name: None, include_optional: false,
        }).unwrap();
        let origin = PackOrigin::Modrinth {
            project_id: "pack".into(), version_id: "v1".into(), version_number: "1".into(),
        };
        set_import_install(import_fabric_install(root.join("game")));
        let pack = block_on(import_inner(None, &state, &archive, None, None, false, Some(origin))).unwrap();
        let before_icon = state.control.list().remove(0);
        let registered = state.snapshot().unwrap();
        drop(state);

        // Simulate losing the terminal journal write just after registration.
        let journal = data_dir.join("download-jobs.json");
        let mut jobs: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        jobs[0]["status"] = json!("running");
        jobs[0]["resultInstanceId"] = Value::Null;
        jobs[0]["resultGameFolder"] = Value::Null;
        fs::write(&journal, jobs.to_string()).unwrap();
        let reopened = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
        let row = reopened.list().remove(0);
        assert_eq!(row.status, "completed");
        assert!(!row.retryable && reopened.queue_retry(&task).is_err());
        assert_eq!(row.result_instance_id.as_ref(), Some(&pack.instance.id));
        assert_eq!(row.result_game_folder.as_ref(), Some(&pack.instance.game_folder));
        assert_eq!(before_icon.status, "completed");
        assert_eq!(registered.instances.len(), 1);
        let mut published = registered.clone();
        published.instances[0].hidden = true;
        fs::write(&journal, jobs.to_string()).unwrap();
        let stale = DownloadControl::load(data_dir.clone(), 0, &published).unwrap();
        assert!(!stale.list()[0].retryable && stale.list()[0].result_instance_id.is_none());
        published.instances.clear();
        fs::write(&journal, jobs.to_string()).unwrap();
        let unregistered = DownloadControl::load(data_dir.clone(), 0, &published).unwrap();
        assert!(!unregistered.list()[0].retryable);

        let game = root.join("game");
        let offline = root.join("offline");
        fs::rename(&game, &offline).unwrap();
        fs::write(&journal, jobs.to_string()).unwrap();
        let disconnected = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
        disconnected.set_retry_folder(&registered.config.game_directory);
        let offered = disconnected.list()[0].retryable;
        fs::rename(&offline, &game).unwrap();
        assert!(disconnected.queue_retry(&task).is_err(), "the original install is back");
        assert!(!offered && disconnected.list().len() == 1);
        disconnected.refresh_deferred_packs(&registered);
        assert_eq!(disconnected.list()[0].status, "completed");

        let lock = Path::new(&pack.instance.game_directory).join(".launcher-pack.json");
        let bytes = fs::read(&lock).unwrap();
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
        fs::write(&journal, jobs.to_string()).unwrap();
        let unreadable = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
        unreadable.set_retry_folder(&registered.config.game_directory);
        assert!(!unreadable.list()[0].retryable && unreadable.queue_retry(&task).is_err());
        fs::remove_dir(&lock).unwrap();
        fs::write(&lock, &bytes).unwrap();
        assert!(unreadable.queue_retry(&task).is_err());

        // A different installation at the same path is not this task.
        fs::write(Path::new(&pack.instance.game_directory).join(".launcher-pack.json"), b"{}").unwrap();
        fs::write(&journal, jobs.to_string()).unwrap();
        let missing = DownloadControl::load(data_dir.clone(), 0, &registered).unwrap();
        missing.set_retry_folder(&registered.config.game_directory);
        assert!(missing.list()[0].retryable);
        fs::write(&lock, bytes).unwrap();
        assert!(missing.queue_retry(&task).is_err(), "revalidate on admission");
        assert!(!missing.list()[0].retryable, "hide Retry once the original installation returns");
        fs::rename(&pack.instance.game_directory, root.join("removed")).unwrap();
        assert!(missing.queue_retry(&task).is_ok(), "confirmed absent installation");
    }

    #[test]
    fn pack_import_clips_titles_and_removes_controls() {
        let root = test_root();
        let state = import_fixture(&root);
        let archive = root.join("pack.mrpack");
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": format!("A\t{}", "b".repeat(90)),
            "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
        });
        write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
        for (name, expected) in [(None, format!("A{}", "b".repeat(79))), (Some("My\nPack".into()), "MyPack".into())] {
            set_import_install(import_fabric_install(root.join("game")));
            let imported = block_on(import_inner(None, &state, &archive, name, None, false, None)).unwrap();
            assert_eq!(imported.instance.name, expected);
        }
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_import_rejects_an_unreadable_lock_before_installing_dependencies() {
        let root = test_root();
        let state = import_fixture(&root);
        let archive = root.join("pack.mrpack");
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
            "files": [], "dependencies": {"minecraft": "1.21.1"}
        });
        write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
        let origin = PackOrigin::Modrinth {
            project_id: "pack".into(), version_id: "ver".into(), version_number: "a".repeat(257),
        };
        let error = block_on(import_inner(None, &state, &archive, None, None, false, Some(origin))).err().unwrap();
        assert_eq!(error, pack_update::LOCK_INVALID);
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_import_rejects_an_oversized_lock_without_writing_it() {
        let root = test_root();
        let state = import_fixture(&root);
        let archive = root.join("pack.mrpack");
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
            "files": [], "dependencies": {"minecraft": "1.21.1"}
        });
        write_zip_entries(&archive, &[("modrinth.index.json", index.to_string().as_bytes())]);
        let staged = block_on(mrpack_into(&state, &archive, &root, false)).unwrap();
        let prefix = format!("{}/", "a".repeat(127)).repeat(64);
        let records: Vec<_> = (0..2048).map(|i| FileRecord {
            relative: format!("{prefix}{i}"), size: 1, sha256: "a".repeat(64),
        }).collect();
        let origin = PackOrigin::Modrinth {
            project_id: "pack".into(), version_id: "ver".into(), version_number: "1".into(),
        };
        let result = write_import_lock(&root, &staged, Some(&origin), &records, false);
        assert_eq!(result.err().as_deref(), Some(pack_update::LOCK_INVALID));
        assert!(!root.join(".launcher-pack.json").exists());
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn local_pack_imports_use_only_a_valid_icon_at_the_overrides_root() {
        let root = test_root();
        let state = import_fixture(&root);
        c12_save_key(&state);
        for (extension, name, embedded_icon) in [
            ("mrpack", "Modrinth local", Some(PACK_ICON_PNG)),
            ("zip", "CurseForge local", Some(PACK_ICON_PNG)),
            ("zip", "Broken icon", Some(b"not an image")),
            ("mrpack", "Nested icon", None),
        ] {
            let archive = root.join(format!("{name}.{extension}"));
            let mut overrides = vec![("config/icon.png", PACK_ICON_PNG)];
            if let Some(icon) = embedded_icon {
                overrides.push(("icon.png", icon));
            }
            if extension == "zip" {
                c12_zip(&archive, name, Vec::new(), &overrides);
            } else {
                let index = json!({
                    "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": name,
                    "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
                }).to_string();
                let entries: Vec<_> = overrides.iter().map(|(path, bytes)| (format!("overrides/{path}"), *bytes)).collect();
                let mut files = vec![("modrinth.index.json", index.as_bytes())];
                files.extend(entries.iter().map(|(path, bytes)| (path.as_str(), *bytes)));
                write_zip_entries(&archive, &files);
            }
            set_import_install(import_fabric_install(root.join("game")));
            let imported = block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
            let path = imported.instance.icon_path.as_deref().map(Path::new);
            if embedded_icon == Some(PACK_ICON_PNG) {
                let icon = root.join("game/versions").join(name).join("icon.png");
                assert_eq!(path, Some(icon.as_path()));
                assert_eq!(fs::read(&icon).unwrap(), PACK_ICON_PNG);
                let record = instances::instance(&state.snapshot().unwrap(), &imported.instance.id).unwrap();
                assert_eq!(record.icon_path, imported.instance.icon_path);
            } else {
                assert_eq!(path, None);
            }
        }
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn project_icon_responses_enforce_status_content_and_length_without_failing_install() {
        use base64::{engine::general_purpose::STANDARD, Engine};

        let root = test_root();
        let state = import_fixture(&root);
        let oversized = vec![0; 512 * 1024 + 1];
        let no_image_data = [&PACK_ICON_PNG[..33], &PACK_ICON_PNG[PACK_ICON_PNG.len() - 12..]].concat();
        let jpeg = STANDARD.decode(concat!(
            "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0",
            "NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/9oACAEBAAA/AOPr/9k=",
        )).unwrap();
        let webp = STANDARD.decode("UklGRjQAAABXRUJQVlA4ICgAAACQAQCdASoBAAEAAUAmJaACdLoAA5gA/vvBK67xaUa/+Wf+f3xd4cAA").unwrap();
        let valid_formats = [
            ("icon.png", PACK_ICON_PNG),
            ("icon.jpg", jpeg.as_slice()),
            ("icon.webp", webp.as_slice()),
            (".voxelight-icon/icon.png", PACK_ICON_PNG),
        ];
        let mut responses = vec![
            Scripted::status(404).with_body(PACK_ICON_PNG.to_vec()),
            Scripted::ok(b"<svg xmlns='http://www.w3.org/2000/svg'/>", "fixture"),
            Scripted::ok(&no_image_data, "fixture"),
            Scripted::ok(&oversized, "fixture"),
            Scripted::ok(&oversized, "fixture").without_length(),
        ];
        responses.extend(valid_formats.iter().map(|(_, bytes)| {
            Scripted::ok(bytes, "fixture").with_headers(vec![("Content-Type", "application/octet-stream".into())])
        }));
        let server = RangeServer::new(responses);
        let dir = root.join("game/versions/Installed pack");
        fs::create_dir_all(&dir).unwrap();
        let config = state.snapshot().unwrap().config;
        let instance = instances::build_version_instance(
            "Installed pack", "Installed pack", &dir, &config.game_directory, "fabric", "0.16.9",
        ).unwrap();
        let mut result = PackImportResult {
            instance: instances::register_version_instance(&state, instance).unwrap(),
            downloaded: 0,
            skipped_optional: 0,
            warnings: Vec::new(),
        };
        let network = client(&state, true).unwrap();
        let request = || network.get(local(&server));
        block_on(async {
            for _ in 0..5 {
                keep_project_icon(&state, &mut result, Some(request())).await;
                assert!(result.instance.icon_path.is_none());
                assert!(top_level_files(&dir).is_empty());
            }
            for (file_name, bytes) in valid_formats {
                keep_project_icon(&state, &mut result, Some(request())).await;
                let expected = dir.join(file_name);
                assert_eq!(result.instance.icon_path.as_deref().map(Path::new), Some(expected.as_path()));
                assert_eq!(fs::read(expected).unwrap(), bytes);
            }
        });
        assert_eq!(fs::read(dir.join("icon.png")).unwrap(), PACK_ICON_PNG);
        assert_eq!(server.count(), 9);
        let record = instances::instance(&state.snapshot().unwrap(), &result.instance.id).unwrap();
        assert_eq!(record.icon_path, result.instance.icon_path);
        drop(state);
        cleanup(&root);
    }

    fn visible_versions(state: &LauncherState) -> Vec<String> {
        instances::sync_version_instances(state).unwrap();
        let mut versions: Vec<String> = instances::visible_instances(&state.snapshot().unwrap())
            .into_iter()
            .map(|instance| instance.version_id)
            .collect();
        versions.sort();
        versions
    }

    #[test]
    fn personal_backup_named_manifest_restores_worlds_and_profile() {
        let root = instances::StagingDirectory::create(test_root()).unwrap();
        let source = import_fixture(&root.path().join("source"));
        let archive = root.path().join("manifest.zip");
        let game = PathBuf::from(source.snapshot().unwrap().config.game_directory);
        let pack = game.join("versions/manifest");
        fs::create_dir_all(pack.join("saves/Example")).unwrap();
        fs::write(pack.join("saves/Example/level.dat"), b"level").unwrap();
        fs::create_dir_all(game.join("versions/1.21.1")).unwrap();
        fs::write(game.join("versions/1.21.1/1.21.1.json"), br#"{"id":"1.21.1","type":"release"}"#).unwrap();
        fs::write(pack.join("manifest.json"), br#"{"id":"manifest","inheritsFrom":"1.21.1",
            "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}]}"#).unwrap();
        fs::write(pack.join(".launcher-pack.json"),
            br#"{"dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.9"}}"#).unwrap();
        let record = instances::build_version_instance(
            "manifest", "manifest", &pack, game.to_str().unwrap(), "fabric", "0.16.9",
        ).unwrap();
        let record = instances::register_version_instance(&source, record).unwrap();
        let output = archive.clone();
        block_on(async move {
            tokio::task::spawn_blocking(move || {
                instances::export_zip_inner(&source, &record.id, output.to_str().unwrap())
            }).await.unwrap().unwrap();
        });

        let target = import_fixture(&root.path().join("target"));
        set_import_install(import_fabric_install(root.path().join("target/game")));
        let result = block_on(import_inner(None, &target, &archive, None, None, false, None)).unwrap();
        let restored = Path::new(&result.instance.game_directory);
        assert_eq!(fs::read(restored.join("saves/Example/level.dat")).unwrap(), b"level");
        assert!(instances::profile_is_owned(&target.snapshot().unwrap(), &restored.join("manifest.json")));
    }

    #[test]
    fn imported_pack_is_isolated_without_a_registration() {
        let root = instances::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(root.path());
        let game = root.path().join("game");
        fs::create_dir_all(game.join("saves")).unwrap();
        let archive = root.path().join("pack.mrpack");
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Pack",
            "files": [], "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}
        });
        write_zip_entries(&archive, &[
            ("modrinth.index.json", index.to_string().as_bytes()),
            ("overrides/servers.dat", b"servers"),
        ]);
        set_import_install(import_fabric_install(game.clone()));
        block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
        let own = game.join("versions/Pack");
        assert_eq!(instances::decide_version_isolation(&game, "Pack", false).unwrap(), (true, own.clone()));
        assert!(own.join("mods").is_dir() && own.join("saves").is_dir());
    }

    #[test]
    fn a_personal_backup_of_a_version_folder_imports_into_a_free_and_a_taken_name() {
        let root = test_root();
        // The instance on the old PC: a named Fabric instance with its mods and
        // worlds, and a client jar and profile backup left in its folder.
        let source = import_fixture(&root.join("source"));
        let source_game = root.join("source/game");
        import_fabric_install(source_game.clone())(&BTreeMap::from([
            ("minecraft".to_owned(), "1.21.1".to_owned()),
            ("fabric-loader".to_owned(), "0.16.9".to_owned()),
        ]))
        .unwrap();
        crate::commands::write_instance_profile(&source, &source_game, "Pack", "1.21.1", IMPORT_FABRIC, "fabric")
            .unwrap();
        let pack = source_game.join("versions/Pack");
        fs::create_dir_all(pack.join("mods")).unwrap();
        fs::write(pack.join("mods/sodium.jar"), b"mod bytes").unwrap();
        fs::create_dir_all(pack.join("saves/World")).unwrap();
        fs::write(pack.join("saves/World/level.dat"), b"world bytes").unwrap();
        fs::write(pack.join("Pack.jar"), b"old client copy").unwrap();
        fs::write(pack.join(format!("Pack.json.backup-{}", uuid::Uuid::new_v4())), b"{}").unwrap();
        fs::write(pack.join("Pack.json.backup-manual"), b"manual").unwrap();
        let icon_relative = Path::new(PACK_ICON_SUBDIRECTORY).join("icon.png");
        let old_icon = pack.join(&icon_relative);
        fs::create_dir_all(old_icon.parent().unwrap()).unwrap();
        fs::write(&old_icon, PACK_ICON_PNG).unwrap();
        let game_folder = source.snapshot().unwrap().config.game_directory;
        let mut record = instances::build_version_instance("Pack", "Pack", &pack, &game_folder, "fabric", "0.16.9").unwrap();
        record.icon_path = Some(old_icon.to_string_lossy().into_owned());
        let record = instances::register_version_instance(&source, record).unwrap();
        let archive = root.join("Pack backup.zip");
        let (exporter, output) = (source.clone(), archive.to_string_lossy().into_owned());
        block_on(async move {
            tokio::task::spawn_blocking(move || instances::export_zip_inner(&exporter, &record.id, &output)).await
        })
        .unwrap()
        .unwrap();

        // A new PC: an empty game folder, where the original name is free.
        let target = import_fixture(&root.join("target"));
        let target_game = root.join("target/game");
        set_import_install(import_fabric_install(target_game.clone()));
        let first = block_on(import_inner(None, &target, &archive, None, None, false, None)).unwrap();
        assert_eq!(first.instance.version_id, "Pack");
        let folder = target_game.join("versions/Pack");
        assert_eq!(top_level_files(&folder), ["Pack.json", "Pack.json.backup-manual"]);
        let restored_icon = folder.join(&icon_relative);
        assert_eq!(first.instance.icon_path.as_deref().map(Path::new), Some(restored_icon.as_path()));
        assert_eq!(fs::read(restored_icon).unwrap(), PACK_ICON_PNG);
        let profile: Value = serde_json::from_slice(&fs::read(folder.join("Pack.json")).unwrap()).unwrap();
        assert_eq!((profile["id"].as_str(), profile["inheritsFrom"].as_str()), (Some("Pack"), Some("1.21.1")));
        assert!(instances::profile_is_owned(&target.snapshot().unwrap(), &folder.join("Pack.json")));
        assert_eq!(fs::read(folder.join("mods/sodium.jar")).unwrap(), b"mod bytes");
        assert_eq!(fs::read(folder.join("saves/World/level.dat")).unwrap(), b"world bytes");
        // The loader folder this import installed is hidden behind it.
        assert_eq!(first.instance.derived_from.as_deref(), Some(IMPORT_FABRIC));
        assert_eq!(visible_versions(&target), ["1.21.1", "Pack"]);

        // The same backup again: the name is taken, so it gets its own folder
        // without the old profile beside the new one.
        set_import_install(import_fabric_install(target_game.clone()));
        let second = block_on(import_inner(None, &target, &archive, None, None, false, None)).unwrap();
        assert_eq!(second.instance.version_id, "Pack-2");
        let folder = target_game.join("versions/Pack-2");
        assert_eq!(top_level_files(&folder), ["Pack-2.json", "Pack.json.backup-manual"]);
        assert_eq!(fs::read(folder.join("mods/sodium.jar")).unwrap(), b"mod bytes");
        assert_eq!(second.instance.derived_from, None, "the loader folder was already there");
        assert_eq!(visible_versions(&target), ["1.21.1", "Pack", "Pack-2"]);
        drop((source, target));
        cleanup(&root);
    }

    #[test]
    fn an_imported_pack_hides_only_a_loader_folder_its_own_install_created() {
        let root = test_root();
        let state = import_fixture(&root);
        let game = root.join("game");
        let archive = root.join("pack.mrpack");
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1.0.0", "name": "Fixture Pack",
            "files": [], "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.9" }
        })
        .to_string();
        write_zip_entries(&archive, &[
            ("modrinth.index.json", index.as_bytes()),
            ("overrides/config/pack.txt", b"config"),
        ]);
        set_import_install(import_fabric_install(game.clone()));
        let first = block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
        assert_eq!(first.instance.version_id, "Fixture Pack");
        assert_eq!(first.instance.derived_from.as_deref(), Some(IMPORT_FABRIC));
        assert_eq!(visible_versions(&state), ["1.21.1", "Fixture Pack"], "the new loader folder is hidden");

        // Once the user shows the loader folder it is theirs: a later import
        // that reuses it leaves it visible.
        let parent = state.snapshot().unwrap().instances.into_iter().find(|record| record.version_id == IMPORT_FABRIC).unwrap();
        instances::restore_instance_inner(&state, &parent.id).unwrap();
        set_import_install(import_fabric_install(game.clone()));
        let second = block_on(import_inner(None, &state, &archive, None, None, false, None)).unwrap();
        assert_eq!(second.instance.version_id, "Fixture Pack-2");
        assert_eq!(second.instance.derived_from, None);
        assert_eq!(visible_versions(&state), ["1.21.1", "Fixture Pack", "Fixture Pack-2", IMPORT_FABRIC]);
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_dependencies_record_the_installed_loader_version() {
        let root = instances::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(root.path());
        let deps = BTreeMap::from([("minecraft".into(), "1.7.10".into()), ("forge".into(), "10.13.4.1614".into())]);
        set_import_install(|requested| {
            assert_eq!(requested["forge"], "10.13.4.1614");
            Ok(("1.7.10-Forge10.13.4.1614-1.7.10".into(), "forge".into(), "10.13.4.1614-1.7.10".into()))
        });
        let (_, loader, version) = tokio::runtime::Runtime::new().unwrap()
            .block_on(install_dependencies(&state, None, &deps)).unwrap();
        assert_eq!(loader, "forge");
        assert_eq!(version, "10.13.4.1614-1.7.10");
    }

    #[test]
    fn imports_install_into_named_version_folders_with_verified_profiles() {
        let source = crate::storage::executable_source(include_str!("modpacks.rs"));
        let (_, body) = source.split_once("async fn import_inner(").unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        assert!(!body.contains("instance_root("), "imports no longer use <root>/instances/<uuid>");
        assert!(body.contains("safe_join(&root, \"versions\")"));
        assert!(body.contains("pack_staging_directory("), "staging is outside versions/");
        assert!(body.contains("import_folder_name("));
        assert!(body.contains("write_instance_profile_at("));
        assert!(body.contains("verify_staged_files("), "the inventory is verified before publish");
        assert!(body.find("verify_staged_files(").unwrap() < body.find("publish_stage(&mut owned_stage, &final_dir)").unwrap());
        assert!(body.contains("build_version_instance("));
        assert!(body.contains("register_version_instance("));
        let (_, personal) = source.split_once("async fn import_personal_backup(").unwrap();
        let (personal, _) = personal.split_once("\n}").unwrap();
        assert!(!personal.contains("instance_root("));
        assert!(personal.contains("write_instance_profile_at("));
        assert!(personal.contains("build_version_instance("));
        assert!(personal.contains("register_version_instance("));
    }

    #[test]
    fn u6_import_limits_follow_the_detected_format_not_a_launcher_backup_marker() {
        fn entry(name: &'static str, bytes: &'static [u8]) -> (&'static str, &'static [u8]) {
            (name, bytes)
        }
        let root = instances::StagingDirectory::create(test_root()).unwrap();
        let backup = entry("launcher-backup.json", br#"{"formatVersion":1,"files":[],"instance":{}}"#);
        let mmc: &[u8] = br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#;
        // Every format, each with the personal-backup marker as well. Only
        // the personal backup itself may use the 32 GiB personal limits.
        let formats = [
            ("personal", vec![backup], "personal", ""),
            ("modrinth", vec![backup, entry("modrinth.index.json", b"{}")], "modrinth", ""),
            ("curseforge", vec![backup, entry("manifest.json", br#"{"minecraft":{"version":"1.21.1"},"files":[]}"#)], "curse", ""),
            ("mcbbs-packmeta", vec![backup, entry("mcbbs.packmeta", b"{}")], "mcbbs:mcbbs.packmeta", ""),
            ("mcbbs-addons", vec![backup, entry("manifest.json", br#"{"addons":[{"id":"game","version":"1.21.1"}]}"#)], "mcbbs:manifest.json", ""),
            ("multimc", vec![backup, entry("mmc-pack.json", mmc)], "multimc", ""),
            // A wrapped Prism export from macOS: `.DS_Store` beside the folder.
            ("wrapped", vec![entry(".DS_Store", b"finder"), entry("TechPack/mmc-pack.json", mmc)], "multimc", "TechPack/"),
        ];
        let detected = |markers: &ImportMarkers| {
            let mut found = Vec::new();
            if markers.personal_only { found.push("personal".to_owned()); }
            if markers.modrinth { found.push("modrinth".to_owned()); }
            if markers.curse { found.push("curse".to_owned()); }
            if let Some(entry) = markers.mcbbs_entry { found.push(format!("mcbbs:{entry}")); }
            if markers.multimc_prefix.is_some() { found.push("multimc".to_owned()); }
            found
        };
        for (name, entries, format, prefix) in formats {
            let payloads = (0..5).map(|n| format!("{prefix}payload-{n}.bin")).collect::<Vec<_>>();
            let mut all: Vec<(&str, &[u8])> = entries;
            all.extend(payloads.iter().map(|payload| (payload.as_str(), &b""[..])));

            // Small: detected as exactly this format, inside every limit.
            let small = root.path().join(format!("{name}-small.zip"));
            write_zip_entries(&small, &all);
            let markers = inspect_import_archive(&small, None).unwrap_or_else(|error| panic!("{name}: {error}"));
            assert_eq!(detected(&markers), [format], "{name}");
            if format == "multimc" {
                assert_eq!(markers.multimc_prefix.as_deref(), Some(prefix), "{name}");
            }

            // Five 2 GiB entries: 10 GiB expanded, below the 32 GiB personal
            // ceiling but above the 8 GiB limit for every other format.
            let large = root.path().join(format!("{name}-large.zip"));
            write_zip_entries(&large, &all);
            for payload in &payloads {
                declare_uncompressed_size(&large, payload, 2 * 1024 * 1024 * 1024);
            }
            let result = inspect_import_archive(&large, None);
            if format == "personal" {
                assert!(result.unwrap().personal_only, "{name}");
            } else {
                assert_eq!(result.unwrap_err(), "ZIP 解压大小超过限制", "{name} must be refused before extraction");
            }
        }
    }

    #[test]
    fn u6_multimc_and_prism_packs_stage_flat_and_wrapped_archives_safely() {
        let root = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, _) = shared_export_fixture(root.path());
        let state = Arc::new(state);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();

        // 1. Flat MultiMC ZIP with instance.cfg + .minecraft/ overrides.
        let flat = root.path().join("flat-mmc.zip");
        {
            let mut zip = ZipWriter::new(fs::File::create(&flat).unwrap());
            let opts = SimpleFileOptions::default();
            zip.start_file("mmc-pack.json", opts).unwrap();
            zip.write_all(br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.intermediary","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.10"},{"uid":"net.minecraftforge","version":"52.0.0","disabled":true}]}"#).unwrap();
            zip.start_file("instance.cfg", opts).unwrap();
            zip.write_all(b"InstanceType=OneSix\nname=Prism Survival\n").unwrap();
            zip.start_file(".minecraft/mods/sodium.jar", opts).unwrap();
            zip.write_all(b"mod-bytes").unwrap();
            zip.start_file(".minecraft/config/sodium.json", opts).unwrap();
            zip.write_all(b"{}").unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(find_multimc_prefix(&flat).unwrap().as_deref(), Some(""));
        let stage1 = root.path().join("stage1");
        fs::create_dir_all(&stage1).unwrap();
        let staged = rt.block_on(multimc_into(&state, &flat, &stage1, "")).unwrap();
        assert_eq!(staged.index.name, "Prism Survival");
        assert_eq!(staged.index.dependencies.get("minecraft").map(String::as_str), Some("1.21.1"));
        assert_eq!(staged.index.dependencies.get("fabric-loader").map(String::as_str), Some("0.16.10"));
        assert!(!staged.index.dependencies.contains_key("forge"));
        assert_eq!(fs::read(stage1.join("mods/sodium.jar")).unwrap(), b"mod-bytes");
        assert_eq!(fs::read(stage1.join("config/sodium.json")).unwrap(), b"{}");

        // 2. Single-folder wrapped Prism ZIP using `minecraft/` and NeoForge.
        // Real archivers add explicit directory entries; macOS also adds
        // `__MACOSX/`, which must not defeat the wrapper detection.
        let wrapped = root.path().join("wrapped-prism.zip");
        {
            let mut zip = ZipWriter::new(fs::File::create(&wrapped).unwrap());
            let opts = SimpleFileOptions::default();
            zip.add_directory("TechPack/", opts).unwrap();
            zip.add_directory("__MACOSX/", opts).unwrap();
            zip.add_directory("__MACOSX/TechPack/", opts).unwrap();
            zip.start_file("__MACOSX/TechPack/._mmc-pack.json", opts).unwrap();
            zip.write_all(b"macos metadata").unwrap();
            zip.start_file("TechPack/mmc-pack.json", opts).unwrap();
            zip.write_all(br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.neoforged","version":"21.1.77"}]}"#).unwrap();
            zip.start_file("TechPack/minecraft/options.txt", opts).unwrap();
            zip.write_all(b"fov:0.5\n").unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(find_multimc_prefix(&wrapped).unwrap().as_deref(), Some("TechPack/"));
        let stage2 = root.path().join("stage2");
        fs::create_dir_all(&stage2).unwrap();
        let staged2 = rt.block_on(multimc_into(&state, &wrapped, &stage2, "TechPack/")).unwrap();
        assert_eq!(staged2.index.name, "TechPack");
        assert_eq!(staged2.index.dependencies.get("neoforge").map(String::as_str), Some("21.1.77"));
        assert_eq!(fs::read(stage2.join("options.txt")).unwrap(), b"fov:0.5\n");

        // 3. Traversal entry in MultiMC ZIP is rejected by inspect_zip_limits_controlled.
        let evil = root.path().join("evil-mmc.zip");
        {
            let mut zip = ZipWriter::new(fs::File::create(&evil).unwrap());
            let opts = SimpleFileOptions::default();
            zip.start_file("mmc-pack.json", opts).unwrap();
            zip.write_all(br#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#).unwrap();
            zip.start_file(".minecraft/../../escape.txt", opts).unwrap();
            zip.write_all(b"nope").unwrap();
            zip.finish().unwrap();
        }
        let stage3 = root.path().join("stage3");
        fs::create_dir_all(&stage3).unwrap();
        assert!(rt.block_on(multimc_into(&state, &evil, &stage3, "")).is_err());
    }

    #[test]
    fn u6_mcbbs_packs_stage_packmeta_and_addons_manifest_safely() {
        let root = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, _) = shared_export_fixture(root.path());
        let state = Arc::new(state);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();

        // 1. Standard mcbbs.packmeta with overrides and optifine warning.
        let packmeta = root.path().join("mcbbs-pack.zip");
        {
            let mut zip = ZipWriter::new(fs::File::create(&packmeta).unwrap());
            let opts = SimpleFileOptions::default();
            zip.start_file("mcbbs.packmeta", opts).unwrap();
            zip.write_all(br#"{"manifestType":"minecraftModpack","manifestVersion":2,"name":"Sky Island","version":"1.2.0","addons":[{"id":"game","version":"1.20.1"},{"id":"forge","version":"47.2.0"},{"id":"optifine","version":"HD_U_I6"}]}"#).unwrap();
            zip.start_file("overrides/mods/create.jar", opts).unwrap();
            zip.write_all(b"create-mod").unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(has_mcbbs_manifest(&packmeta).unwrap(), Some("mcbbs.packmeta"));
        let stage1 = root.path().join("mcbbs-stage1");
        fs::create_dir_all(&stage1).unwrap();
        let staged = rt.block_on(mcbbs_into(&state, &packmeta, &stage1, "mcbbs.packmeta", None, false)).unwrap();
        assert_eq!(staged.index.name, "Sky Island");
        assert_eq!(staged.index.version_id, "1.2.0");
        assert_eq!(staged.index.dependencies.get("minecraft").map(String::as_str), Some("1.20.1"));
        assert_eq!(staged.index.dependencies.get("forge").map(String::as_str), Some("47.2.0"));
        assert!(staged.warnings.iter().any(|w| w.contains("OptiFine")));
        assert_eq!(fs::read(stage1.join("mods/create.jar")).unwrap(), b"create-mod");

        // 2. MCBBS-style manifest.json (addons array, no mcbbs.packmeta).
        let alt = root.path().join("mcbbs-alt.zip");
        {
            let mut zip = ZipWriter::new(fs::File::create(&alt).unwrap());
            let opts = SimpleFileOptions::default();
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(br#"{"manifestVersion":2,"name":"Quilt Pack","addons":[{"id":"game","version":"1.20.4"},{"id":"quilt","version":"0.25.0"}]}"#).unwrap();
            zip.start_file("overrides/config/pack.toml", opts).unwrap();
            zip.write_all(b"ok = true\n").unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(has_mcbbs_manifest(&alt).unwrap(), Some("manifest.json"));
        let stage2 = root.path().join("mcbbs-stage2");
        fs::create_dir_all(&stage2).unwrap();
        let staged2 = rt.block_on(mcbbs_into(&state, &alt, &stage2, "manifest.json", None, false)).unwrap();
        assert_eq!(staged2.index.name, "Quilt Pack");
        assert_eq!(staged2.index.dependencies.get("quilt-loader").map(String::as_str), Some("0.25.0"));
        assert_eq!(fs::read(stage2.join("config/pack.toml")).unwrap(), b"ok = true\n");

        // 3. Conflicting loaders or missing game version are rejected.
        let bad_manifest = McbbsManifest {
            manifest_type: "minecraftModpack".into(),
            manifest_version: 2,
            name: "Bad".into(),
            version: "1.0".into(),
            addons: vec![
                McbbsAddon { id: "game".into(), version: "1.20.1".into() },
                McbbsAddon { id: "fabric".into(), version: "0.15.0".into() },
                McbbsAddon { id: "forge".into(), version: "47.2.0".into() },
            ],
            files: Vec::new(),
        };
        assert!(mcbbs_dependencies(&bad_manifest).is_err());
    }

    fn shared_export_fixture(root: &Path) -> (LauncherState, Instance) {
        let profile = root.join("profile");
        let game = root.join("game");
        fs::create_dir(&profile).unwrap();
        fs::create_dir(&game).unwrap();
        for (name, content) in [
            (
                ".launcher-pack.json",
                r#"{"dependencies":{"minecraft":"1.21.1"}}"#,
            ),
            ("config/ordinary.toml", "volume=20"),
            ("config/account-token.json", "inert test fixture"),
            ("saves/Example/level.dat", "test save"),
        ] {
            let path = game.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        let instance = Instance {
            id: "shared-test".into(),
            name: "Shared test".into(),
            version_id: "1.21.1".into(),
            game_directory: game.to_string_lossy().into_owned(),
            ..Instance::default()
        };
        let state = LauncherState::test_fixture(
            profile,
            crate::models::Persisted {
                config: crate::models::Config {
                    game_directory: root.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                instances: vec![instance.clone()],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        (state, instance)
    }

    #[test]
    fn shared_export_rejects_an_oversized_index_before_publication() {
        let fixture = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, instance) = shared_export_fixture(fixture.path());
        let state = Arc::new(state);
        let root = Path::new(&instance.game_directory);
        let output = fixture.path().join("shared.mrpack");
        let options = SharedExportOptions::default();
        let plan = block_on(build_shared_export_plan(&state, &instance, root, options)).unwrap();
        let error = block_on(export_confirmed_shared_pack(
            &state, &instance, &output, Some("a".repeat(MAX_METADATA)), options, &plan.preview.fingerprint,
        )).err().expect("an index larger than 16 MiB cannot be imported");
        assert!(!output.exists());
        let error = crate::errors::expected(error);
        assert_eq!(error.code, "instance.exportSizeLimit");
        assert_eq!(error.params["limit"], "16 MiB");
        assert_eq!(error.params["size"], 17);
    }

    #[test]
    fn shared_export_reports_the_archive_limit_and_rounded_size() {
        let cap = 2 * 1024 * 1024 * 1024;
        check_export_size(cap, MAX_ARCHIVE_BYTES).unwrap();
        let error = crate::errors::expected(check_export_size(cap + 1, MAX_ARCHIVE_BYTES).unwrap_err());
        assert_eq!(error.code, "instance.exportSizeLimit");
        assert_eq!(error.params["limit"], "2 GiB");
        assert_eq!(error.params["size"], 2049);
    }

    #[test]
    fn shared_export_checks_the_finished_archive_before_publication() {
        let fixture = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, instance) = shared_export_fixture(fixture.path());
        let state = Arc::new(state);
        let root = Path::new(&instance.game_directory);
        fs::write(root.join("saves/Example/level.dat"), vec![0; 4 * 1024 * 1024]).unwrap();
        let output = fixture.path().join("shared.mrpack");
        let options = SharedExportOptions { include_saves: true, ..Default::default() };
        let plan = block_on(build_shared_export_plan(&state, &instance, root, options)).unwrap();
        let error = block_on(export_confirmed_shared_pack(
            &state, &instance, &output, None, options, &plan.preview.fingerprint,
        )).err().expect("the importer's compression ratio limit must apply");
        assert!(error.contains("压缩比例"), "{error}");
        assert!(!output.exists());
        assert!(top_level_files(fixture.path()).is_empty());
    }

    #[test]
    fn shared_export_cancelled_during_final_inventory_does_not_publish() {
        let fixture = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, instance) = shared_export_fixture(fixture.path());
        let state = Arc::new(state);
        let root = crate::processes::canonical_game_directory(Path::new(&instance.game_directory)).unwrap();
        let output = fixture.path().join("shared.mrpack");
        let options = SharedExportOptions { include_saves: true, ..Default::default() };
        let plan = block_on(build_shared_export_plan(&state, &instance, &root, options)).unwrap();
        let task = state.control.begin("export", &instance.id, "export").unwrap();
        let entry = root.join("saves/Example/level.dat");
        let cancel = state.clone();
        pack_update::hook(&entry, "entry", || {});
        pack_update::hook(&entry, "entry", move || cancel.control.cancel(&task));
        let result = block_on(export_confirmed_shared_pack(
            &state, &instance, &output, None, options, &plan.preview.fingerprint,
        ));
        assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
        assert!(!output.exists());
        assert!(top_level_files(fixture.path()).is_empty());
    }

    #[test]
    fn a3_shared_pack_omits_scratch_from_preview_fingerprint_and_archive() {
        let fixture = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, instance) = shared_export_fixture(fixture.path());
        let state = Arc::new(state);
        let root = Path::new(&instance.game_directory);
        let scratch = root.join(".launcher-temp/run-c6792868-d4ed-42d8-a6fc-4251c8726903");
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("launcher.args"), b"runtime before approval").unwrap();
        fs::create_dir_all(root.join("config/.launcher-temp")).unwrap();
        fs::write(root.join("config/.launcher-temp/preserved.toml"), b"volume=10").unwrap();
        let output = fixture.path().join("scoped.mrpack");
        let options = SharedExportOptions {
            include_configs: true,
            ..Default::default()
        };

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let approved = build_shared_export_plan(&state, &instance, root, options)
                    .await
                    .unwrap()
                    .preview;
                assert!(approved
                    .excluded_files
                    .iter()
                    .all(|file| !file.path.starts_with(".launcher-temp/")));
                assert_eq!(
                    approved.bundled_files,
                    [
                        "modrinth.index.json",
                        "overrides/config/.launcher-temp/preserved.toml",
                        "overrides/config/ordinary.toml",
                    ]
                );
                fs::write(scratch.join("launcher.args"), b"runtime after approval").unwrap();
                let result = export_confirmed_shared_pack(
                    &state,
                    &instance,
                    &output,
                    None,
                    options,
                    &approved.fingerprint,
                )
                .await
                .unwrap();
                assert_eq!(result.override_files, 2);
                let mut zip = ZipArchive::new(fs::File::open(output).unwrap()).unwrap();
                let mut entries = (0..zip.len())
                    .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
                    .collect::<Vec<_>>();
                entries.sort_unstable();
                assert_eq!(entries, approved.bundled_files);
            });
    }

    #[test]
    fn pending_operations_refuse_shared_export_before_inventory() {
        let fixture = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, instance) = shared_export_fixture(fixture.path());
        let folder = state.data_dir.join("instance-backups").join(&instance.id);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("restore-in-progress.json"), b"unfinished").unwrap();
        let result = tokio::runtime::Runtime::new().unwrap().block_on(build_shared_export_plan(
            &state, &instance, Path::new(&instance.game_directory), SharedExportOptions::default(),
        ));
        assert_eq!(result.err().as_deref(), Some(crate::errors::RESTORE_PENDING));
    }

    #[test]
    fn a4_same_root_blocks_shared_export_before_any_archive_is_created() {
        let fixture = crate::storage::SameRootFixture::new();
        fs::write(
            fixture.game.join(".launcher-pack.json"),
            r#"{"dependencies":{"minecraft":"1.21.1"}}"#,
        )
        .unwrap();
        let output_parent = fixture.root().join("export");
        let output = output_parent.join("shared.mrpack");
        let options = SharedExportOptions::default();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let approved = build_shared_export_plan(
                    &fixture.state,
                    &fixture.instance,
                    &fixture.game,
                    options,
                )
                .await
                .unwrap();
                fixture.mark_running();
                let error = export_confirmed_shared_pack(
                    &Arc::new(fixture.state),
                    &fixture.instance,
                    &output,
                    None,
                    options,
                    &approved.preview.fingerprint,
                )
                .await
                .err()
                .expect("the same game directory must block export");
                assert_eq!(crate::errors::expected(error).code, "instance.running");
                assert!(!output_parent.exists(), "no final or temporary archive");
            });
    }

    #[test]
    fn h11_shared_export_plan_lists_actual_default_and_opt_in_files() {
        let fixture = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, instance) = shared_export_fixture(fixture.path());
        let root = Path::new(&instance.game_directory);
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let plan =
                build_shared_export_plan(&state, &instance, root, SharedExportOptions::default())
                    .await
                    .unwrap();
            assert_eq!(plan.preview.bundled_files, ["modrinth.index.json"]);
            assert!(plan.preview.download_references.is_empty());
            assert_eq!(
                plan.preview
                    .excluded_files
                    .iter()
                    .map(|file| (file.path.as_str(), file.reason))
                    .collect::<Vec<_>>(),
                [
                    (".launcher-pack.json", "notSelected"),
                    ("config/account-token.json", "credentialName"),
                    ("config/ordinary.toml", "notSelected"),
                    ("saves/Example/level.dat", "notSelected"),
                ]
            );

            let with_configs = build_shared_export_plan(
                &state,
                &instance,
                root,
                SharedExportOptions {
                    include_configs: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
            assert_eq!(
                with_configs.preview.bundled_files,
                ["modrinth.index.json", "overrides/config/ordinary.toml"]
            );
            assert!(with_configs
                .preview
                .excluded_files
                .iter()
                .any(|file| file.path == "config/account-token.json"
                    && file.reason == "credentialName"));
            assert_ne!(with_configs.preview.fingerprint, plan.preview.fingerprint);
        });
    }

    #[test]
    fn h11_shared_export_rejects_stale_fingerprint_then_writes_reconfirmed_content() {
        let fixture = instances::StagingDirectory::create(test_root()).unwrap();
        let (state, instance) = shared_export_fixture(fixture.path());
        let state = Arc::new(state);
        let root = Path::new(&instance.game_directory);
        let output = fixture.path().canonicalize().unwrap().join("shared.mrpack");
        let options = SharedExportOptions {
            include_configs: true,
            ..Default::default()
        };
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let approved = build_shared_export_plan(&state, &instance, root, options)
                .await
                .unwrap()
                .preview;
            // The file contents change without any change in path or length.
            fs::write(root.join("config/ordinary.toml"), "volume=21").unwrap();
            let failure = export_confirmed_shared_pack(
                &state,
                &instance,
                &output,
                None,
                options,
                &approved.fingerprint,
            )
            .await
            .err()
            .expect("a stale confirmation must reject the export");
            assert_eq!(failure, "instance.exportPreviewChanged");
            assert!(!output.exists());
            assert!(fs::read_dir(fixture.path()).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".mrpack-export-")
            }));

            let refreshed = build_shared_export_plan(&state, &instance, root, options)
                .await
                .unwrap()
                .preview;
            assert_ne!(refreshed.fingerprint, approved.fingerprint);
            let result = export_confirmed_shared_pack(
                &state,
                &instance,
                &output,
                None,
                options,
                &refreshed.fingerprint,
            )
            .await
            .unwrap();
            assert_eq!(result.download_files, 0);
            assert_eq!(result.override_files, 1);
            let mut zip = ZipArchive::new(fs::File::open(output).unwrap()).unwrap();
            assert_eq!(zip.len(), 2);
            let mut index = String::new();
            zip.by_name("modrinth.index.json")
                .unwrap()
                .read_to_string(&mut index)
                .unwrap();
            let index: Value = serde_json::from_str(&index).unwrap();
            assert_eq!(index["dependencies"]["minecraft"], "1.21.1");
            let mut contents = String::new();
            zip.by_name("overrides/config/ordinary.toml")
                .unwrap()
                .read_to_string(&mut contents)
                .unwrap();
            assert_eq!(contents, "volume=21");
        });
    }

    #[test]
    fn portable_exports_use_the_current_loader_and_keep_the_update_baseline() {
        let owned = instances::StagingDirectory::create(test_root()).unwrap();
        let root = owned.path();
        let state = import_fixture(root);
        let game = root.join("game");
        let folder = game.join("versions/Pack");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(game.join("versions/1.21.1")).unwrap();
        fs::write(game.join("versions/1.21.1/1.21.1.json"), r#"{"id":"1.21.1"}"#).unwrap();
        fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1",
            "launcherMetadata":{"loader":"fabric","loaderVersion":"0.16.10"}}"#).unwrap();
        let baseline = r#"{"formatVersion":2,"dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.9"}}"#;
        let lock = folder.join(".launcher-pack.json");
        fs::write(&lock, baseline).unwrap();
        let record = instances::build_version_instance(
            "Pack", "Pack", &folder, game.to_str().unwrap(), "fabric", "0.16.10",
        ).unwrap();
        let instance = instances::register_version_instance(&state, record).unwrap();
        let personal = root.join("Pack.zip");
        let shared = root.join("Pack.mrpack");
        block_on(async {
            let exporter = state.clone();
            let id = instance.id.clone();
            let path = personal.to_string_lossy().into_owned();
            tokio::task::spawn_blocking(move || instances::export_zip_inner(&exporter, &id, &path))
                .await.unwrap().unwrap();
            let options = SharedExportOptions::default();
            let plan = build_shared_export_plan(&state, &instance, &folder, options).await.unwrap();
            export_confirmed_shared_pack(&state, &instance, &shared, None, options, &plan.preview.fingerprint)
                .await.unwrap();
        });
        for (archive, name) in [(personal, "launcher-backup.json"), (shared, "modrinth.index.json")] {
            let manifest: Value = zip_json(&archive, name).unwrap();
            assert_eq!(manifest["dependencies"], json!({"minecraft":"1.21.1","fabric-loader":"0.16.10"}), "{name}");
        }
        assert_eq!(fs::read_to_string(lock).unwrap(), baseline);
    }

    #[test]
    fn portable_export_can_use_live_libraries_when_the_lock_is_damaged() {
        let owned = instances::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(owned.path());
        let game = owned.path().join("other-game");
        let folder = game.join("versions/Pack");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(game.join("versions/1.21.1")).unwrap();
        fs::write(game.join("versions/1.21.1/1.21.1.json"), r#"{"id":"1.21.1"}"#).unwrap();
        fs::write(folder.join(".launcher-pack.json"), "{").unwrap();
        fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1",
            "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#).unwrap();
        let instance = instances::build_version_instance(
            "Pack", "Pack", &folder, game.to_str().unwrap(), "fabric", "",
        ).unwrap();
        let deps = instance_dependencies(&state, &instance).unwrap();
        assert_eq!(deps["fabric-loader"], "0.16.10");
        fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1"}"#).unwrap();
        assert!(instance_dependencies(&state, &instance).is_err(), "unknown loader build");
        fs::write(folder.join("Pack.json"), r#"{"id":"Pack","inheritsFrom":"1.21.1",
            "launcherMetadata":{"loader":"optifine","loaderVersion":"HD_U_J1"}}"#).unwrap();
        let deps = instance_dependencies(&state, &instance).unwrap();
        assert_eq!(deps, BTreeMap::from([("minecraft".to_owned(), "1.21.1".to_owned())]), "no format names OptiFine");
    }

    #[test]
    fn jar_children_use_the_merged_parent_for_resources_and_export() {
        let owned = instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let state = import_fixture(owned.path());
        let game = owned.path().join("game");
        let folder = game.join("versions/Pack");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(game.join("versions/Base")).unwrap();
        fs::write(game.join("versions/Base/Base.json"), json!({
            "id": "Base", "clientVersion": "1.20.4", "mainClass": "loader.Main",
            "arguments": {"game": ["--username", "${auth_player_name}"]},
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.9"}]
        }).to_string()).unwrap();
        fs::write(folder.join("Pack.json"), r#"{"id":"Pack","jar":"Base","libraries":[]}"#).unwrap();
        let instance = instances::build_version_instance(
            "Pack", "Pack", &folder, game.to_str().unwrap(), "vanilla", "",
        ).unwrap();
        assert_eq!(crate::resources::minecraft_context(&game, "Pack").unwrap(), ("1.20.4".into(), Some("fabric".into())));
        assert_eq!(instance_dependencies(&state, &instance).unwrap(), BTreeMap::from([
            ("minecraft".into(), "1.20.4".into()), ("fabric-loader".into(), "0.16.9".into()),
        ]));
    }

    #[test]
    fn a_complete_version_exports_the_minecraft_and_loader_versions_it_contains() {
        for (loader, key, version, arguments, libraries) in [
            ("fabric", "fabric-loader", "0.15.11", json!([]), json!([{"name":"net.fabricmc:fabric-loader:0.15.11"}])),
            ("fabric", "fabric-loader", "0.16.9", json!([]), json!([
                {"name":"net.fabricmc:fabric-loader:0.15.11"},
                {"name":"net.fabricmc:fabric-loader:0.17.0", "rules":[{"action":"allow", "os":{"name":"linux"}}]},
                {"name":"net.fabricmc:fabric-loader:0.16.9"}
            ])),
            ("forge", "forge", "43.5.2", json!(["--fml.forgeVersion", "43.5.2"]), json!([{"name":"net.minecraftforge:fmlloader:1.20.4-43.5.2"}])),
            ("neoforge", "neoforge", "20.4.80", json!(["--fml.neoForgeVersion", "20.4.80"]), json!([{"name":"net.neoforged:bus:8.0.5"}])),
        ] {
            let owned = instances::StagingDirectory::create(test_root()).unwrap();
            let state = import_fixture(owned.path());
            let game = owned.path().join("game");
            let folder = game.join("versions/My Pack");
            fs::create_dir_all(&folder).unwrap();
            let mut game_arguments = vec![json!("--username"), json!("${auth_player_name}")];
            game_arguments.extend(arguments.as_array().unwrap().iter().cloned());
            fs::write(folder.join("My Pack.json"), json!({
                "id": "My Pack", "clientVersion": "1.20.4", "mainClass": "loader.Main",
                "arguments": { "game": game_arguments }, "libraries": libraries,
            }).to_string()).unwrap();
            let expected = BTreeMap::from([
                ("minecraft".to_owned(), "1.20.4".to_owned()), (key.to_owned(), version.to_owned()),
            ]);
            instances::sync_version_instances(&state).unwrap();
            let registered = || state.snapshot().unwrap().instances.into_iter()
                .find(|instance| instance.version_id == "My Pack").unwrap();
            let instance = registered();
            assert_eq!((instance.loader.as_str(), instance.loader_version.as_str()), (loader, version));
            assert_eq!(instance_dependencies(&state, &instance).unwrap(), expected, "{loader}");

            // A record from before the version was known catches up.
            state.update(|data| {
                for instance in &mut data.instances {
                    instance.loader_version.clear();
                }
                Ok(())
            }).unwrap();
            instances::sync_version_instances(&state).unwrap();
            assert_eq!(registered().loader_version, version, "{loader}");
        }
    }

    #[test]
    fn local_v1_pack_lock_remains_readable() {
        let root = test_root();
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        let owned = instances::StagingDirectory::create(root).unwrap();
        let (state, instance) = shared_export_fixture(owned.path());
        fs::write(
            Path::new(&instance.game_directory).join(".launcher-pack.json"),
            r#"{"formatVersion":1,"name":"Legacy pack","dependencies":{"minecraft":"1.21.1","fabric-loader":"0.16.10"}}"#,
        )
        .unwrap();
        assert_eq!(
            instance_dependencies(&state, &instance).unwrap(),
            BTreeMap::from([
                ("minecraft".into(), "1.21.1".into()),
                ("fabric-loader".into(), "0.16.10".into()),
            ]),
        );
    }

    #[test]
    fn import_lock_v2_records_verified_files_final_overrides_and_online_provenance() {
        tauri::async_runtime::block_on(async {
            let root = test_root();
            fs::create_dir_all(root.parent().unwrap()).unwrap();
            let owned = instances::StagingDirectory::create(root).unwrap();
            let root = owned.path();
            let (state, _) = shared_export_fixture(root);
            let state = Arc::new(state);
            let cache = state.data_dir.join("pack-cache");
            fs::create_dir(&cache).unwrap();
            let mut entries = Vec::new();
            for (path, client, contents) in [
                ("mods/required.jar", "required", &b"required bytes"[..]),
                ("mods/optional.jar", "optional", &b"optional bytes"[..]),
                ("mods/unsupported.jar", "unsupported", &b"server-only bytes"[..]),
                ("config/replaced.toml", "required", &b"remote config"[..]),
            ] {
                let sha1 = format!("{:x}", Sha1::digest(contents));
                let sha512 = format!("{:x}", Sha512::digest(contents));
                if client != "unsupported" {
                    fs::write(cache.join(format!("{sha512}.bin")), contents).unwrap();
                }
                entries.push(json!({"path": path, "hashes": {"sha1": sha1, "sha512": sha512},
                    "downloads": [], "fileSize": contents.len(), "env": {"client": client}}));
            }
            let archive = root.join("test.mrpack");
            let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
            let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file("modrinth.index.json", options).unwrap();
            zip.write_all(&serde_json::to_vec(&json!({"formatVersion": 1, "game": "minecraft",
                "versionId": "local-index-version", "name": "Fixture pack", "files": entries,
                "dependencies": {"minecraft": "1.21.1"}})).unwrap()).unwrap();
            for (path, bytes) in [
                ("overrides/config/replaced.toml", &b"shared config"[..]),
                ("client-overrides/config/replaced.toml", &b"client config"[..]),
                ("overrides/config/shared.toml", &b"shared only"[..]),
            ] {
                zip.start_file(path, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.finish().unwrap();
            let origin = PackOrigin::Modrinth {
                project_id: "test-project".into(),
                version_id: "test-version".into(),
                version_number: "2.0.0".into(),
            };
            for (include_optional, origin) in [(false, Some(&origin)), (true, None)] {
                let stage = root.join(if include_optional { "local" } else { "online" });
                fs::create_dir(&stage).unwrap();
                let staged = mrpack_into(&state, &archive, &stage, include_optional).await.unwrap();
                let inventory = instances::collect_files_controlled(&stage, None).unwrap();
                write_import_lock(&stage, &staged, origin, &inventory, include_optional).unwrap();
                let lock: Value = serde_json::from_slice(&fs::read(stage.join(".launcher-pack.json")).unwrap()).unwrap();
                assert_eq!(lock["formatVersion"], 2);
                assert_eq!(lock["name"], "Fixture pack");
                assert_eq!(lock["dependencies"], json!({"minecraft": "1.21.1"}));
                if origin.is_some() {
                    assert_eq!(lock["source"], json!({"kind": "modrinth", "projectId": "test-project",
                        "versionId": "test-version", "versionNumber": "2.0.0"}));
                } else {
                    assert!(lock.get("source").is_none());
                }
                let mut expected = Vec::new();
                for &i in if include_optional { &[1usize, 0][..] } else { &[0usize][..] } {
                    let entry = &entries[i];
                    expected.push(json!({"path": entry["path"], "sha1": entry["hashes"]["sha1"],
                        "sha512": entry["hashes"]["sha512"], "size": entry["fileSize"]}));
                }
                assert_eq!(lock["files"], json!(expected));
                let mut overrides = lock["overrides"].as_array().unwrap().clone();
                overrides.sort_by(|a,b| a["relative"].as_str().cmp(&b["relative"].as_str()));
                assert_eq!(overrides, vec![
                    json!({"relative": "config/replaced.toml", "sha256": format!("{:x}", sha2::Sha256::digest(b"client config")), "size": 13}),
                    json!({"relative": "config/shared.toml", "sha256": format!("{:x}", sha2::Sha256::digest(b"shared only")), "size": 11}),
                ]);
            }
        });
    }

    #[test]
    fn c1_lock_keeps_only_downloads_whose_staged_bytes_still_match() {
        let root = test_root();
        fs::create_dir_all(root.join("mods")).unwrap();
        fs::create_dir_all(root.join("config")).unwrap();
        let write = |relative: &str, bytes: &[u8]| fs::write(root.join(relative), bytes).unwrap();
        write("mods/kept.jar", b"kept bytes");
        // Same name and size as a receipt, different bytes: for example an override
        // written through another spelling of the path, or a later change in the stage.
        write("mods/changed.jar", b"changed bytes");
        // Same name, different size.
        write("mods/resized.jar", b"resized");
        // Matching bytes, but an override layer wrote this path.
        write("config/same.toml", b"same bytes");
        // Matching bytes under a name shaped like an 8.3 alias.
        write("mods/ABCDEF~1.JAR", b"short name");
        let receipt = |path: &str, bytes: &[u8]| LockedPackFile {
            path: path.into(),
            sha1: format!("{:x}", Sha1::digest(bytes)),
            sha512: format!("{:x}", Sha512::digest(bytes)),
            size: bytes.len() as u64,
            project_id: None,
            file_id: None,
            sha256: format!("{:x}", sha2::Sha256::digest(bytes)),
        };
        let staged = StagedPack {
            index: PackIndex {
                format_version: 1,
                game: "minecraft".into(),
                version_id: "fixture".into(),
                name: "Fixture".into(),
                summary: None,
                files: Vec::new(),
                dependencies: BTreeMap::from([("minecraft".into(), "1.21.1".into())]),
            },
            downloaded: 2,
            skipped: 0,
            warnings: Vec::new(),
            files: vec![
                receipt("mods/kept.jar", b"kept bytes"),
                receipt("mods/changed.jar", b"CHANGED BYTES"),
                receipt("mods/resized.jar", b"resized and longer"),
                receipt("config/same.toml", b"same bytes"),
                receipt("mods/ABCDEF~1.JAR", b"short name"),
            ],
            override_paths: HashSet::from(["config/same.toml".to_string()]),
        };
        let inventory = instances::collect_files_controlled(&root, None).unwrap();
        write_import_lock(&root, &staged, None, &inventory, false).unwrap();
        let lock: Value =
            serde_json::from_slice(&fs::read(root.join(".launcher-pack.json")).unwrap()).unwrap();
        cleanup(&root);
        let files: Vec<_> = lock["files"].as_array().unwrap().iter().map(|f| f["path"].clone()).collect();
        assert_eq!(files, vec![json!("mods/kept.jar")]);
        assert!(lock["files"][0].get("sha256").is_none(), "the lock format is unchanged");
        let mut overrides = lock["overrides"].as_array().unwrap().clone();
        overrides.sort_by(|a, b| a["relative"].as_str().cmp(&b["relative"].as_str()));
        let entry = |relative: &str, bytes: &[u8]| {
            json!({"relative": relative, "size": bytes.len(),
                "sha256": format!("{:x}", sha2::Sha256::digest(bytes))})
        };
        assert_eq!(
            overrides,
            vec![
                entry("config/same.toml", b"same bytes"),
                entry("mods/ABCDEF~1.JAR", b"short name"),
                entry("mods/changed.jar", b"changed bytes"),
                entry("mods/resized.jar", b"resized"),
            ]
        );
    }

    #[test]
    fn c1_short_name_shapes() {
        for path in ["mods/ABCDEF~1.JAR", "PROGRA~2/x.jar", "a~10", "mods/x~1y.jar"] {
            assert!(short_name_shaped(path), "{path}");
        }
        for path in ["mods/a~b.jar", "mods/name~.jar", "mods/plain-1.jar", "~"] {
            assert!(!short_name_shaped(path), "{path}");
        }
    }

    #[test]
    fn c2_imports_refuse_before_staging_while_a_game_from_the_root_runs() {
        let source = crate::storage::executable_source(include_str!("modpacks.rs"));
        let body = |name: &str| {
            let (_, rest) = source.split_once(name).unwrap();
            rest.split_once("\n}").unwrap().0.to_owned()
        };
        let import = body("async fn import_inner(");
        let guard = import.find("crate::minecraft::require_install_root_stopped(state, &state.snapshot()?.config)?;").unwrap();
        assert!(guard < import.find("inspect_import_archive(").unwrap());
        assert!(guard < import.find("pack_staging_directory(&root)?").unwrap());
        // The shared inspection applies the ZIP limits before detection decides
        // which import branch (and which budget) the archive belongs to.
        let inspect = body("fn inspect_import_archive(");
        assert!(inspect.contains("inspect_zip_limits_controlled("));
        // The guarded command takes the operation lock, then runs the shared
        // body; a retried install reaches the same body behind the lock.
        let online = body("async fn run_modrinth_modpack_command<");
        assert!(online.contains(".once(request_id, async {"), "the command is guarded by the request ledger");
        assert!(online.find("state.operation.lock().await").unwrap() < online.find("install.await").unwrap());
        assert!(online.contains("result.map_err(crate::errors::expected)"), "the code reaches the UI");
        let command = body("pub async fn install_modrinth_modpack(");
        assert!(command.contains("install_modrinth_modpack_body("));
        assert!(command.contains("run_modrinth_modpack_command("));
        let queued = body("pub(crate) async fn run_queued_modpack(");
        assert!(queued.find(".run_queued(&state.operation, &task,").unwrap() < queued.find("install_modrinth_modpack_body(").unwrap());
        // Both paths clear the retry of a failure that kept files, and a failed
        // retry reaches the log as a failed loader retry does.
        let forget_online = "forget_retry_when_kept(state, &task, &result);";
        let forget = "forget_retry_when_kept(&state, &task, &result);";
        assert!(online.find("install.await").unwrap() < online.find(forget_online).unwrap());
        assert!(online.find(forget_online).unwrap() < online.find(".finish_with_result(&task,").unwrap());
        assert!(queued.find("install_modrinth_modpack_body(").unwrap() < queued.find(forget).unwrap());
        let logged = queued.find("if let Some(Err(error)) = result {").unwrap();
        assert!(queued[logged..].contains("crate::minecraft::log(&app, &state, \"error\", error);"));
        let shared = body("async fn install_modrinth_modpack_body(");
        let guard = shared.find("crate::minecraft::require_install_root_stopped(&state, &state.snapshot()?.config)?;").unwrap();
        // The journal's ids are checked before the guard and before any URL uses them.
        let ids = [shared.find("identifier(project_id)?;").unwrap(), shared.find("identifier(modpack_version_id)?;").unwrap()];
        assert!(ids.iter().all(|&index| index < guard && index < shared.find("format!(\"{API}/").unwrap()));
        assert!(guard < shared.find("fetch_verified(").unwrap());
        let loaders = crate::storage::executable_source(include_str!("loaders.rs"));
        let (_, loader) = loaders.split_once("pub async fn install_loader(").unwrap();
        let (loader, _) = loader.split_once("\n}").unwrap();
        assert!(loader.contains("request_ledger"), "the loader command is guarded");
        assert!(loader.contains("result.map_err(crate::errors::expected)"), "the code reaches the UI");
    }

    #[test]
    fn c1_online_install_sweeps_guards_and_verifies_the_staged_copy() {
        let source = crate::storage::executable_source(include_str!("modpacks.rs"));
        let (_, body) = source.split_once("async fn install_modrinth_modpack_body(").unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let sweep = body.find("sweep_pack_downloads(&directory,").unwrap();
        let guard = body.find("let _downloaded = RemoveOnDrop(archive.clone());").unwrap();
        let fetch = body.find("fetch_verified(").unwrap();
        let import = body.find("import_inner(").unwrap();
        assert!(sweep < guard && guard < fetch && fetch < import);
        let (_, fetch) = source.split_once("async fn fetch_verified(").unwrap();
        let (fetch, _) = fetch.split_once("\n}").unwrap();
        // Both the cache hit and the download stage through stage_copy, which
        // ends by verifying the staged copy.
        assert_eq!(fetch.matches("stage_copy(&cache, target, ").count(), 2);
        assert!(fetch.contains("stage_copy(&cache, target, false, &matches)") && fetch.contains("stage_copy(&cache, target, true, &matches)"));
        assert!(!fetch.contains("staged_receipt("), "the receipt comes from stage_copy");
        let (_, stage) = source.split_once("async fn stage_copy(").unwrap();
        let (stage, _) = stage.split_once("\n}").unwrap();
        assert!(stage.trim_end().ends_with("staged_receipt(target, downloaded, matches)"));
        assert_eq!(stage.matches("staged_receipt(").count(), 1);
        assert!(!stage.contains("VerifiedPackFile::receipt("), "stage_copy takes its receipt only from the staged copy");
        assert!(stage.contains("part.publish_new(target)"), "the stage never replaces a file");
        assert!(!fetch.contains("VerifiedPackFile::receipt("));
    }

    #[test]
    fn c1_pack_download_sweep_and_guard_remove_only_launcher_archives() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let ours = root.join(format!("{}.mrpack", uuid::Uuid::new_v4()));
        let user = root.join("my-pack.mrpack");
        let other = root.join(format!("{}.zip", uuid::Uuid::new_v4()));
        // The copy stage_copy was making when the launcher stopped, and a look-alike.
        let stage = root.join(format!(".pack-stage-{}.part", uuid::Uuid::new_v4()));
        let foreign = root.join(".pack-stage-notauuid.part");
        for path in [&ours, &user, &other, &stage, &foreign] {
            fs::write(path, b"archive").unwrap();
        }
        sweep_pack_downloads(&root, std::time::Duration::from_secs(24 * 60 * 60));
        let young_kept = ours.is_file() && stage.is_file() && other.is_file();
        sweep_pack_downloads(&root, std::time::Duration::ZERO);
        let guarded = root.join("guarded.mrpack");
        fs::write(&guarded, b"archive").unwrap();
        drop(RemoveOnDrop(guarded.clone()));
        let kept = [young_kept, ours.exists(), stage.exists(), user.is_file(), other.is_file(), foreign.is_file(), guarded.exists()];
        cleanup(&root);
        assert_eq!(kept, [true, false, false, true, false, true, false]);
    }

    #[test]
    fn c1_staged_receipt_rejects_and_removes_a_copy_that_does_not_match() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let target = root.join("file.jar");
        fs::write(&target, b"tampered").unwrap();
        let error = staged_receipt(&target, false, |values| values.2 == 8 && values.0 == "0".repeat(40));
        let removed = !target.exists();
        fs::write(&target, b"expected").unwrap();
        let sha1 = format!("{:x}", Sha1::digest(b"expected"));
        let receipt = staged_receipt(&target, true, |values| values.0 == sha1).unwrap();
        cleanup(&root);
        assert!(error.is_err() && removed);
        assert!(receipt.downloaded);
        assert_eq!(receipt.sha256, format!("{:x}", sha2::Sha256::digest(b"expected")));
    }

    fn test_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/modpack-tests")
            .join(uuid::Uuid::new_v4().to_string())
    }
    fn cleanup(path: &Path) {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/modpack-tests");
        assert!(
            path.is_absolute()
                && path.starts_with(parent)
                && path.file_name().unwrap().to_string_lossy().len() == 36
        );
        fs::remove_dir_all(path).unwrap();
    }
    fn archive(path: &Path, name: &str, mode: Option<u32>) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        let mut options =
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        if let Some(mode) = mode {
            options = options.unix_permissions(mode);
        }
        zip.start_file(name, options).unwrap();
        zip.write_all(b"file").unwrap();
        zip.finish().unwrap();
    }
    #[test]
    fn zip_traversal_and_windows_device_names_are_rejected_before_writes() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        for name in [
            "../escape.txt",
            "overrides/../../escape.txt",
            "C:/escape.txt",
            "overrides/CON.txt",
            "overrides/dir\\escape.txt",
        ] {
            let zip = root.join("bad.zip");
            archive(&zip, name, None);
            assert!(inspect_zip(&zip).is_err(), "{name}");
        }
        assert!(!root.parent().unwrap().join("escape.txt").exists());
        cleanup(&root);
    }
    #[test]
    fn reserved_windows_destination_declines_entire_pack_before_touching_staging() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let pack = root.join("pack.zip");
        let stage = root.join("stage");
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("existing.txt"), b"preserved").unwrap();
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut zip = ZipWriter::new(fs::File::create(&pack).unwrap());
        for member in ["overrides/ordinary.txt", "overrides/AUX.txt"] {
            zip.start_file(member, options).unwrap();
            zip.write_all(b"inert fixture").unwrap();
        }
        zip.finish().unwrap();
        assert!(extract_zip_layer(&pack, &stage, "overrides/", &[]).is_err());
        let files = fs::read_dir(&stage).unwrap().map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(files, [std::ffi::OsString::from("existing.txt")]);
        assert_eq!(fs::read(stage.join("existing.txt")).unwrap(), b"preserved");
        cleanup(&root);
    }
    #[test]
    fn client_overrides_take_precedence_in_a_new_staging_directory() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("pack.zip");
        let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in [
            ("overrides/config/settings.txt", "common"),
            ("client-overrides/config/settings.txt", "client"),
            ("server-overrides/config/settings.txt", "server"),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(bytes.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let stage = root.join("new");
        fs::create_dir_all(&stage).unwrap();
        extract_zip_layer(&path, &stage, "overrides/", &[]).unwrap();
        extract_zip_layer(&path, &stage, "client-overrides/", &[]).unwrap();
        assert_eq!(
            fs::read_to_string(stage.join("config/settings.txt")).unwrap(),
            "client"
        );
        cleanup(&root);
    }
    #[test]
    fn incoming_packs_refuse_unsupported_forge_before_processing_members() {
        let root = instances::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(root.path());
        c12_save_key(&state);
        let api = RangeServer::new(vec![c12_json(json!({"data": []})); 2]);
        let _endpoints = c12_endpoints(&state, &api);
        let archive = root.path().join("pack.zip");
        let stage = root.path().join("stage");
        fs::create_dir(&stage).unwrap();
        let index = json!({
            "formatVersion":1, "game":"minecraft", "versionId":"1", "name":"Pack",
            "dependencies":{"minecraft":"1.7.10", "forge":"10.13.0.1150"},
            "files":[{"path":"mods/required.jar", "hashes":{}, "downloads":[], "fileSize":1}]
        });
        let manifest = json!({
            "manifestType":"minecraftModpack", "manifestVersion":1, "name":"Pack",
            "minecraft":{"version":"1.7.10", "modLoaders":[{"id":"forge-10.13.0.1150"}]},
            "addons":[{"id":"game","version":"1.7.10"}, {"id":"forge","version":"10.13.0.1150"}],
            "files":[{"projectID":1, "fileID":2}]
        });
        let mmc = json!({"formatVersion":1, "components":[
            {"uid":"net.minecraft","version":"1.7.10"}, {"uid":"net.minecraftforge","version":"10.13.0.1150"}
        ]});
        write_zip_entries(&archive, &[
            ("modrinth.index.json", index.to_string().as_bytes()),
            ("manifest.json", manifest.to_string().as_bytes()),
            ("mcbbs.packmeta", manifest.to_string().as_bytes()),
            ("mmc-pack.json", mmc.to_string().as_bytes()),
            (".minecraft/mods/required.jar", b"mod"),
        ]);
        let errors = [
            block_on(mrpack_into(&state, &archive, &stage, false)).err(),
            block_on(curse_into(&state, &archive, &stage, None, false)).err(),
            block_on(mcbbs_into(&state, &archive, &stage, "mcbbs.packmeta", None, false)).err(),
            block_on(multimc_into(&state, &archive, &stage, "")).err(),
        ];
        assert_eq!(errors.each_ref().map(Option::as_deref), [Some(crate::loaders::LOADER_BUILD_UNSUPPORTED); 4]);
        assert_eq!(api.count(), 0);
        assert!(fs::read_dir(stage).unwrap().next().is_none());
    }

    #[test]
    fn unsupported_and_multiple_loaders_never_silently_fall_back_to_vanilla() {
        assert!(dependencies(&BTreeMap::from([
            ("minecraft".into(), "1.21.1".into()),
            ("unknown-loader".into(), "1".into())
        ]))
        .is_err());
        assert!(dependencies(&BTreeMap::from([
            ("minecraft".into(), "1.21.1".into()),
            ("fabric-loader".into(), "0.16".into()),
            ("forge".into(), "52".into())
        ]))
        .is_err());
        assert!(allowed_download("https://cdn.modrinth.com.evil.example/file.jar").is_err());
    }
    #[test]
    fn official_index_uses_version_id_and_rejects_alias_only_metadata() {
        let index = PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id: "release-1".into(),
            name: "Pack".into(),
            summary: None,
            files: Vec::new(),
            dependencies: BTreeMap::from([("minecraft".into(), "1.21.1".into())]),
        };
        let mut value = serde_json::to_value(index).unwrap();
        assert_eq!(value["versionId"], "release-1");
        assert!(value.get("versionNumber").is_none());
        value.as_object_mut().unwrap().remove("versionId");
        value["versionNumber"] = json!("release-1");
        assert!(serde_json::from_value::<PackIndex>(value).is_err());
    }
    #[test]
    fn symbolic_links_and_case_collisions_are_rejected() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("links.zip");
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
        zip.add_symlink("overrides/link", "../../external", options)
            .unwrap();
        zip.finish().unwrap();
        assert!(inspect_zip(&path).unwrap_err().contains("符号链接"));
        let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
        for name in ["overrides/Config/a.txt", "overrides/config/a.txt"] {
            zip.start_file(name, options).unwrap();
            zip.write_all(b"data").unwrap();
        }
        zip.finish().unwrap();
        assert!(inspect_zip(&path).is_err());
        cleanup(&root);
    }

    use crate::parts::range_server::{RangeServer, Scripted};

    const MIB: usize = 1024 * 1024;

    fn u0266_bytes(size: usize) -> Vec<u8> {
        (0..size).map(|index| (index * 17 % 253) as u8).collect()
    }

    fn local(server: &RangeServer) -> reqwest::Url {
        reqwest::Url::parse(&format!("http://{}/pack/file.jar", server.address)).unwrap()
    }

    fn any_response(_: &reqwest::Response) -> Result<(), String> {
        Ok(())
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Runtime::new().unwrap().block_on(future)
    }

    #[test]
    fn u0266_a_modpack_file_resumes_its_part_and_hashes_every_byte() {
        let root = test_root();
        let bytes = u0266_bytes(2 * MIB + 7);
        let size = bytes.len() as u64;
        let sha512 = format!("{:x}", Sha512::digest(&bytes));
        let store = crate::parts::PartStore::new(root.join("pack-cache").join(".parts"));
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &sha512, size).unwrap();
        let network = crate::storage::test_client();
        let control = crate::downloads::DownloadControl::default();
        let _task = control.begin("install", "fixture", "Fixture").unwrap();
        // The first attempt is cut after 1 MiB; the second asks for the rest from the same origin.
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"p2\"").cut(MIB), Scripted::partial(&bytes, MIB, "\"p2\"")]);
        let url = local(&server);
        let mut slot = store.open(&key, size).unwrap();
        assert!(block_on(fetch_part(&network, &url, &mut slot, size, &control, &any_response)).is_err());
        let values = block_on(fetch_part(&network, &url, &mut slot, size, &control, &any_response)).unwrap();
        assert_eq!(server.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
        assert_eq!(values, (format!("{:x}", Sha1::digest(&bytes)), sha512, size));
        assert_eq!(server.sent.load(std::sync::atomic::Ordering::SeqCst), bytes.len(), "every byte sent once");
        let cache = root.join("pack-cache").join("file.bin");
        slot.take().unwrap().publish_replace(&cache).unwrap();
        assert_eq!(fs::read(&cache).unwrap(), bytes);
        drop(control);
        cleanup(&root);
    }

    #[test]
    fn u0266_cancelling_a_modpack_download_that_waits_for_headers_is_prompt() {
        let root = test_root();
        let cache_root = root.join("pack-cache");
        fs::create_dir_all(&cache_root).unwrap();
        let network = crate::storage::test_client();
        let observations = block_on(async {
            let mut observations = Vec::new();
            for resumable in [false, true] {
                let control = crate::downloads::DownloadControl::default();
                let task = control.begin("install", "fixture", "Fixture").unwrap();
                let server = RangeServer::new(vec![Scripted::silent()]);
                let url = local(&server);
                let size = 3 * MIB as u64;
                let store = crate::parts::PartStore::new(cache_root.join(".parts"));
                let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &"a".repeat(40), size).unwrap();
                let mut slot = if resumable { store.open(&key, size).unwrap() } else { None };
                let cache = cache_root.join("file.bin");
                let fetch = async {
                    if resumable {
                        fetch_part(&network, &url, &mut slot, size, &control, &any_response).await.map(|_| ())
                    } else {
                        fetch_whole(&network, &url, &cache_root, &cache, size, &control, &any_response, &|_| true).await.map(|_| ())
                    }
                };
                tokio::pin!(fetch);
                let cancel = async {
                    tokio::time::timeout(Duration::from_secs(5), async {
                        while server.count() == 0 {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    })
                    .await
                    .unwrap();
                    control.cancel(&task);
                };
                use futures_util::future::{select, Either};
                if let Either::Left((result, _)) = select(fetch.as_mut(), Box::pin(cancel)).await {
                    panic!("the stalled request finished: {result:?}");
                }
                let result = tokio::time::timeout(Duration::from_millis(500), &mut fetch).await;
                let prompt = result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")));
                observations.push((resumable, prompt));
            }
            observations
        });
        // No part can exist yet while headers are awaited; the mid-body test checks leaks.
        assert_eq!(observations, [(false, true), (true, true)]);
        cleanup(&root);
    }

    #[test]
    fn u0266_staging_a_cached_file_never_replaces_one_that_appeared() {
        let root = test_root();
        fs::create_dir_all(root.join("stage")).unwrap();
        let cache = root.join("cache.bin");
        let bytes = b"cached modpack file";
        fs::write(&cache, bytes).unwrap();
        let sizes = (format!("{:x}", Sha1::digest(bytes)), format!("{:x}", Sha512::digest(bytes)), bytes.len() as u64);
        let matches = |values: &(String, String, u64)| *values == sizes;
        let target = root.join("stage").join("mods").join("a.jar");
        let receipt = block_on(stage_copy(&cache, &target, true, &matches)).unwrap();
        assert_eq!((receipt.size, receipt.downloaded), (bytes.len() as u64, true));
        assert_eq!(fs::read(&target).unwrap(), bytes);
        fs::write(&target, b"user file").unwrap();
        let error = block_on(stage_copy(&cache, &target, false, &matches)).err().unwrap();
        assert!(error.contains("已存在"), "{error}");
        assert_eq!(fs::read(&target).unwrap(), b"user file");
        let leftovers: Vec<_> = fs::read_dir(target.parent().unwrap()).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(leftovers.len(), 1, "no stage part is left beside the target: {leftovers:?}");
        cleanup(&root);
    }
    #[test]
    fn u0266_cancelling_a_modpack_download_mid_body_leaves_no_part_in_the_cache_and_keeps_the_resumable_one() {
        let root = test_root();
        let cache_root = root.join("pack-cache");
        fs::create_dir_all(&cache_root).unwrap();
        let bytes = u0266_bytes(3 * MIB);
        let size = bytes.len() as u64;
        let sha1 = format!("{:x}", Sha1::digest(&bytes));
        let network = crate::storage::test_client();
        let store = crate::parts::PartStore::new(cache_root.join(".parts"));
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &sha1, size).unwrap();
        let observations = block_on(async {
            let mut observations = Vec::new();
            // (resumable, cancelled: else the future is dropped, as a failing sibling does)
            for (resumable, cancels) in [(false, true), (true, true), (false, false)] {
                let control = crate::downloads::DownloadControl::default();
                let task = control.begin("install", "fixture", "Fixture").unwrap();
                let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"p\"").stall(MIB)]);
                let url = local(&server);
                let mut slot = if resumable { store.open(&key, size).unwrap() } else { None };
                let cache = cache_root.join("file.bin");
                // Read the size from the file: a directory listing on Windows reports
                // a stale size for a file that is still open for writing.
                let written = |dir: &Path, suffix: &str| {
                    fs::read_dir(dir).map(|entries| entries.flatten().filter(|entry| entry.file_name().to_string_lossy().ends_with(suffix)).map(|entry| fs::metadata(entry.path()).map_or(0, |meta| meta.len())).max().unwrap_or(0)).unwrap_or(0)
                };
                let prompt = {
                let fetch = async {
                    if resumable {
                        fetch_part(&network, &url, &mut slot, size, &control, &any_response).await.map(|_| ())
                    } else {
                        fetch_whole(&network, &url, &cache_root, &cache, size, &control, &any_response, &|_| true).await.map(|_| ())
                    }
                };
                tokio::pin!(fetch);
                let cancel = async {
                    let (dir, suffix) = if resumable { (cache_root.join(".parts"), ".part") } else { (cache_root.clone(), ".part") };
                    tokio::time::timeout(Duration::from_secs(5), async {
                        while written(&dir, suffix) < MIB as u64 {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                    })
                    .await
                    .unwrap();
                    if cancels {
                        control.cancel(&task);
                    }
                };
                use futures_util::future::{select, Either};
                if let Either::Left((result, _)) = select(fetch.as_mut(), Box::pin(cancel)).await {
                    panic!("the stalled body finished: {result:?}");
                }
                if !cancels {
                    // Dropped here, mid-body, without a cancel.
                    true
                } else {
                    let result = tokio::time::timeout(Duration::from_millis(500), &mut fetch).await;
                    result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")))
                }
                };
                drop(slot);
                let leaked = fs::read_dir(&cache_root).unwrap().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with(".pack-download-"));
                observations.push((resumable, prompt, leaked));
            }
            observations
        });
        assert_eq!(observations, [(false, true, false), (true, true, false), (false, true, false)]);
        // The resumable attempt kept its bytes and their record for next time.
        let mut slot = store.open(&key, size).unwrap();
        assert_eq!(slot.as_ref().unwrap().done(), MIB as u64);
        slot.take().unwrap().discard();
        cleanup(&root);
    }

    fn pack_download<'a>(network: &'a reqwest::Client, store: &'a crate::parts::PartStore, key: &'a crate::parts::PartKey, root: &'a Path, cache: &'a Path, size: u64) -> PackFileDownload<'a> {
        PackFileDownload { network, parts: store, key: Some(key), cache_root: root, cache, size }
    }

    #[test]
    fn u0266_a_modpack_file_continues_at_the_same_url_after_an_interruption_or_a_bad_part() {
        let root = test_root();
        let cache_root = root.join("pack-cache");
        fs::create_dir_all(&cache_root).unwrap();
        let bytes = u0266_bytes(3 * MIB);
        let size = bytes.len() as u64;
        let sha1 = format!("{:x}", Sha1::digest(&bytes));
        let sha512 = format!("{:x}", Sha512::digest(&bytes));
        let matches = |values: &(String, String, u64)| values.0 == sha1 && values.1 == sha512 && values.2 == size;
        let network = crate::storage::test_client();
        let store = crate::parts::PartStore::new(cache_root.join(".parts"));
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &sha512, size).unwrap();
        let cache = cache_root.join("file.bin");
        let control = crate::downloads::DownloadControl::default();
        let _task = control.begin("install", "fixture", "Fixture").unwrap();

        // (a) Cut after 1 MiB: the same URL continues with a Range request.
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").cut(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
        let download = pack_download(&network, &store, &key, &cache_root, &cache, size);
        block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None)).unwrap();
        assert_eq!(server.count(), 2);
        assert_eq!(server.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
        assert_eq!(fs::read(&cache).unwrap(), bytes);
        fs::remove_file(&cache).unwrap();

        // (b) A complete part with one wrong byte: discarded, then one fetch from zero.
        let mut part = store.open(&key, size).unwrap().unwrap();
        part.restart(crate::parts::Validator::default()).unwrap();
        let mut damaged = bytes.clone();
        damaged[7] ^= 1;
        part.append(&damaged).unwrap();
        drop(part);
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"")]);
        block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None)).unwrap();
        assert_eq!(server.count(), 1);
        assert_eq!(server.header(0, "range"), None);
        assert_eq!(fs::read(&cache).unwrap(), bytes);
        fs::remove_file(&cache).unwrap();

        // (c) A stall: one more try at the same URL continues the part.
        control.set_stall_limit(Duration::from_secs(2));
        let server = RangeServer::new(vec![Scripted::ok(&bytes, "\"v1\"").stall(MIB), Scripted::partial(&bytes, MIB, "\"v1\"")]);
        block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None)).unwrap();
        assert_eq!(server.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
        assert_eq!(fs::read(&cache).unwrap(), bytes);
        drop(control);
        cleanup(&root);
    }

    struct PackFixture {
        root: PathBuf,
        cache_root: PathBuf,
        cache: PathBuf,
        bytes: Vec<u8>,
        sha512: String,
        network: reqwest::Client,
        store: crate::parts::PartStore,
        key: crate::parts::PartKey,
        control: crate::downloads::DownloadControl,
    }

    impl PackFixture {
        fn new(size: usize) -> Self {
            let root = test_root();
            let cache_root = root.join("pack-cache");
            fs::create_dir_all(&cache_root).unwrap();
            let bytes = u0266_bytes(size);
            let sha512 = format!("{:x}", Sha512::digest(&bytes));
            let store = crate::parts::PartStore::new(cache_root.join(".parts"));
            let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &sha512, size as u64).unwrap();
            let control = crate::downloads::DownloadControl::default();
            control.begin("install", "fixture", "Fixture").unwrap();
            let cache = cache_root.join("file.bin");
            Self { root, cache_root, cache, bytes, sha512, network: crate::storage::test_client(), store, key, control }
        }

        fn run(&self, urls: &[reqwest::Url]) -> Result<(), String> {
            let download = pack_download(&self.network, &self.store, &self.key, &self.cache_root, &self.cache, self.bytes.len() as u64);
            let matches = |values: &(String, String, u64)| values.1 == self.sha512;
            block_on(download.into_cache(urls, &self.control, &any_response, &matches, None))
        }

        fn record(&self) -> Value {
            let name = format!("sha512-{}-{}.json", self.sha512, self.bytes.len());
            serde_json::from_slice(&fs::read(self.cache_root.join(".parts").join(name)).unwrap()).unwrap()
        }
    }

    impl Drop for PackFixture {
        fn drop(&mut self) {
            cleanup(&self.root);
        }
    }

    #[test]
    fn u0266_a_modpack_file_gets_one_more_try_after_a_stall_without_bytes() {
        let fixture = PackFixture::new(2 * MIB);
        fixture.control.set_stall_limit(Duration::from_millis(700));
        // Headers that never come, twice in a row: one more try, not two.
        let server = RangeServer::new(vec![Scripted::silent(), Scripted::silent(), Scripted::ok(&fixture.bytes, "\"v1\"")]);
        assert_eq!(fixture.run(&[local(&server)]).unwrap_err(), crate::parts::STALLED);
        assert_eq!(server.count(), 2);
        drop(server);
        // One stall, then an answer: the second try brings the file.
        let server = RangeServer::new(vec![Scripted::silent(), Scripted::ok(&fixture.bytes, "\"v1\"")]);
        fixture.run(&[local(&server)]).unwrap();
        assert_eq!(server.count(), 2);
        assert_eq!(fs::read(&fixture.cache).unwrap(), fixture.bytes);
    }

    #[test]
    fn u0266_a_second_modpack_url_never_throws_away_bytes_the_first_one_added() {
        let fixture = PackFixture::new(2 * MIB);
        let bytes = &fixture.bytes;
        let first = RangeServer::new(vec![Scripted::ok(bytes, "\"a\"").cut(MIB), Scripted::status(503)]);
        let second = RangeServer::new(vec![Scripted::ok(bytes, "\"b\"").cut(MIB / 2)]);
        assert!(fixture.run(&[local(&first), local(&second)]).is_err());
        assert_eq!(first.count(), 2);
        assert_eq!(first.header(1, "range").as_deref(), Some(format!("bytes={MIB}-").as_str()));
        assert_eq!(second.header(0, "range"), None);
        let record = fixture.record();
        assert_eq!(record["done"], MIB as u64, "the second origin fetched in one go and left the part alone");
        assert_eq!(record["validator"]["origin"], format!("http://{}", first.address));
    }

    #[test]
    fn a_pack_redirect_cannot_enter_a_cooling_origin() {
        let fixture = PackFixture::new(64);
        let waiting = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"w\"")]);
        crate::request_pacing::HttpFailure { status: 429, retry_after: Some(Duration::from_secs(60)) }
            .record(&format!("http://{}", waiting.address), Duration::ZERO);
        let edge = RangeServer::new(vec![Scripted::status(302).with_headers(vec![("Location", local(&waiting).to_string())])]);
        let other = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"o\"")]);
        fixture.run(&[local(&edge), local(&other)]).unwrap();
        assert_eq!(edge.count(), 1);
        assert_eq!(waiting.count(), 0);
        assert_eq!(other.count(), 1);
    }

    fn check_redirected_pack_wait(resumable: bool) {
        let fixture = PackFixture::new(64);
        let destination = RangeServer::new(vec![
            Scripted::status(429).with_headers(vec![("Retry-After", "60".into())]),
            Scripted::ok(&fixture.bytes, "\"v\""),
        ]);
        let direct = local(&destination);
        let edge = RangeServer::new(vec![Scripted::status(302).with_headers(vec![("Location", direct.to_string())])]);
        let download = PackFileDownload {
            network: &fixture.network, parts: &fixture.store, key: resumable.then_some(&fixture.key),
            cache_root: &fixture.cache_root, cache: &fixture.cache, size: fixture.bytes.len() as u64,
        };
        let matches = |values: &(String, String, u64)| values.1 == fixture.sha512;
        let urls = [local(&edge), direct];
        let result = block_on(download.into_cache(&urls, &fixture.control, &any_response, &matches, None));
        assert_eq!(destination.count(), 1, "the direct fallback must honor the redirected 429");
        assert!(result.unwrap_err().contains("429"));
        let wait = crate::request_pacing::cooldown(&crate::parts::origin(&urls[1])).and_then(|h| h.retry_after);
        assert!(wait.is_some_and(|t| t > Duration::from_secs(50)));
        assert!(crate::request_pacing::cooldown(&crate::parts::origin(&urls[0])).is_none());
    }

    #[test]
    fn a_pack_redirect_records_the_wait_for_a_whole_file() {
        check_redirected_pack_wait(false);
    }

    #[test]
    fn a_pack_redirect_records_the_wait_for_a_resumable_file() {
        check_redirected_pack_wait(true);
    }

    #[test]
    fn a_complete_modpack_part_needs_no_server_during_a_cooldown() {
        let fixture = PackFixture::new(64);
        let mut part = fixture.store.open(&fixture.key, 64).unwrap().unwrap();
        part.restart(crate::parts::Validator::default()).unwrap();
        part.append(&fixture.bytes).unwrap();
        drop(part);
        let waiting = RangeServer::new(Vec::new());
        crate::request_pacing::HttpFailure { status: 429, retry_after: Some(Duration::from_secs(60)) }
            .record(&format!("http://{}", waiting.address), Duration::ZERO);
        fixture.run(&[local(&waiting)]).unwrap();
        assert_eq!(waiting.count(), 0);
        assert_eq!(fs::read(&fixture.cache).unwrap(), fixture.bytes);
    }

    #[test]
    fn a_modpack_file_skips_a_server_that_asked_to_wait_and_keeps_a_new_wait() {
        // Files fetched in one go (no part), as small pack files are.
        let fixture = PackFixture::new(64);
        let run = |urls: &[reqwest::Url]| {
            let download = PackFileDownload {
                network: &fixture.network, parts: &fixture.store, key: None,
                cache_root: &fixture.cache_root, cache: &fixture.cache, size: fixture.bytes.len() as u64,
            };
            let matches = |values: &(String, String, u64)| values.1 == fixture.sha512;
            block_on(download.into_cache(urls, &fixture.control, &any_response, &matches, None))
        };

        // A server still inside a long wait is not asked; another origin is.
        let waiting = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"w\"")]);
        let other = RangeServer::new(vec![Scripted::ok(&fixture.bytes, "\"o\"")]);
        crate::request_pacing::HttpFailure { status: 429, retry_after: Some(Duration::from_secs(60)) }
            .record(&format!("http://{}", waiting.address), Duration::ZERO);
        run(&[local(&waiting), local(&other)]).unwrap();
        assert_eq!(waiting.count(), 0, "the waiting server was not asked");
        assert_eq!(other.count(), 1);
        assert_eq!(fs::read(&fixture.cache).unwrap(), fixture.bytes);
        fs::remove_file(&fixture.cache).unwrap();

        // A 429 keeps the wait it asks for, and the next URL on the same
        // server is not asked during it.
        let limited = RangeServer::new(vec![
            Scripted::status(429).with_headers(vec![("Retry-After", "60".into())]),
            Scripted::ok(&fixture.bytes, "\"l\""),
        ]);
        let mirror = reqwest::Url::parse(&format!("http://{}/pack/mirror.jar", limited.address)).unwrap();
        let result = run(&[local(&limited), mirror]);
        assert!(result.as_ref().unwrap_err().contains("429"), "{result:?}");
        assert_eq!(limited.count(), 1, "the second URL on the same server waits with the first");
        let wait = crate::request_pacing::cooldown(&format!("http://{}", limited.address)).and_then(|failure| failure.retry_after);
        assert!(wait.is_some_and(|wait| wait > Duration::from_secs(50)), "{wait:?}");
    }

    #[test]
    fn u0266_a_modpack_file_stops_at_the_try_cap_even_while_each_try_adds_bytes() {
        let fixture = PackFixture::new(64);
        // Every try adds one byte, then the body breaks off: only the cap ends this.
        let mut script = vec![Scripted::ok(&fixture.bytes, "\"v1\"").cut(1)];
        script.extend((1..20).map(|from| Scripted::partial(&fixture.bytes, from, "\"v1\"").cut(1)));
        let server = RangeServer::new(script);
        assert!(fixture.run(&[local(&server)]).is_err());
        assert_eq!(server.count(), MAX_PACK_FILE_TRIES);
        assert_eq!(fixture.record()["done"], MAX_PACK_FILE_TRIES as u64);
    }

    #[test]
    fn u0266_a_modpack_file_gives_up_on_a_url_after_its_tries() {
        let root = test_root();
        let cache_root = root.join("pack-cache");
        fs::create_dir_all(&cache_root).unwrap();
        let bytes = u0266_bytes(2 * MIB);
        let size = bytes.len() as u64;
        let sha512 = format!("{:x}", Sha512::digest(&bytes));
        let matches = |values: &(String, String, u64)| values.1 == sha512;
        let network = crate::storage::test_client();
        let store = crate::parts::PartStore::new(cache_root.join(".parts"));
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &sha512, size).unwrap();
        let cache = cache_root.join("file.bin");
        let control = crate::downloads::DownloadControl::default();
        let _task = control.begin("install", "fixture", "Fixture").unwrap();
        // Every answer is a whole-file 200 cut early: no try continues the part.
        let server = RangeServer::new((0..6).map(|_| Scripted::ok(&bytes, "\"v1\"").cut(MIB)).collect());
        let download = pack_download(&network, &store, &key, &cache_root, &cache, size);
        let result = block_on(download.into_cache(&[local(&server)], &control, &any_response, &matches, None));
        assert!(result.is_err());
        // The first try started an empty part (free); the second restarted it: not progress.
        assert_eq!(server.count(), 2);
        assert!(!cache.exists());
        drop(control);
        cleanup(&root);
    }

    // ---- C12: managed CurseForge modpacks ---------------------------------

    struct C12Endpoints;

    impl Drop for C12Endpoints {
        fn drop(&mut self) {
            crate::resources::TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
        }
    }

    fn c12_endpoints(state: &LauncherState, api: &RangeServer) -> C12Endpoints {
        state
            .update(|persisted| {
                persisted.config.proxy_mode = "none".into();
                Ok(())
            })
            .unwrap();
        crate::resources::TEST_ENDPOINTS.with(|endpoints| {
            *endpoints.borrow_mut() = Some(crate::resources::TestEndpoints {
                modrinth_api: String::new(),
                curseforge_api: format!("http://{}", api.address),
                cdn: "127.0.0.1:1".parse().unwrap(),
                prepared_version: None,
            });
        });
        C12Endpoints
    }

    fn c12_save_key(state: &LauncherState) -> String {
        // A synthetic key of the right shape, assembled here.
        let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
        crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
        key
    }

    fn c12_json(value: Value) -> Scripted {
        Scripted::ok(value.to_string().as_bytes(), "\"c12\"")
    }

    fn c12_sha1(bytes: &[u8]) -> String {
        format!("{:x}", Sha1::digest(bytes))
    }

    fn c12_file(project: u64, id: u64, name: &str, bytes: &[u8], date: &str) -> Value {
        json!({
            "id": id, "modId": project, "gameId": 432, "isAvailable": true,
            "fileName": name, "fileLength": bytes.len(),
            "downloadUrl": format!("https://edge.forgecdn.net/files/{id}/{name}"),
            "hashes": [{"algo": 1, "value": c12_sha1(bytes)}],
            "gameVersions": ["1.21.1", "Fabric"], "dependencies": [],
            "fileDate": date, "releaseType": 1, "displayName": format!("Release {id}"),
        })
    }

    fn c12_project(id: u64, class_id: u64, name: &str, distributable: bool) -> Value {
        json!({
            "id": id, "gameId": 432, "name": name, "slug": format!("pack-{id}"),
            "summary": "", "classId": class_id, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": distributable,
            "links": {"websiteUrl": format!("https://www.curseforge.com/minecraft/modpacks/pack-{id}")},
        })
    }

    fn c12_zip(path: &Path, name: &str, entries: Vec<Value>, overrides: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file("manifest.json", options).unwrap();
        zip.write_all(
            &serde_json::to_vec(&json!({
                "manifestType": "minecraftModpack", "manifestVersion": 1, "name": name,
                "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "fabric-0.16.9", "primary": true}]},
                "files": entries, "overrides": "overrides",
            }))
            .unwrap(),
        )
        .unwrap();
        for (relative, bytes) in overrides {
            zip.start_file(format!("overrides/{relative}"), options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn c12_curseforge_lock_records_file_ids_and_online_source() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let (state, _) = shared_export_fixture(&root);
        let state = Arc::new(state);
        let key = c12_save_key(&state);
        let cache = state.data_dir.join("pack-cache");
        fs::create_dir(&cache).unwrap();
        let first = b"first mod".as_slice();
        let second = b"second mod".as_slice();
        let optional = b"optional mod".as_slice();
        for bytes in [first, second, optional] {
            fs::write(cache.join(format!("{}.bin", c12_sha1(bytes))), bytes).unwrap();
        }
        let archive = root.join("cf.zip");
        c12_zip(
            &archive,
            "CF Fixture",
            vec![
                json!({"projectID": 101, "fileID": 201, "required": true}),
                json!({"projectID": 102, "fileID": 202, "required": true}),
                json!({"projectID": 103, "fileID": 203, "required": false}),
            ],
            &[("mods/second.jar", b"override bytes")],
        );
        let api = RangeServer::new(vec![
            c12_json(json!({"data": [
                c12_file(101, 201, "first.jar", first, "2026-01-01T00:00:00Z"),
                c12_file(102, 202, "second.jar", second, "2026-01-02T00:00:00Z"),
                c12_file(103, 203, "optional.jar", optional, "2026-01-03T00:00:00Z"),
            ]})),
            c12_json(json!({"data": [
                c12_project(101, 6, "First project", true),
                c12_project(102, 6, "Second project", true),
                c12_project(103, 6, "Optional project", true),
            ]})),
        ]);
        let _endpoints = c12_endpoints(&state, &api);
        block_on(async {
            let online_stage = root.join("online");
            fs::create_dir(&online_stage).unwrap();
            let online = curse_into(&state, &archive, &online_stage, None, true)
                .await
                .unwrap();
            assert_eq!((online.downloaded, online.skipped), (0, 0), "the cache serves both files");
            let inventory = instances::collect_files_controlled(&online_stage, None).unwrap();
            let origin = PackOrigin::Curseforge {
                project_id: 900,
                file_id: 9001,
                version_number: "Pack 1.0".into(),
            };
            write_import_lock(&online_stage, &online, Some(&origin), &inventory, true).unwrap();
            let lock: Value =
                serde_json::from_slice(&fs::read(online_stage.join(".launcher-pack.json")).unwrap()).unwrap();
            assert_eq!(
                lock["source"],
                json!({"kind": "curseforge", "projectId": 900, "fileId": 9001, "versionNumber": "Pack 1.0"})
            );
            let files = lock["files"].as_array().unwrap();
            assert_eq!(
                files
                    .iter()
                    .map(|file| (file["path"].clone(), file["projectId"].clone(), file["fileId"].clone()))
                    .collect::<Vec<_>>(),
                vec![
                    (json!("mods/first.jar"), json!(101), json!(201)),
                    (json!("mods/optional.jar"), json!(103), json!(203)),
                ]
            );
            for (file, bytes) in files.iter().zip([first, optional]) {
                assert_eq!(file["sha1"], json!(c12_sha1(bytes)));
                assert_eq!(file["sha512"], json!(format!("{:x}", Sha512::digest(bytes))));
                assert_eq!(file["size"], json!(bytes.len()));
                assert!(file.get("sha256").is_none(), "the lock format is unchanged apart from ids");
            }
            let overrides = lock["overrides"].as_array().unwrap();
            assert_eq!(overrides.len(), 1);
            assert_eq!(overrides[0]["relative"], "mods/second.jar");

            let local_stage = root.join("local");
            fs::create_dir(&local_stage).unwrap();
            let local = curse_into(&state, &archive, &local_stage, None, false)
                .await
                .unwrap();
            assert_eq!((local.downloaded, local.skipped), (0, 1));
            let inventory = instances::collect_files_controlled(&local_stage, None).unwrap();
            write_import_lock(&local_stage, &local, None, &inventory, false).unwrap();
            let lock: Value =
                serde_json::from_slice(&fs::read(local_stage.join(".launcher-pack.json")).unwrap()).unwrap();
            assert!(lock.get("source").is_none(), "a local ZIP import is never managed");
            assert_eq!(lock["files"].as_array().unwrap().len(), 1);
            assert_eq!(lock["files"][0]["path"], "mods/first.jar");
            assert_eq!(lock["files"][0]["projectId"], 101);
            assert_eq!(lock["files"][0]["fileId"], 201);
        });
        assert_eq!(api.count(), 2, "the second resolve is answered from the cache");
        assert_eq!(api.header(0, ":path").as_deref(), Some("/mods/files"));
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"));
        assert_eq!(api.header(0, "x-api-key").as_deref(), Some(key.as_str()));
        assert_eq!(api.header(1, "x-api-key").as_deref(), Some(key.as_str()));
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn c12_a_restricted_file_stops_the_install_before_any_download() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let (state, _) = shared_export_fixture(&root);
        let state = Arc::new(state);
        c12_save_key(&state);
        let bytes = b"restricted bytes".as_slice();
        // A file the launcher may download, in no cache: fetching it first
        // would fail against the closed CDN instead of listing the others.
        let mut free = c12_file(300, 400, "free.jar", b"free bytes", "2026-01-01T00:00:00Z");
        free["downloadUrl"] = json!("https://edge.forgecdn.net/files/400/free.jar");
        let mut null_url = c12_file(301, 401, "null.jar", bytes, "2026-01-01T00:00:00Z");
        null_url["downloadUrl"] = Value::Null;
        let author = c12_file(302, 402, "author.jar", bytes, "2026-01-01T00:00:00Z");
        let mut off_cdn = c12_file(303, 403, "offcdn.jar", bytes, "2026-01-01T00:00:00Z");
        off_cdn["downloadUrl"] = json!("https://example.com/files/offcdn.jar");
        let mut optional = c12_file(304, 404, "optional.jar", bytes, "2026-01-01T00:00:00Z");
        optional["downloadUrl"] = Value::Null;
        let api = RangeServer::new(vec![
            c12_json(json!({"data": [free, null_url, author, off_cdn, optional]})),
            c12_json(json!({"data": [
                c12_project(300, 6, "Free project", true),
                c12_project(301, 6, "Restricted null", true),
                c12_project(302, 6, "Restricted author", false),
                c12_project(303, 6, "Restricted cdn", true),
                c12_project(304, 6, "Unselected optional", true),
            ]})),
        ]);
        let _endpoints = c12_endpoints(&state, &api);
        let archive = root.join("pack.zip");
        c12_zip(
            &archive,
            "Restricted pack",
            vec![
                json!({"projectID": 300, "fileID": 400, "required": true}),
                json!({"projectID": 301, "fileID": 401, "required": true}),
                json!({"projectID": 302, "fileID": 402, "required": true}),
                json!({"projectID": 303, "fileID": 403, "required": true}),
                json!({"projectID": 304, "fileID": 404, "required": false}),
            ],
            &[],
        );
        let stage = root.join("stage");
        fs::create_dir(&stage).unwrap();
        let error = block_on(curse_into(&state, &archive, &stage, None, false))
            .err()
            .expect("a restricted selected file must stop the install");
        assert_eq!(api.count(), 2, "one files batch and one projects batch, then nothing");
        let files = error.strip_prefix(MANUAL_DOWNLOAD).unwrap_or_else(|| panic!("{error}"));
        let listed = files.split('；').collect::<Vec<_>>();
        assert_eq!(listed.len(), 3, "every restricted selected file, and only those: {files}");
        for (name, path) in [
            ("Restricted null", "mods/null.jar"),
            ("Restricted author", "mods/author.jar"),
            ("Restricted cdn", "mods/offcdn.jar"),
        ] {
            assert!(
                listed.iter().any(|entry| entry.starts_with(&format!("「{name}」 → {path}（https://www.curseforge.com/"))),
                "{name}: {files}"
            );
        }
        assert!(fs::read_dir(&stage).unwrap().next().is_none(), "nothing is downloaded or staged");
        assert!(
            !state.data_dir.join("pack-cache").exists()
                || fs::read_dir(state.data_dir.join("pack-cache")).unwrap().next().is_none(),
            "nothing reached the cache"
        );
        let app_error = crate::errors::expected(error.clone());
        assert_eq!(app_error.code, "modpack.manualDownload");
        assert_eq!(app_error.params["files"].as_str(), Some(files));
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn c12_curseforge_failures_in_modpack_flows_reach_the_ui_as_platform_codes() {
        use crate::curseforge::{CF_HTTP_FAILED, CF_RATE_LIMITED, CF_READ_FAILED, CF_REFUSED, CF_UNREACHABLE, NOT_FOUND};
        let http = format!("{CF_HTTP_FAILED}500）");
        for error in [CF_UNREACHABLE, CF_READ_FAILED, CF_REFUSED, CF_RATE_LIMITED, http.as_str()] {
            assert_eq!(crate::errors::expected(cf_platform(error.to_owned())).code, "modpack.platformUnavailable", "{error}");
        }
        assert_eq!(crate::errors::expected(cf_platform(NOT_FOUND.to_owned())).code, "discover.projectNotFound");
        for kept in ["所选项目不是整合包", MANUAL_DOWNLOAD, NOT_RELEASE] {
            assert_eq!(cf_platform(kept.to_owned()), kept, "other texts pass through");
        }
        // Through the pack-file lookup: a refused project, then a file CurseForge does not have.
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let (state, _) = shared_export_fixture(&root);
        let state = Arc::new(state);
        c12_save_key(&state);
        let bytes = b"mapped bytes".as_slice();
        let api = RangeServer::new(vec![
            Scripted::status(403),
            c12_json(json!({"data": c12_project(900, 4471, "Pack", true)})),
            Scripted::status(404),
            Scripted::status(404),
            Scripted::status(403),
            // The list: a refused files page, then a refused lookup of the installed file.
            c12_json(json!({"data": c12_project(902, 4471, "Pack 902", true)})),
            Scripted::status(403),
            c12_json(json!({"data": c12_project(903, 4471, "Pack 903", true)})),
            c12_json(json!({"data": [c12_file(903, 9031, "release-9031.zip", bytes, "2026-01-01T00:00:00Z")]})),
            Scripted::status(401),
            // A manifest whose file, then whose project, CurseForge does not return.
            c12_json(json!({"data": []})),
            c12_json(json!({"data": [c12_file(1, 4, "gone.jar", bytes, "2026-01-01T00:00:00Z")]})),
            c12_json(json!({"data": []})),
        ]);
        let _endpoints = c12_endpoints(&state, &api);
        // One file each: the answers are cached by request, so every case asks its own.
        let manifest_of = |file: u64| -> CurseManifest {
            serde_json::from_value(json!({
                "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "Pack",
                "minecraft": {"version": "1.21.1", "modLoaders": []},
                "files": [{"projectID": 1, "fileID": file, "required": true}], "overrides": "overrides",
            }))
            .unwrap()
        };
        block_on(async {
            let session = crate::curseforge::CfSession::new(&state, None).unwrap();
            let refused = curseforge_pack_file(&state, &session, 900, 9001).await.err().unwrap();
            assert_eq!(crate::errors::expected(refused).code, "modpack.platformUnavailable");
            let missing = curseforge_pack_file(&state, &session, 900, 9002).await.err().unwrap();
            assert_eq!(crate::errors::expected(missing).code, "discover.projectNotFound");
            let gone = curseforge_pack_versions(&state, 901, None).await.err().unwrap();
            assert_eq!(crate::errors::expected(gone).code, "discover.projectNotFound");
            let refused = resolve_manifest(&state, &session, &manifest_of(2), false).await.err().unwrap();
            assert_eq!(crate::errors::expected(refused).code, "modpack.platformUnavailable");
            let page = curseforge_pack_versions(&state, 902, None).await.err().unwrap();
            assert_eq!(crate::errors::expected(page).code, "modpack.platformUnavailable", "a refused files page");
            let installed = curseforge_pack_versions(&state, 903, Some(9030)).await.err().unwrap();
            assert!(installed.contains("401/403"), "a 401 is not reported as a 403: {installed}");
            assert_eq!(crate::errors::expected(installed).code, "modpack.platformUnavailable", "a refused installed-file lookup");
            for (file, expected) in [(3, MANIFEST_FILE_MISSING), (4, MANIFEST_PROJECT_MISSING)] {
                let error = resolve_manifest(&state, &session, &manifest_of(file), false).await.err().unwrap();
                assert_eq!(error, expected);
                assert_eq!(crate::errors::expected(error).code, "modpack.manifestMissing");
            }
        });
        assert_eq!(api.count(), 13);
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn c12_the_online_pack_file_must_be_a_release_modpack_zip() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let (state, _) = shared_export_fixture(&root);
        let state = Arc::new(state);
        c12_save_key(&state);
        let bytes = b"pack zip bytes".as_slice();
        let mut replies = vec![c12_json(json!({"data": c12_project(410, 6, "Not a pack", true)}))];
        replies.push(c12_json(json!({"data": c12_project(411, 4471, "Beta pack", true)})));
        let mut beta = c12_file(411, 4111, "pack.zip", bytes, "2026-01-01T00:00:00Z");
        beta["releaseType"] = json!(2);
        replies.push(c12_json(json!({"data": beta})));
        replies.push(c12_json(json!({"data": c12_project(412, 4471, "Server pack", true)})));
        let mut server = c12_file(412, 4121, "pack.zip", bytes, "2026-01-01T00:00:00Z");
        server["isServerPack"] = json!(true);
        replies.push(c12_json(json!({"data": server})));
        replies.push(c12_json(json!({"data": c12_project(413, 4471, "Not zip", true)})));
        replies.push(c12_json(json!({"data": c12_file(413, 4131, "pack.tar", bytes, "2026-01-01T00:00:00Z")})));
        replies.push(c12_json(json!({"data": c12_project(414, 4471, "No sha1", true)})));
        let mut no_sha1 = c12_file(414, 4141, "pack.zip", bytes, "2026-01-01T00:00:00Z");
        no_sha1["hashes"] = json!([]);
        replies.push(c12_json(json!({"data": no_sha1})));
        replies.push(c12_json(json!({"data": c12_project(415, 4471, "Restricted project", false)})));
        replies.push(c12_json(json!({"data": c12_file(415, 4151, "pack.zip", bytes, "2026-01-01T00:00:00Z")})));
        replies.push(c12_json(json!({"data": c12_project(416, 4471, "No url", true)})));
        let mut no_url = c12_file(416, 4161, "pack.zip", bytes, "2026-01-01T00:00:00Z");
        no_url["downloadUrl"] = Value::Null;
        replies.push(c12_json(json!({"data": no_url})));
        let mut project = c12_project(900, 4471, "Good pack", true);
        let icon = "https://media.forgecdn.net/avatars/100/200/fixture.png";
        project["logo"] = json!({"url": icon});
        replies.push(c12_json(json!({"data": project})));
        let mut good = c12_file(900, 9001, "pack.zip", bytes, "2026-01-01T00:00:00Z");
        good["displayName"] = json!("Pack 1.2.0");
        replies.push(c12_json(json!({"data": good})));
        let api = RangeServer::new(replies);
        let _endpoints = c12_endpoints(&state, &api);
        block_on(async {
            let session = crate::curseforge::CfSession::new(&state, None).unwrap();
            let refused = |before: usize, error: String, expected: &str, calls: usize| {
                assert!(error.contains(expected), "{error}");
                assert_eq!(api.count() - before, calls, "{expected}");
            };
            let before = api.count();
            let error = curseforge_pack_file(&state, &session, 410, 4101)
                .await
                .err()
                .expect("a class-6 project is not a modpack");
            refused(before, error, "所选项目不是整合包", 1);
            for (project, file, expected) in [
                (411, 4111, NOT_RELEASE),
                (412, 4121, NOT_RELEASE),
                (413, 4131, ".zip"),
                (414, 4141, "SHA-1"),
                (415, 4151, MANUAL_DOWNLOAD),
                (416, 4161, MANUAL_DOWNLOAD),
            ] {
                let before = api.count();
                let error = curseforge_pack_file(&state, &session, project, file)
                    .await
                    .err()
                    .expect("this pack file must be refused");
                refused(before, error, expected, 2);
            }
            let before = api.count();
            let (project, file, url) = curseforge_pack_file(&state, &session, 900, 9001).await.unwrap();
            assert_eq!(api.count() - before, 2);
            assert_eq!((project.id, project.name.as_str()), (900, "Good pack"));
            assert_eq!(project.icon_url.as_deref(), Some(icon));
            assert!(project_icon_request(&state, project.icon_url.as_deref()).is_some());
            assert!(file.release);
            assert_eq!(file.label, "Pack 1.2.0");
            assert_eq!(url, format!("https://edge.forgecdn.net/files/9001/pack.zip"));
            assert_eq!(
                (file.sha1.as_deref(), file.size),
                (Some(c12_sha1(bytes).as_str()), bytes.len() as u64)
            );
        });
        if crate::curseforge_key::builtin_cf_key().is_none() {
            crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", "").unwrap();
            let error = crate::curseforge::CfSession::new(&state, None)
                .err()
                .expect("no key must refuse the session");
            assert_eq!(error, "请先在设置中保存你自己申请的 CurseForge API Key；不会使用其它启动器的 Key。");
            assert_eq!(api.count(), 15, "no request is made without a key");
        }
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn c12_only_newer_releases_are_listed() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let (state, _) = shared_export_fixture(&root);
        let state = Arc::new(state);
        c12_save_key(&state);
        let bytes = b"release bytes".as_slice();
        let page = |_project: u64, files: Vec<Value>| c12_json(json!({"data": files}));
        let newer = c12_file(500, 510, "release-510.zip", bytes, "2026-02-05T00:00:00Z");
        let mut beta = c12_file(500, 511, "beta-511.zip", bytes, "2026-02-06T00:00:00Z");
        beta["releaseType"] = json!(2);
        let mut alpha = c12_file(500, 512, "alpha-512.zip", bytes, "2026-02-07T00:00:00Z");
        alpha["releaseType"] = json!(3);
        let mut server = c12_file(500, 513, "server-513.zip", bytes, "2026-02-08T00:00:00Z");
        server["isServerPack"] = json!(true);
        let installed = c12_file(500, 509, "release-509.zip", bytes, "2026-02-01T00:00:00Z");
        let older = c12_file(500, 508, "release-508.zip", bytes, "2026-01-01T00:00:00Z");
        let api = RangeServer::new(vec![
            // A page holding the installed file stops the scan.
            c12_json(json!({"data": c12_project(500, 4471, "Pack 500", true)})),
            page(500, vec![newer, beta, alpha, server, installed, older]),
            // The installed file is gone: every release counts.
            c12_json(json!({"data": c12_project(501, 4471, "Pack 501", true)})),
            page(
                501,
                vec![
                    c12_file(501, 521, "release-521.zip", bytes, "2026-03-02T00:00:00Z"),
                    c12_file(501, 520, "release-520.zip", bytes, "2026-03-01T00:00:00Z"),
                ],
            ),
            Scripted::status(404),
            // No installed version: every release the install would accept.
            c12_json(json!({"data": c12_project(502, 4471, "Pack 502", true)})),
            page(
                502,
                vec![
                    c12_file(502, 531, "release-531.zip", bytes, "2026-04-02T00:00:00Z"),
                    {
                        let mut beta = c12_file(502, 532, "beta-532.zip", bytes, "2026-04-03T00:00:00Z");
                        beta["releaseType"] = json!(2);
                        beta
                    },
                    {
                        let mut no_sha1 = c12_file(502, 533, "release-533.zip", bytes, "2026-04-04T00:00:00Z");
                        no_sha1["hashes"] = json!([]);
                        no_sha1
                    },
                    c12_file(502, 534, "release-534.tar", bytes, "2026-04-05T00:00:00Z"),
                    {
                        let mut empty = c12_file(502, 535, "release-535.zip", bytes, "2026-04-06T00:00:00Z");
                        empty["fileLength"] = json!(0);
                        empty
                    },
                    {
                        let mut long = c12_file(502, 536, "release-536.zip", bytes, "2026-04-07T00:00:00Z");
                        long["displayName"] = json!("x".repeat(257));
                        long
                    },
                    c12_file(502, 537, "RELEASE-537.ZIP", bytes, "2026-04-08T00:00:00Z"),
                    {
                        let mut named = c12_file(502, 538, "release-538.zip", bytes, "2026-04-09T00:00:00Z");
                        named["displayName"] = json!("y".repeat(256));
                        named
                    },
                    {
                        let mut huge = c12_file(502, 539, "release-539.zip", bytes, "2026-04-10T00:00:00Z");
                        huge["fileLength"] = json!(MAX_ARCHIVE_BYTES + 1);
                        huge
                    },
                    {
                        let mut largest = c12_file(502, 540, "release-540.zip", bytes, "2026-04-11T00:00:00Z");
                        largest["fileLength"] = json!(MAX_ARCHIVE_BYTES);
                        largest
                    },
                ],
            ),
        ]);
        let _endpoints = c12_endpoints(&state, &api);
        block_on(async {
            let (newer, missing) = curseforge_pack_versions(&state, 500, Some(509)).await.unwrap();
            assert!(!missing);
            assert_eq!(newer.len(), 1, "{:?}", newer.iter().map(|version| &version.id).collect::<Vec<_>>());
            assert_eq!(newer[0].id, "510");
            assert_eq!(newer[0].name, "Release 510");
            assert_eq!(newer[0].version_number, "Release 510");
            assert_eq!(newer[0].game_versions, ["1.21.1"]);
            assert_eq!(newer[0].loaders, ["fabric"]);
            assert_eq!(newer[0].date_published, "2026-02-05T00:00:00Z");
            assert_eq!(newer[0].size, bytes.len() as u64);

            let (all, missing) = curseforge_pack_versions(&state, 501, Some(599)).await.unwrap();
            assert!(missing, "a 404 on the installed file means it is gone");
            assert_eq!(all.iter().map(|version| version.id.as_str()).collect::<Vec<_>>(), ["521", "520"]);

            let (all, missing) = curseforge_pack_versions(&state, 502, None).await.unwrap();
            assert!(!missing);
            assert_eq!(
                all.iter().map(|version| version.id.as_str()).collect::<Vec<_>>(),
                ["540", "538", "537", "531"],
                "no beta and nothing the install refuses (no SHA-1, not .zip, empty, over 2 GiB, a name over 256 bytes); \
                 a .ZIP, a 256-byte name and exactly 2 GiB are accepted"
            );
        });
        assert_eq!(api.count(), 7);
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn c12_the_version_list_reads_pages_until_the_installed_file() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let (state, _) = shared_export_fixture(&root);
        let state = Arc::new(state);
        c12_save_key(&state);
        let bytes = b"paged bytes".as_slice();
        let release = |id: u64| {
            let minutes = id - 6990;
            let date = format!("2026-05-01T{:02}:{:02}:00Z", minutes / 60, minutes % 60);
            c12_file(600, id, &format!("release-{id}.zip"), bytes, &date)
        };
        // Page one: 50 newer releases in no particular order. Page two, also
        // full: 48 newer ones, the installed file and an older one.
        let first = (0..50u64).map(|n| release(7048 + (n * 37) % 50)).collect::<Vec<_>>();
        let mut second = (7000..7048u64).map(release).collect::<Vec<_>>();
        second.push(release(6999));
        second.push(release(6998));
        let api = RangeServer::new(vec![
            c12_json(json!({"data": c12_project(600, 4471, "Pack 600", true)})),
            c12_json(json!({"data": first})),
            c12_json(json!({"data": second})),
            c12_json(json!({"data": [release(6990)]})),
        ]);
        let _endpoints = c12_endpoints(&state, &api);
        let (newer, missing) = block_on(curseforge_pack_versions(&state, 600, Some(6999))).unwrap();
        assert!(!missing);
        let expected = (7000..7098u64).rev().map(|id| id.to_string()).collect::<Vec<_>>();
        assert_eq!(newer.iter().map(|version| version.id.clone()).collect::<Vec<_>>(), expected, "newest first, none older");
        assert_eq!(api.count(), 3, "the page holding the installed file is the last one read");
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/600/files?pageSize=50&index=0"));
        assert_eq!(api.header(2, ":path").as_deref(), Some("/mods/600/files?pageSize=50&index=50"));
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn c12_origin_matches_only_its_own_manifest() {
        let modrinth = PackOrigin::Modrinth {
            project_id: "pack".into(),
            version_id: "v1".into(),
            version_number: "1.0".into(),
        };
        let curseforge = PackOrigin::Curseforge {
            project_id: 1,
            file_id: 2,
            version_number: "1.0".into(),
        };
        assert!(modrinth.matches_archive(true, false));
        assert!(!modrinth.matches_archive(false, true));
        assert!(modrinth.matches_archive(true, true), "a Modrinth index wins when both exist");
        assert!(curseforge.matches_archive(false, true));
        assert!(!curseforge.matches_archive(true, true), "a Modrinth index wins when both exist");
        assert!(!curseforge.matches_archive(true, false));
        assert!(!curseforge.matches_archive(false, false));
    }

    #[test]
    fn c12_curseforge_install_orders_its_guards_and_wraps_requests() {
        let source = crate::storage::executable_source(include_str!("modpacks.rs"));
        let body = |name: &str| {
            let (_, rest) = source.split_once(name).unwrap();
            rest.split_once("\n}").unwrap().0.to_owned()
        };
        let command = body("pub async fn install_curseforge_modpack(");
        let lock = command.find("state.operation.lock().await").unwrap();
        let project = command.find("crate::curseforge::project_id(&project_id)?").unwrap();
        let range = command.find("if file_id == 0 || file_id > u32::MAX as u64").unwrap();
        assert!(project < lock && range < lock);
        assert!(lock < command.find("begin_recorded(").unwrap());
        let body_call = command.find("install_curseforge_modpack_body(").unwrap();
        assert!(command.find("begin_recorded(").unwrap() < body_call);
        let forget = "forget_retry_when_kept(&state, &task, &result);";
        assert!(body_call < command.find(forget).unwrap());
        assert!(command.find(forget).unwrap() < command.find(".finish_with_result(&task,").unwrap());
        assert!(command.contains("request_ledger"), "the CurseForge install is guarded");
        assert!(command.contains("result.map_err(crate::errors::expected)"));
        let queued = body("pub(crate) async fn run_queued_curseforge_modpack(");
        let run = queued.find(".run_queued(&state.operation, &task,").unwrap();
        assert!(run < queued.find("install_curseforge_modpack_body(").unwrap());
        assert!(queued.find("install_curseforge_modpack_body(").unwrap() < queued.find(forget).unwrap());
        let shared = body("async fn install_curseforge_modpack_body(");
        let guard = shared
            .find("crate::minecraft::require_install_root_stopped(&state, &state.snapshot()?.config)?;")
            .unwrap();
        let project = shared.find("crate::curseforge::project_id(project_id)?").unwrap();
        let range = shared.find("if file_id == 0 || file_id > u32::MAX as u64").unwrap();
        assert!(project < guard && range < guard, "the journal's ids are checked before the guard");
        let session = shared.find("crate::curseforge::CfSession::new(state, None)?").unwrap();
        assert!(guard < session);
        assert!(session < shared.find("curseforge_pack_file(").unwrap());
        let sweep = shared.find("sweep_pack_downloads(&directory,").unwrap();
        let remove = shared.find("let _downloaded = RemoveOnDrop(archive.clone());").unwrap();
        let fetch = shared.find("fetch_verified(").unwrap();
        let import = shared.find("import_inner(").unwrap();
        assert!(sweep < remove && remove < fetch && fetch < import);
        let pack_file = body("async fn curseforge_pack_file(");
        for call in ["crate::curseforge::pack_project(", "crate::curseforge::pack_file("] {
            let at = pack_file.find(call).unwrap();
            assert!(
                pack_file[..at].ends_with("crate::curseforge::in_task(state, "),
                "{call} must be raced against its task's cancel"
            );
        }
        let versions = body("async fn curseforge_pack_versions(");
        assert!(!versions.contains("in_task("), "the update check is not a task");
        let flat = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat(&shared[import..]).contains(
                "Some(PackOrigin::Curseforge { project_id, file_id, version_number: file.label, }),"
            ),
            "the online install records its source: the checked ids and the file's label"
        );
        let list = flat(&body("pub async fn list_curseforge_modpack_versions("));
        assert!(list.contains("let project_id = crate::curseforge::project_id(&project_id)?;"));
        assert!(list.contains("Ok(curseforge_pack_versions(&state, project_id, None).await?.0)"), "the install list has no installed file");
    }

    #[test]
    fn u0256_a_modpack_failure_that_kept_files_is_not_offered_again() {
        let root = test_root();
        let state = LauncherState::test_fixture(root.join("profile"), Default::default(), crate::storage::test_client());
        let request = crate::downloads::RetryRequest::ModrinthModpack {
            project_id: "pack".into(),
            modpack_version_id: "v1".into(),
            name: None,
            include_optional: false,
        };
        let cases = [
            (format!("{PACK_STAGE_KEPT} C:\\stage：denied"), false),
            (format!("{PACK_FILES_KEPT} C:\\pack，登记失败：busy"), false),
            ("整合包文件下载失败（HTTP 503）".to_owned(), true),
        ];
        for (error, retryable) in cases {
            let task = state.control.begin_recorded("modpack", "pack", "安装 Modrinth 整合包", None, request.clone()).unwrap();
            let result: Result<(), String> = Err(error.clone());
            forget_retry_when_kept(&state, &task, &result);
            state.control.finish(&task, Some(&error));
            let row = state.control.list().into_iter().find(|job| job.id == task).unwrap();
            assert_eq!(row.retryable, retryable, "{error}");
        }
        // The real messages start with these constants.
        let source = crate::storage::executable_source(include_str!("modpacks.rs"));
        assert!(source.contains("format!(\"{PACK_STAGE_KEPT} {}：{error}\", kept.display())"));
        assert!(source.contains("format!(\"{PACK_FILES_KEPT} {}，登记失败：{e}\", final_dir.display())"));
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn install_modrinth_modpack_duplicate_request_creates_one_job() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            root.join("profile"),
            Default::default(),
            crate::storage::test_client(),
        ));
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let gate = Arc::new(tokio::sync::Notify::new());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let first = {
                let state = state.clone();
                let calls = calls.clone();
                let gate = gate.clone();
                async move {
                    run_modrinth_modpack_command(
                        &state,
                        Some("request-1"),
                        "project".into(),
                        "version".into(),
                        None,
                        false,
                        async move {
                            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let _ = started_tx.send(());
                            gate.notified().await;
                            Ok(PackImportResult {
                                instance: Instance { id: "pack-instance".into(), ..Default::default() },
                                downloaded: 1,
                                skipped_optional: 0,
                                warnings: Vec::new(),
                            })
                        },
                    )
                    .await
                }
            };
            let second = {
                let state = state.clone();
                let calls = calls.clone();
                async move {
                    run_modrinth_modpack_command(
                        &state,
                        Some("request-1"),
                        "project".into(),
                        "version".into(),
                        None,
                        false,
                        async move {
                            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            Ok(PackImportResult {
                                instance: Instance { id: "pack-instance".into(), ..Default::default() },
                                downloaded: 2,
                                skipped_optional: 0,
                                warnings: Vec::new(),
                            })
                        },
                    )
                    .await
                }
            };
            let release = async {
                started_rx.await.unwrap();
                gate.notify_one();
            };
            let (first, second, ()) = futures_util::future::join3(first, second, release).await;
            let first = first.expect("the first install succeeds");
            let second = second.expect("the duplicate returns the first result");
            assert_eq!(second.downloaded, first.downloaded, "the duplicate gets the stored result");
            let third = run_modrinth_modpack_command(
                &state,
                Some("request-1"),
                "project".into(),
                "version".into(),
                None,
                false,
                async {
                    calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Ok(PackImportResult {
                        instance: Instance { id: "pack-instance".into(), ..Default::default() },
                        downloaded: 3,
                        skipped_optional: 0,
                        warnings: Vec::new(),
                    })
                },
            )
            .await
            .expect("the finished result is returned");
            assert_eq!(third.downloaded, first.downloaded);
            let jobs = state
                .control
                .list()
                .into_iter()
                .filter(|job| job.kind == "modpack")
                .count();
            assert_eq!(jobs, 1, "a duplicate request must not create a second job");
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "the install body runs once");
        });
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn a_second_import_of_the_same_name_gets_a_folder_suffix() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let root = holder.path().join("game");
        std::fs::create_dir_all(root.join("versions/Pack")).unwrap();
        let config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            crate::models::Persisted { config: config.clone(), ..Default::default() },
            crate::storage::test_client(),
        );
        assert_eq!(
            import_folder_name(&state, &config, &root, "Pack", "1.21.1").unwrap(),
            "Pack-2",
            "the check looks in <root>/versions, not versions/versions"
        );
        std::fs::create_dir_all(root.join("versions/Pack-2")).unwrap();
        assert_eq!(
            import_folder_name(&state, &config, &root, "Pack", "1.21.1").unwrap(),
            "Pack-3"
        );
    }

    #[test]
    fn c36_startup_sweeps_only_abandoned_one_shot_pack_files() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(holder.path());
        let cache = state.data_dir.join("pack-cache");
        fs::create_dir_all(&cache).unwrap();
        let part = || cache.join(format!(".pack-download-{}.part", uuid::Uuid::new_v4()));
        let abandoned = part();
        let active = part();
        let unrelated = cache.join(".pack-download-not-a-uuid.part");
        let verified = cache.join("pack.bin");
        for path in [&abandoned, &active, &unrelated, &verified] {
            fs::write(path, b"pack").unwrap();
            instances::make_directory_old(path);
        }
        let downloading = part();
        let writer = crate::download_io::DownloadPart::create_locked(downloading.clone()).unwrap();
        instances::make_directory_old(&downloading);
        let lock = fs::OpenOptions::new().write(true).open(&active).unwrap();
        lock.lock().unwrap();
        cleanup_stale_pack_staging(&state);
        assert!(!abandoned.exists());
        assert!(active.exists() && unrelated.exists() && verified.exists());
        drop(lock);
        cleanup_stale_pack_staging(&state);
        assert!(downloading.exists());
        drop(writer);
        assert!(!active.exists());
    }

    #[test]
    fn c07_an_import_passes_over_the_path_of_a_parked_restore() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let root = holder.path().join("game");
        std::fs::create_dir_all(root.join("versions")).unwrap();
        let config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        let parked = Instance {
            id: "parked".into(),
            name: "Pack".into(),
            version_id: "Pack".into(),
            kind: "version".into(),
            game_folder: config.game_directory.clone(),
            game_directory: root.join("versions/Pack").to_string_lossy().into_owned(),
            isolated: true,
            ..Instance::default()
        };
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            crate::models::Persisted {
                config: config.clone(),
                instances: vec![parked.clone()],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        // A restore of versions/Pack stopped with the folder parked elsewhere.
        let folder = state.data_dir.join("instance-backups/parked");
        std::fs::create_dir_all(&folder).unwrap();
        let identity = serde_json::json!({ "id": uuid::Uuid::new_v4(), "manifestSha256": "0" });
        let intent = serde_json::json!({
            "token": uuid::Uuid::new_v4(),
            "kind": "backup",
            "before": parked,
            "after": parked,
            "original": identity,
            "selected": identity,
        });
        std::fs::write(folder.join("restore-in-progress.json"), intent.to_string()).unwrap();
        assert_eq!(import_folder_name(&state, &config, &root, "Pack", "1.21.1").unwrap(), "Pack-2");
    }

    #[test]
    fn n9_imports_refuse_an_official_version_folder_name() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let root = holder.path().join("game");
        std::fs::create_dir_all(root.join("versions")).unwrap();
        let config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            crate::models::Persisted { config: config.clone(), ..Default::default() },
            crate::storage::test_client(),
        );
        cache_official_import_name(&state);
        let error = import_folder_name(&state, &config, &root, "1.19.4", "1.21.1").unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "instance.officialVersionName");
    }

    fn cache_official_import_name(state: &LauncherState) {
        let manifest = serde_json::json!({
            "latest": { "release": "1.19.4", "snapshot": "1.19.4" },
            "versions": [{
                "id": "1.19.4", "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/a/1.19.4.json",
                "sha1": "a".repeat(40)
            }]
        });
        std::fs::write(state.data_dir.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
    }

    #[test]
    fn a_conversion_directory_error_does_not_exhaust_import_names() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(holder.path());
        let config = state.snapshot().unwrap().config;
        let root = Path::new(&config.game_directory);
        fs::write(state.data_dir.join("instance-conversions"), b"not a directory").unwrap();

        // Only the requested name is official. Trying a suffix or UUID would bypass this check.
        cache_official_import_name(&state);
        let error = import_folder_name(&state, &config, root, "1.19.4", "1.21.1").unwrap_err();
        assert_eq!(error, crate::errors::INSTANCE_OFFICIAL_NAME);

        let error = instances::require_version_available(&state, root, "Pack").unwrap_err();
        assert_eq!(import_folder_name(&state, &config, root, "Pack", "1.21.1").unwrap_err(), error);
    }

    #[test]
    fn n2_a_bootstrap_during_an_import_never_deletes_its_stage() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let root = holder.path().join("game");
        std::fs::create_dir_all(root.join("versions")).unwrap();
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = std::sync::Arc::new(LauncherState::test_fixture(
            holder.path().join("data"),
            crate::models::Persisted { config, ..Default::default() },
            crate::storage::test_client(),
        ));
        let mut running = pack_staging_directory(&root).unwrap();
        let running_path = running.path().to_path_buf();
        std::fs::create_dir_all(running.path().join("mods")).unwrap();
        std::fs::write(running.path().join("mods/a.jar"), b"still importing").unwrap();
        running.preserve();

        // An import owns the operation lock while bootstrap is called by a
        // reload. The sweep must skip, not delete the live staging directory.
        let runtime = tokio::runtime::Runtime::new().unwrap();
        {
            let _import = state.operation.try_lock().unwrap();
            runtime.block_on(crate::commands::bootstrap_inner(&state)).unwrap();
        }
        assert!(running_path.join("mods/a.jar").is_file(), "the running import keeps its files");

        // The sweep is once per process: a later reload must not delete a new
        // import either, and must not run the missed sweep retrospectively.
        let mut later = pack_staging_directory(&root).unwrap();
        let later_path = later.path().to_path_buf();
        later.preserve();
        runtime.block_on(crate::commands::bootstrap_inner(&state)).unwrap();
        assert!(later_path.is_dir(), "a second bootstrap does not sweep again");

        // A different process (fresh state) still cleans a leftover stage.
        let mut leftover = pack_staging_directory(&root).unwrap();
        let leftover_path = leftover.path().to_path_buf();
        leftover.preserve();
        drop(leftover);
        let fresh = LauncherState::test_fixture(
            holder.path().join("data2"),
            crate::models::Persisted {
                config: state.snapshot().unwrap().config,
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        cleanup_stale_pack_staging_at_startup(&fresh);
        assert!(!leftover_path.exists(), "the startup sweep removes abandoned stages");
        assert_eq!(std::fs::read(running_path.join("mods/a.jar")).unwrap(), b"still importing");
        assert!(later_path.is_dir(), "another profile cannot sweep a live stage");

        // L5: the sweep deletes folders, so it runs on the blocking pool and
        // never on the async thread that drives bootstrap.
        let driver = std::thread::current().id();
        let single = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        single.block_on(crate::commands::bootstrap_inner(&state)).unwrap();
        let swept_on: Vec<_> = SWEEP_THREADS
            .lock()
            .unwrap()
            .iter()
            .filter(|(directory, _)| *directory == state.data_dir)
            .map(|(_, thread)| *thread)
            .collect();
        assert_eq!(swept_on.len(), 3, "one sweep call per bootstrap");
        assert!(swept_on.iter().all(|thread| *thread != driver), "never on the async driver thread");
    }

    #[test]
    fn copy_sweep_requires_the_lock_or_an_old_unlocked_legacy_name() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let state = import_fixture(holder.path());
        let parent = holder.path().join("game").join(PACK_STAGING_DIRECTORY);
        let path = || parent.join(format!(".copy-{}", uuid::Uuid::new_v4()));
        let mut running = instances::StagingDirectory::create_locked(path()).unwrap();
        let live = running.path().to_owned();
        let old = path();
        let fresh = path();
        let other = parent.join(".copy-user");
        for dir in [&old, &fresh, &other] {
            fs::create_dir(dir).unwrap();
        }
        for dir in [&live, &old, &other] {
            instances::make_directory_old(dir);
        }
        cleanup_stale_pack_staging(&state);
        assert!(live.is_dir() && fresh.is_dir() && other.is_dir());
        assert!(!old.exists());
        running.preserve();
        drop(running);
        cleanup_stale_pack_staging(&state);
        assert!(!live.exists() && !live.with_extension("lock").exists());
    }

    #[test]
    fn pack_staging_lives_outside_versions_and_is_cleaned_at_startup() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let root = holder.path().join("game");
        std::fs::create_dir_all(root.join("versions/Pack")).unwrap();
        let mut stage = pack_staging_directory(&root).unwrap();
        let staged = stage.path().to_path_buf();
        assert!(
            staged.starts_with(root.join(PACK_STAGING_DIRECTORY)),
            "{}",
            staged.display()
        );
        assert!(!staged.starts_with(root.join("versions")), "never inside versions/");
        stage.preserve();
        drop(stage);
        let keep = root.join(PACK_STAGING_DIRECTORY).join("notes.txt");
        std::fs::write(&keep, b"not ours").unwrap();
        let restore = root.join(PACK_STAGING_DIRECTORY).join(".restore-active");
        let previous = root.join(PACK_STAGING_DIRECTORY).join(".before-restore-active");
        std::fs::create_dir_all(&restore).unwrap();
        std::fs::create_dir_all(&previous).unwrap();
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            crate::models::Persisted { config, ..Default::default() },
            crate::storage::test_client(),
        );
        cleanup_stale_pack_staging(&state);
        assert!(!staged.exists(), "an interrupted import leaves no stage");
        assert!(keep.is_file(), "a file we do not own is kept");
        assert!(restore.is_dir() && previous.is_dir(), "restore staging is durable, not disposable");
        assert!(root.join("versions/Pack").is_dir());
    }

    #[test]
    fn l3_a_stage_that_could_not_be_published_survives_the_startup_sweep() {
        let holder = instances::StagingDirectory::create(test_root()).unwrap();
        let root = holder.path().join("game");
        // The target already holds a non-empty folder, so the final rename of
        // the finished stage fails exactly as a locked or taken target would.
        std::fs::create_dir_all(root.join("versions/Pack/mods")).unwrap();
        let mut stage = pack_staging_directory(&root).unwrap();
        std::fs::write(stage.path().join("Pack.json"), b"{}").unwrap();
        std::fs::create_dir_all(stage.path().join("mods")).unwrap();
        std::fs::write(stage.path().join("mods/a.jar"), b"mod").unwrap();
        let (kept, _error) = publish_stage(&mut stage, &root.join("versions/Pack")).unwrap_err();
        drop(stage);
        assert!(kept.join("mods/a.jar").is_file(), "the complete stage is kept: {}", kept.display());
        assert!(
            kept.file_name().unwrap().to_string_lossy().starts_with(KEPT_STAGE_PREFIX),
            "{}",
            kept.display()
        );
        // A stage that could not even be renamed is kept by its marker.
        let mut marked = pack_staging_directory(&root).unwrap();
        marked.preserve();
        std::fs::write(marked.path().join(KEPT_STAGE_MARKER), b"").unwrap();
        let marked_path = marked.path().to_owned();
        drop(marked);
        let abandoned = pack_staging_directory(&root).unwrap();
        let abandoned_path = abandoned.path().to_path_buf();
        let mut abandoned = abandoned;
        abandoned.preserve();
        drop(abandoned);
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            crate::models::Persisted { config, ..Default::default() },
            crate::storage::test_client(),
        );
        cleanup_stale_pack_staging_at_startup(&state);
        assert!(kept.join("mods/a.jar").is_file(), "the folder the message names is still there");
        assert!(marked_path.is_dir(), "a marked stage is kept too");
        assert!(!abandoned_path.exists(), "an abandoned stage is still swept");
        assert!(root.join("versions/Pack/mods").is_dir(), "the taken target is untouched");
    }

    fn cache_bin(cache: &Path, key: &str) -> PathBuf {
        cache.join(format!("{:x}.bin", Sha1::digest(key.as_bytes())))
    }

    fn set_cache_used(path: &Path, when: std::time::SystemTime) {
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(when).unwrap();
    }

    #[test]
    fn a_cache_hit_refreshes_last_use_and_survives_the_sweep() {
        let root = test_root();
        let state = import_fixture(&root);
        let cache_dir = state.data_dir.join("pack-cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let bytes = b"cached modpack file";
        let sha512 = format!("{:x}", Sha512::digest(bytes));
        let cache = cache_dir.join(format!("{sha512}.bin"));
        fs::write(&cache, bytes).unwrap();
        set_cache_used(&cache, std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60));
        let expected = BTreeMap::from([("sha512".to_owned(), sha512.clone())]);
        let target = root.join("game/versions/Pack/mods/a.jar");
        let receipt = block_on(fetch_verified(&state, &[], &target, bytes.len() as u64, &expected)).unwrap();
        assert_eq!(receipt.size, bytes.len() as u64);
        assert_eq!(fs::read(&target).unwrap(), bytes);
        let modified = fs::metadata(&cache).unwrap().modified().unwrap();
        let refreshed = std::time::SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age < Duration::from_secs(60));
        assert!(refreshed, "a cache hit refreshes the modified time");
        cleanup_stale_pack_staging(&state);
        assert!(cache.is_file(), "the sweep keeps the file the cache hit just used");
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_cache_sweep_removes_old_files_and_keeps_recent_ones() {
        let root = test_root();
        let state = import_fixture(&root);
        let cache_dir = state.data_dir.join("pack-cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let old = cache_bin(&cache_dir, "old");
        let recent = cache_bin(&cache_dir, "recent");
        fs::write(&old, b"old").unwrap();
        fs::write(&recent, b"recent").unwrap();
        let now = std::time::SystemTime::now();
        set_cache_used(&old, now - Duration::from_secs(31 * 24 * 60 * 60));
        set_cache_used(&recent, now - Duration::from_secs(29 * 24 * 60 * 60));
        cleanup_stale_pack_staging(&state);
        assert!(!old.exists(), "a cached file unused for over 30 days is removed");
        assert!(recent.is_file(), "a cached file used within 30 days stays");
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_cache_sweep_skips_other_names_parts_folders_and_links() {
        let root = test_root();
        let state = import_fixture(&root);
        let cache_dir = state.data_dir.join("pack-cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let removed = cache_bin(&cache_dir, "removed");
        let plain = cache_dir.join("notes.bin");
        let other_extension = cache_dir.join(format!("{:x}.txt", Sha1::digest(b"other")));
        let folder = cache_bin(&cache_dir, "folder");
        let parts = cache_dir.join(".parts");
        let part = parts.join("keep.part");
        fs::write(&removed, b"removed").unwrap();
        fs::write(&plain, b"user").unwrap();
        fs::write(&other_extension, b"user").unwrap();
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&parts).unwrap();
        fs::write(&part, b"part").unwrap();
        let outside_dir = root.join("outside");
        fs::create_dir_all(&outside_dir).unwrap();
        let outside = outside_dir.join("keep.bin");
        fs::write(&outside, b"keep").unwrap();
        let link = cache_bin(&cache_dir, "link");
        #[cfg(windows)]
        let mut junction = None;
        #[cfg(windows)]
        match std::os::windows::fs::symlink_file(&outside, &link) {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(1314) => {
                let target = root.join("linked-target");
                fs::create_dir(&target).unwrap();
                fs::write(target.join("keep.bin"), b"behind link").unwrap();
                let status = std::process::Command::new("cmd")
                    .args(["/D", "/C", "mklink", "/J"])
                    .arg(link.to_string_lossy().replace('/', r"\"))
                    .arg(target.to_string_lossy().replace('/', r"\"))
                    .status()
                    .unwrap();
                assert!(status.success(), "creating the junction failed");
                junction = Some(link.clone());
            }
            Err(error) => panic!("creating the file symlink failed: {error}"),
        }
        #[cfg(not(windows))]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
        for path in [&removed, &plain, &other_extension, &part, &outside] {
            set_cache_used(path, old);
        }
        instances::make_directory_old(&folder);
        instances::make_directory_old(&parts);
        cleanup_stale_pack_staging(&state);
        assert!(!removed.exists(), "the sweep still removes a matching unused entry");
        assert!(plain.is_file(), "a non-hash name is left alone");
        assert!(other_extension.is_file(), "a non-.bin name is left alone");
        assert!(folder.is_dir(), "a folder named like a cache entry is left alone");
        assert!(part.is_file() && parts.is_dir(), ".parts and its files are left alone");
        assert_eq!(fs::read(&outside).unwrap(), b"keep");
        assert!(fs::symlink_metadata(&link).is_ok(), "a link named like a cache entry is left alone");
        #[cfg(windows)]
        if let Some(link) = junction {
            let _ = fs::remove_dir(&link);
        }
        drop(state);
        cleanup(&root);
    }

    #[cfg(windows)]
    #[test]
    fn pack_cache_sweep_keeps_a_file_held_open() {
        let root = test_root();
        let state = import_fixture(&root);
        let cache_dir = state.data_dir.join("pack-cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let held_path = cache_bin(&cache_dir, "held");
        let writing_path = cache_bin(&cache_dir, "writing");
        let free_path = cache_bin(&cache_dir, "free");
        let old = std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60);
        for path in [&held_path, &writing_path, &free_path] {
            fs::write(path, b"cached").unwrap();
            set_cache_used(path, old);
        }
        let reader = fs::OpenOptions::new().read(true).open(&held_path).unwrap();
        let writer = fs::OpenOptions::new().write(true).open(&writing_path).unwrap();
        cleanup_stale_pack_staging(&state);
        assert!(held_path.is_file(), "a file another process has open stays");
        assert!(writing_path.is_file(), "a file being written stays");
        assert!(!free_path.exists(), "an unused unlocked old entry is removed");
        drop(reader);
        drop(writer);
        cleanup_stale_pack_staging(&state);
        assert!(!held_path.exists() && !writing_path.exists(), "released files are swept next time");
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_cache_sweep_does_not_run_under_the_pack_lock() {
        let root = test_root();
        let state = import_fixture(&root);
        let cache_dir = state.data_dir.join("pack-cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let old = cache_bin(&cache_dir, "locked-out");
        fs::write(&old, b"old").unwrap();
        set_cache_used(&old, std::time::SystemTime::now() - Duration::from_secs(31 * 24 * 60 * 60));
        let held = state.operation.try_lock().unwrap();
        cleanup_stale_pack_staging(&state);
        assert!(old.is_file(), "the cache sweep must not run while an install holds the lock");
        drop(held);
        cleanup_stale_pack_staging(&state);
        assert!(!old.exists(), "the sweep runs once the lock is free");
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn pack_cache_sweep_removes_the_oldest_above_the_size_cap() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let cache_dir = root.join("pack-cache");
        fs::create_dir_all(&cache_dir).unwrap();
        let now = std::time::SystemTime::now();
        let paths: Vec<PathBuf> = ["oldest", "older", "newer", "newest"]
            .iter()
            .map(|label| cache_bin(&cache_dir, label))
            .collect();
        for (index, path) in paths.iter().enumerate() {
            fs::write(path, vec![0u8; 100]).unwrap();
            let used = now - Duration::from_secs(60 * (4 - index as u64));
            set_cache_used(path, used);
        }
        sweep_pack_cache_directory(
            &cache_dir,
            now,
            Duration::from_secs(30 * 24 * 60 * 60),
            250,
        );
        assert!(!paths[0].exists(), "the least recently used entry goes first");
        assert!(!paths[1].exists(), "the next oldest goes until the total fits");
        assert!(paths[2].is_file() && paths[3].is_file(), "the newer entries stay under the cap");
        cleanup(&root);
    }
}
