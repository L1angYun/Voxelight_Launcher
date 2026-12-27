//! Fetching the files of a modpack, resuming them, and keeping their cache small.

use crate::{
    managed_pack::{LockedPackFile, MAX_ARCHIVE_BYTES, hashes_controlled, valid_hash},
    state::LauncherState,
    storage::{checked_absolute, safe_join},
};
use futures_util::StreamExt;
use sha1::Sha1;
use sha2::{Digest, Sha512};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, time::Duration};
use tokio::io::AsyncWriteExt;

pub(crate) const MAX_PACK_BYTES: u64 = 8 * 1024 * 1024 * 1024;

pub(crate) fn allowed_download(value: &str) -> Result<reqwest::Url, String> {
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
pub(crate) fn client(state: &LauncherState, download: bool) -> Result<reqwest::Client, String> {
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
    crate::state::for_state_builder(state, builder)?
        .build()
        .map_err(|_| "无法创建整合包网络客户端".into())
}

/// Marks a cache hit as used so the startup sweep keeps it for another 30 days.
pub(crate) fn touch_cache_file(path: &Path) {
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

pub(crate) struct RemoveOnDrop(pub(crate) PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Earlier versions kept every downloaded `<uuid>.mrpack`. Remove such files
/// once they are older than `min_age`; a younger one may still be importing in
/// another launcher that shares this data directory.
pub(crate) fn sweep_pack_downloads(directory: &Path, min_age: std::time::Duration) {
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
pub(crate) async fn staged_receipt(
    control: &crate::downloads::DownloadControl,
    target: &Path,
    downloaded: bool,
    matches: impl Fn(&(String, String, u64)) -> bool,
) -> Result<VerifiedPackFile, String> {
    let path = target.to_owned();
    let checkpoint = control.blocking_checkpoint();
    let checked = tokio::task::spawn_blocking(move || {
        let mut sha256 = sha2::Sha256::new();
        let values = hashes_controlled(&path, &checkpoint, Some(&mut sha256))?;
        Ok::<_, String>((values, format!("{:x}", sha256.finalize())))
    }).await.map_err(|e| e.to_string()).and_then(|result| result);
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

pub(crate) struct VerifiedPackFile {
    pub(crate) downloaded: bool,
    sha1: String,
    pub(crate) sha512: String,
    pub(crate) sha256: String,
    pub(crate) size: u64,
}

impl VerifiedPackFile {
    fn receipt(downloaded: bool, (sha1, sha512, size): (String, String, u64)) -> Self {
        Self { downloaded, sha1, sha512, sha256: String::new(), size }
    }

    pub(crate) fn lock_entry(self, path: String) -> LockedPackFile {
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

pub(crate) async fn fetch_verified(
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
    let cached = if cache.is_file() {
        let path = cache.clone();
        let checkpoint = state.control.blocking_checkpoint();
        Some(tokio::task::spawn_blocking(move || hashes_controlled(&path, &checkpoint, None))
            .await.map_err(|e| e.to_string())??)
    } else {
        None
    };
    if cached.filter(&matches).is_some() {
        touch_cache_file(&cache);
        return stage_copy(&state.control, &cache, target, false, &matches).await;
    }
    crate::disk_space::require_import_space(size, crate::disk_space::available_space(&cache_root))?;
    let network = client(&state, true)?;
    // Parts of 1 MiB or more continue across attempts, cancels and restarts
    // (U0266); a part held by another download falls back to a part of our own.
    let parts = crate::part_store::PartStore::new(cache_root.join(".parts"));
    let key = if size >= crate::part_store::RESUME_MIN {
        match (sha512, sha1) {
            (Some(hex), _) => crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, hex, size),
            (None, Some(hex)) => crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, hex, size),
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
    stage_copy(&state.control, &cache, target, true, &matches).await
}

/// Every try of one modpack file at one URL, including tries that continued its part.
pub(crate) const MAX_PACK_FILE_TRIES: usize = 12;

/// One modpack file on its way into the content-addressed cache.
pub(crate) struct PackFileDownload<'a> {
    pub(crate) network: &'a reqwest::Client,
    pub(crate) parts: &'a crate::part_store::PartStore,
    pub(crate) key: Option<&'a crate::part_store::PartKey>,
    pub(crate) cache_root: &'a Path,
    pub(crate) cache: &'a Path,
    pub(crate) size: u64,
}

impl PackFileDownload<'_> {
    /// Brings the verified file into the cache from `urls`. As for game files:
    /// a try that continued the part is free, a stall and a discarded part get
    /// one more try at the same URL, tries per URL are capped, and bytes an
    /// earlier URL wrote are not thrown away for another origin.
    pub(crate) async fn into_cache(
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
            let origin = crate::sources::origin(url);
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
                if protect || !slot.as_ref().is_some_and(crate::part_store::ResumablePart::complete) {
                    let wait = crate::request_pacing::wait_for_origin(&origin, budget);
                    if let Err(failure) = control.during_cancellable_io(wait).await? {
                        last_error = format!("整合包文件下载失败（HTTP {}）", failure.status);
                        break;
                    }
                }
                let before = slot.as_ref().map(crate::part_store::ResumablePart::mark);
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
                    Err(error) if error == crate::errors::network::Error::Authentication.code() => return Err(error),
                    Err(error) => error,
                };
                let after = slot.as_ref().map(crate::part_store::ResumablePart::mark);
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
        slot: &mut Option<crate::part_store::ResumablePart>,
        values: &(String, String, u64),
        matches: &(dyn Fn(&(String, String, u64)) -> bool + Sync),
    ) -> Result<(), String> {
        let part = slot.take().ok_or("下载分片不可用")?;
        if !matches(values) {
            part.discard();
            return Err("整合包文件哈希或大小校验失败".into());
        }
        checked_absolute(self.cache)?;
        crate::part_store::publish_off_task(part, self.cache).await.map_err(|e| e.to_string())
    }
}

/// Where a response came from after redirects; tests pass a local server.
pub(crate) type ResponseCheck = dyn Fn(&reqwest::Response) -> Result<(), String> + Sync;

pub(crate) fn trusted_response(response: &reqwest::Response) -> Result<(), String> {
    allowed_download(response.url().as_str()).map(|_| ())
}

/// One attempt through the resumable part; returns the hashes of the whole part.
pub(crate) async fn fetch_part(
    network: &reqwest::Client,
    url: &reqwest::Url,
    slot: &mut Option<crate::part_store::ResumablePart>,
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
pub(crate) async fn fetch_whole(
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
    let origin = crate::sources::origin(url);
    let _connection = crate::parts::connection(&control).await?;
    // Another request may have been asked to wait while this one waited for its connection.
    if let Some(failure) = crate::request_pacing::cooldown(&origin) {
        return Err(format!("整合包文件下载失败（HTTP {}）", failure.status));
    }
    let response = crate::parts::transfer_response(within_stall(&control, request.send()).await?)
        .map_err(|error| if error == crate::errors::network::Error::Authentication.code() {
            error
        } else {
            "整合包文件下载失败".into()
        })?;
    if !response.status().is_success() {
        // The wait the server asks for holds for every later request to it.
        let failure = crate::request_pacing::HttpFailure::from_response(&response);
        failure.record(&crate::sources::origin(response.url()), Duration::from_millis(500));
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
pub(crate) async fn stage_copy(
    control: &crate::downloads::DownloadControl,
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
    let size = input.metadata().await.map_err(|e| e.to_string())?.len();
    crate::disk_space::require_import_space(size, crate::disk_space::available_space(parent))?;
    crate::download_io::copy_controlled(control, &mut input, part.file()).await?;
    part.file().sync_all().await.map_err(|e| e.to_string())?;
    control.checkpoint().await?;
    part.publish_new(target).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            "整合包目标文件已存在，拒绝覆盖".to_owned()
        } else {
            error.to_string()
        }
    })?;
    staged_receipt(control, target, downloaded, matches).await
}

/// Older launchers did not lock one-shot files. Give them the same grace
/// period as legacy stages, and leave all resumable parts and cache hits alone.
pub(crate) fn sweep_one_shot_downloads(state: &LauncherState) {
    let Ok(cache) = checked_absolute(&state.data_dir.join("pack-cache")) else { return };
    let Ok(entries) = fs::read_dir(cache) else { return };
    for entry in entries.flatten() {
        let owned = entry.file_name().to_str()
            .and_then(|name| name.strip_suffix(".part"))
            .and_then(|stem| crate::staging::stage_token(stem, ".pack-download-")).is_some();
        let path = entry.path();
        if !owned || !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && !crate::storage::linked(&meta))
        {
            continue;
        }
        let Ok(file) = fs::OpenOptions::new().write(true).open(&path) else { continue };
        if file.try_lock().is_ok() && crate::staging::old_stage(&path) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Cached modpack files unused for this long are removed at startup.
pub(crate) const PACK_CACHE_KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The cache is trimmed to this total size, least recently used first.
pub(crate) const PACK_CACHE_CAP: u64 = 1024 * 1024 * 1024;

pub(crate) fn cache_file_name(name: &str) -> bool {
    name.strip_suffix(".bin").is_some_and(|stem| {
        !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

pub(crate) fn ordinary_cache_file(metadata: &fs::Metadata) -> bool {
    metadata.is_file() && !crate::storage::linked(metadata)
}

/// Removes one cache entry only while no other handle has it open. A file a
/// download is copying or writing is skipped; removal failures are ignored.
pub(crate) fn remove_unused_cache_file(path: &Path) -> bool {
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

pub(crate) fn sweep_pack_cache_directory(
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
pub(crate) fn sweep_pack_cache(state: &LauncherState) {
    let Ok(cache) = checked_absolute(&state.data_dir.join("pack-cache")) else { return };
    sweep_pack_cache_directory(
        &cache,
        std::time::SystemTime::now(),
        PACK_CACHE_KEEP,
        PACK_CACHE_CAP,
    );
}
