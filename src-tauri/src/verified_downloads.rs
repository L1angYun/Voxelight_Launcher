//! Downloading a file whose hash or size is known, from the best source that has it.

use crate::{
    metadata_fetch::{LoaderMirrorStage, TransferError, fetch_bytes_candidates_resolved, record_loader_mirror_fallback},
    sources::{download_url_candidates, identity_url, loader_mirror_path, parse_json, resolve_request_url, trusted_url, valid_sha1},
    state::LauncherState, storage::safe_join,
};
use futures_util::StreamExt;
use serde_json::Value;
use sha1::Sha1;
use sha2::Digest;
use std::{path::{Path, PathBuf}, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Debug)]
pub(crate) struct Download {
    pub path: PathBuf,
    pub url: String,
    pub sha1: String,
    pub size: Option<u64>,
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
    file_valid_with_policy(file, DownloadPolicy::Uncapped).await
}

pub(crate) async fn file_valid_with_policy(file: &Download, policy: DownloadPolicy<'_>) -> Result<bool, String> {
    policy.checkpoint().await?;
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
            policy.checkpoint().await?;
            break;
        }
        hash.update(&buffer[..n]);
        #[cfg(test)]
        crate::test_points::at(&file.path, "sha1-chunk");
        policy.checkpoint().await?;
    }
    Ok(format!("{:x}", hash.finalize()) == file.sha1)
}

#[derive(Clone, Copy)]
pub(crate) enum DownloadPolicy<'a> {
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
            Self::Uncapped => crate::part_store::STALL,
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
    fn connections(&self) -> Option<&crate::connections::Connections> {
        match self {
            Self::Foreground(control) => Some(crate::downloads::DownloadControl::connections(control)),
            Self::Preview(_) | Self::Uncapped => None,
        }
    }
}

pub(crate) async fn download_once(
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
    let origin = crate::sources::origin(&request_url);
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
pub(crate) async fn download_resumable(
    client: &reqwest::Client,
    file: &Download,
    url: &str,
    policy: DownloadPolicy<'_>,
    resolver: &(dyn Fn(&str) -> String + Sync),
    slot: &mut Option<crate::part_store::ResumablePart>,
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
    crate::part_store::publish_off_task(part, &file.path)
        .await
        .map_err(|error| format!("保存已校验文件失败：{error}"))
}

/// Where parts for `target` live: under the configured game root or the
/// launcher data directory that holds it, so publishing is a rename on one
/// volume. Other targets keep the one-shot download.
pub(crate) fn part_store_for(state: &LauncherState, file: &Download) -> Option<crate::part_store::PartStore> {
    if !file.size.is_some_and(|size| size >= crate::part_store::RESUME_MIN) || !valid_sha1(&file.sha1) {
        return None;
    }
    // The canonical root, as the install builds its targets from it.
    let game_root = state
        .snapshot()
        .ok()
        .and_then(|snapshot| crate::storage::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
    let folder = part_root_for(game_root, &state.data_dir, &file.path)?;
    if folder != state.data_dir.join(".launcher-temp").join("parts") {
        // Cleaned at startup even after the game directory setting changes.
        crate::part_store::remember(&state.data_dir, &folder);
    }
    Some(crate::part_store::PartStore::new(folder))
}

/// The parts folder for `target`: inside the root (the game root first) that
/// holds it.
pub(crate) fn part_root_for(game_root: Option<PathBuf>, data_dir: &Path, target: &Path) -> Option<PathBuf> {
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

pub(crate) async fn ensure_download_with_source_and_control_resolved_state(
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
pub(crate) async fn ensure_download_with_source_and_control_resolved(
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
pub(crate) async fn ensure_download_with_policy(
    client: Result<&reqwest::Client, String>,
    mirror: Result<Option<&reqwest::Client>, String>,
    file: &Download,
    source: &str,
    policy: DownloadPolicy<'_>,
    resolver: &(dyn Fn(&str) -> String + Sync),
    fallback_data_dir: Option<&Path>,
    loader_install: bool,
    parts: Option<&crate::part_store::PartStore>,
) -> Result<bool, String> {
    if file_valid_with_policy(file, policy).await? {
        return Ok(false);
    }
    // Files of 1 MiB or more continue their part across attempts, cancels and
    // restarts. Without a part (held by another download, or none applies)
    // the file is fetched in one go as before.
    let key = parts
        .and(file.size.filter(|size| *size >= crate::part_store::RESUME_MIN))
        .and_then(|size| crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &file.sha1, size));
    let open_part = || -> Option<crate::part_store::ResumablePart> {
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
            .map(|url| crate::sources::origin(&url))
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
            if protect || !slot.as_ref().is_some_and(crate::part_store::ResumablePart::complete) {
                // Try a different source immediately instead of waiting for this one.
                let budget = if reserve > 0 { Duration::ZERO } else { crate::request_pacing::RETRY_BUDGET };
                if let Err(http) = policy.cancellable(crate::request_pacing::wait_for_origin(&origin, budget)).await? {
                    errors.push(format!("{}：{}", candidate_label(&candidate.url, candidate.mirror), TransferError::Http(http)));
                    break;
                }
            }
            tries += 1;
            let before = slot.as_ref().map(crate::part_store::ResumablePart::mark);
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
            let after = slot.as_ref().map(crate::part_store::ResumablePart::mark);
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
pub(crate) const MAX_DOWNLOAD_TRIES: usize = 12;

/// Whether a download uses the allowlisted client for mirror candidates and logs
/// a rejected mirror: every loader-install download, plus loader hosts anywhere.
pub(crate) fn strict_loader_download(loader_install: bool, url: &str) -> bool {
    loader_install || reqwest::Url::parse(url).ok().is_some_and(|url| {
        loader_mirror_path(url.host_str().unwrap_or_default(), url.path()).is_some()
    })
}

/// Source label and host only, never path or query.
pub(crate) fn candidate_label(url: &str, mirror: bool) -> String {
    let host = reqwest::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_owned)).unwrap_or_default();
    format!("{}（{host}）", if mirror { "镜像" } else { "官方源" })
}

/// Like ensure_download_with_policy, `client` is only needed on a cache miss.
pub(crate) async fn ensure_json_download_with_source_and_control_resolved(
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
