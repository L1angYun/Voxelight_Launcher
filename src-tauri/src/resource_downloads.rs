//! Fetching one file for an instance and checking it.

use crate::{
    errors::resources::MODRINTH_RATE_LIMITED,
    modrinth_api::{ResourceFile, cdn_url},
    resource_catalog::{MAX_RESOURCE_BYTES, ResourceProgress},
    resource_request::ResourceKind, state::LauncherState,
    storage::{safe_join, validate_id},
    version_context::reject_links,
};
use futures_util::StreamExt;
use sha2::{Digest, Sha512};
use std::{fs, io::Read, path::{Path, PathBuf}, time::Duration};
use tokio::io::AsyncWriteExt;

pub(crate) fn file_sha512(path: &Path) -> Result<String, String> {
    resource_sha512(fs::File::open(path).map_err(|_| "无法读取本地资源文件")?)
}

pub(crate) fn resource_sha512(file: fs::File) -> Result<String, String> {
    resource_sha512_checked(file, &|| Ok(()))
}

pub(crate) fn resource_sha512_checked(
    mut file: fs::File, checkpoint: &dyn Fn() -> Result<(), String>,
) -> Result<String, String> {
    let mut hash = Sha512::new();
    let mut bytes = [0_u8; 128 * 1024];
    loop {
        checkpoint()?;
        let count = file
            .read(&mut bytes)
            .map_err(|_| "计算本地资源校验值失败")?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) enum DownloadAttemptError {
    Retry(String),
    Fatal(String),
}

impl From<String> for DownloadAttemptError {
    fn from(message: String) -> Self {
        Self::Fatal(message)
    }
}

impl From<&str> for DownloadAttemptError {
    fn from(message: &str) -> Self {
        Self::Fatal(message.into())
    }
}

/// The parts folder for downloads into `directory`: the one of the configured
/// game root or the launcher data directory that holds it (both are cleaned at
/// startup), so a part is never inside a staged copy and outlives a failed or
/// cancelled install. None when the folder is elsewhere: those files download
/// in one go, as before.
pub(crate) fn resource_parts(state: &LauncherState, directory: &Path) -> Option<crate::part_store::PartStore> {
    let data = state.snapshot().ok()?;
    let game_root = crate::storage::configured_game_root(Path::new(&data.config.game_directory)).ok();
    let root = game_root
        .into_iter()
        .chain(std::iter::once(state.data_dir.clone()))
        .find(|root| root.is_absolute() && crate::storage::directory_tail(directory, root).is_some())?;
    let folder = root.join(".launcher-temp").join("parts");
    if root != state.data_dir {
        // Cleaned at startup even after the game directory setting changes.
        crate::part_store::remember(&state.data_dir, &folder);
    }
    Some(crate::part_store::PartStore::new(folder))
}

/// The message for a failed part transfer: the launcher's own wording for an
/// HTTP status and for what the HTTP library reports in English (a dropped
/// connection, a broken body); the launcher's own messages stay as they are.
pub(crate) fn transfer_message(error: String, source: &str) -> String {
    if error == crate::errors::network::Error::Authentication.code() {
        return error;
    }
    if let Some(rest) = error.strip_prefix("下载失败（HTTP ") {
        return format!("{source} 资源下载失败（HTTP {rest}");
    }
    if error.is_ascii() {
        return format!("{source} 资源下载失败，请检查网络和磁盘空间后重试");
    }
    error
}

/// Whether a part transfer failed with an answer no retry changes: a 4xx
/// status (`crate::parts::classify` words it), except timeouts and rate limits.
pub(crate) fn refused(error: &str) -> bool {
    crate::request_pacing::HttpFailure::from_part(error).is_some_and(|http| http.permanent())
}

/// Tries without progress allowed for one resource file; a try that continued
/// its part is free, up to this many tries in all.
pub(crate) const RESOURCE_FAILURES: u32 = 3;
pub(crate) const RESOURCE_TRIES: u32 = 12;

/// Downloads `file` through its resumable part and moves it into `directory`
/// without replacing anything there. Ok(None): no part could be opened (held
/// by another download, or an unusable parts folder), and the caller
/// downloads in one go.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn download_resumable(
    state: &LauncherState,
    file: &ResourceFile,
    url: &reqwest::Url,
    directory: &Path,
    expected: &str,
    parts: &crate::part_store::Reuse,
    key: &crate::part_store::PartKey,
    client: &reqwest::Client,
    progress: Option<&ResourceProgress>,
) -> Result<Option<PathBuf>, String> {
    // A part that cannot be opened (held by another download, or a parts
    // folder that cannot be used) means the one-go download, as before.
    let open = || parts.store().open(key, file.size).ok().flatten();
    let Some(part) = open() else { return Ok(None) };
    let mut slot = Some(part);
    let origin = crate::sources::origin(url);
    let control = &state.control;
    let untrusted = std::sync::atomic::AtomicBool::new(false);
    let (mut tries, mut failures) = (0, 0);
    let mut last = String::new();
    loop {
        tries += 1;
        state.control.checkpoint().await?;
        if slot.is_none() {
            // A part thrown away for a mismatched range starts again from zero;
            // if it cannot be had now, the tries so far are the answer.
            let Some(part) = open() else { return Err(transfer_message(last, "Modrinth")) };
            slot = Some(part);
        }
        if !slot.as_ref().is_some_and(crate::part_store::ResumablePart::complete) {
            crate::download_io::wait_for_download(control, &origin, MODRINTH_RATE_LIMITED).await?;
        }
        let before = slot.as_ref().map(crate::part_store::ResumablePart::mark);
        let mut hash = Sha512::new();
        // Progress follows the bytes in place (segments land out of order),
        // not the in-order hash.
        let report = |done: u64| {
            if let Some(progress) = progress {
                progress.emit(state, "resource-download", 0, 1, done, file.size, &format!("下载 {}", file.filename));
            }
        };
        let reporting = crate::parts::Reporting { hooks: &control, report: &report };
        let transferred = crate::parts::transfer(
            client.get(url.clone()),
            url,
            &mut slot,
            file.size,
            &reporting,
            &|response| {
                cdn_url(response.url().as_str())
                    .map(|_| ())
                    .inspect_err(|_| untrusted.store(true, std::sync::atomic::Ordering::SeqCst))
            },
            &mut |bytes| hash.update(bytes),
        )
        .await;
        let error = match transferred {
            Ok(()) => {
                let part = slot.take().ok_or("资源下载分片不可用")?;
                if format!("{:x}", hash.finalize()) == expected {
                    reject_links(directory)?;
                    state.control.checkpoint().await?;
                    let checked = safe_join(directory, &file.filename)?;
                    crate::part_store::publish_new_off_task(part, &checked)
                        .await
                        .map_err(|_| "下载期间出现同名文件或无法移入目标目录，已保留原文件，请重新检查资源目录")?;
                    // Back to its part if the stage is not committed.
                    parts.add(key, file.size, &checked);
                    if let Some(progress) = progress {
                        progress.emit(state, "resource-download", 1, 1, file.size, file.size, &format!("已校验 {}", file.filename));
                    }
                    return Ok(Some(checked));
                }
                part.discard();
                "资源 SHA-512 或大小校验失败，未安装该文件".to_string()
            }
            Err(error) => error,
        };
        if let Some(http) = crate::request_pacing::HttpFailure::from_part(&error) {
            http.record(&origin, Duration::from_millis(500 * u64::from(failures + 1)));
        }
        // A cancel ends here; anything else may be tried again.
        state.control.checkpoint().await?;
        if error == crate::part_store::OVERRUN {
            // Bytes from an answer longer than the file are not continued.
            if let Some(part) = slot.take() {
                part.discard();
            }
        }
        let after = slot.as_ref().map(crate::part_store::ResumablePart::mark);
        if !crate::parts::progressed(before.as_ref(), after.as_ref()) {
            failures += 1;
        }
        // No retry changes these answers, as before C9: they end the download.
        let settled = error == crate::errors::network::Error::Authentication.code()
            || refused(&error)
            || error == crate::parts::SIZE_MISMATCH
            || error == crate::part_store::OVERRUN
            || untrusted.load(std::sync::atomic::Ordering::SeqCst);
        if settled || failures >= RESOURCE_FAILURES || tries >= RESOURCE_TRIES {
            return Err(transfer_message(error, "Modrinth"));
        }
        last = error;
        state
            .control
            .during_cancellable_io(tokio::time::sleep(Duration::from_millis(500 * u64::from(failures.max(1)))))
            .await?;
    }
}

pub(crate) fn same_name_error(filename: &str) -> String {
    format!("{}{filename}{}", crate::errors::RESOURCE_SAME_NAME_PREFIX, crate::errors::RESOURCE_SAME_NAME_SUFFIX)
}

pub(crate) async fn download_verified_progress(
    state: &LauncherState,
    file: &ResourceFile,
    directory: &Path,
    parts: Option<&crate::part_store::Reuse>,
    kind: ResourceKind,
    client: reqwest::Client,
    progress: Option<&ResourceProgress>,
) -> Result<PathBuf, String> {
    validate_id(&file.filename)?;
    if !kind.accepts(&file.filename) {
        return Err(format!(
            "资源主文件格式不正确，预期 {} 文件",
            kind.extension()
        ));
    }
    let expected = file.hashes.sha512.to_ascii_lowercase();
    if expected.len() != 128 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("该资源缺少有效的 SHA-512 校验值，已拒绝下载".into());
    }
    if file.size == 0 || file.size > MAX_RESOURCE_BYTES {
        return Err("资源大小无效或超过 1 GiB，请从项目页面手动下载".into());
    }
    let url = cdn_url(&file.url)?;
    if let Some(progress) = progress {
        progress.emit(
            state,
            "resource-download",
            0,
            1,
            0,
            file.size,
            &format!("下载 {}", file.filename),
        );
    }
    reject_links(directory)?;
    fs::create_dir_all(directory).map_err(|_| "无法创建资源目录，请检查目录权限")?;
    reject_links(directory)?;
    let target = safe_join(directory, &file.filename)?;
    if target.exists() {
        if target.is_file()
            && fs::metadata(&target).map_err(|_| "无法读取已有文件")?.len() == file.size
            && file_sha512(&target)? == expected
        {
            if let Some(progress) = progress {
                progress.emit(
                    state,
                    "resource-download",
                    1,
                    1,
                    file.size,
                    file.size,
                    &format!("复用已校验文件 {}", file.filename),
                );
            }
            return Ok(target);
        }
        return Err(same_name_error(&file.filename));
    }
    // 1 MiB or more: through a part outside the staged copy, so a failed or
    // cancelled install leaves it for the next one (U0266).
    let key = crate::part_store::PartKey::new(crate::part_store::Algo::Sha512, &expected, file.size)
        .filter(|_| file.size >= crate::part_store::RESUME_MIN);
    if let (Some(parts), Some(key)) = (parts, key.as_ref()) {
        if let Some(path) = download_resumable(state, file, &url, directory, &expected, parts, key, &client, progress).await? {
            return Ok(path);
        }
    }
    let mut last_error = "下载 Modrinth 资源失败，请重试".to_owned();
    let origin = crate::sources::origin(&url);
    for attempt in 0..3 {
        state.control.checkpoint().await?;
        let temp = safe_join(
            directory,
            &format!(".launcher-resource-{}.part", uuid::Uuid::new_v4()),
        )?;
        let result: Result<PathBuf, DownloadAttemptError> = async {
            let mut part = crate::download_io::DownloadPart::create(temp)
                .map_err(|_| "无法创建资源临时文件")?;
            let _connection = loop {
                crate::download_io::wait_for_download(&state.control, &origin, MODRINTH_RATE_LIMITED).await?;
                let permit = state.control.connection().await?;
                if crate::request_pacing::cooldown(&origin).is_none() {
                    break permit;
                }
            };
            let control = &state.control;
            let response = crate::parts::transfer_response(
                crate::parts::within_stall(&control, client.get(url.clone()).send()).await?,
            ).map_err(|error| {
                if error == crate::errors::network::Error::Authentication.code() {
                    DownloadAttemptError::Fatal(error)
                } else {
                    DownloadAttemptError::Retry("下载 Modrinth 资源失败，请重试".into())
                }
            })?;
            if !response.status().is_success() {
                let http = crate::request_pacing::HttpFailure::from_response(&response);
                http.record(&origin, Duration::from_millis(500 * (attempt + 1)));
                if http.over_budget() {
                    return Err(DownloadAttemptError::Fatal(MODRINTH_RATE_LIMITED.into()));
                }
                let error = format!("资源下载失败（HTTP {}）", http.status);
                return Err(if response.status().is_server_error() || matches!(http.status, 408 | 429) {
                    DownloadAttemptError::Retry(error)
                } else {
                    DownloadAttemptError::Fatal(error)
                });
            }
            cdn_url(response.url().as_str())?;
            if response
                .content_length()
                .is_some_and(|n| n > MAX_RESOURCE_BYTES || n != file.size)
            {
                return Err(DownloadAttemptError::Fatal(
                    "服务器返回的资源大小与项目元数据不一致".into(),
                ));
            }
            let mut hash = Sha512::new();
            let mut size = 0_u64;
            let mut stream = response.bytes_stream();
            while let Some(chunk) = crate::parts::within_stall(&control, stream.next()).await? {
                let chunk = chunk
                    .map_err(|_| DownloadAttemptError::Retry("资源传输中断，请重新安装".into()))?;
                state.control.throttle(chunk.len()).await?;
                size = size.saturating_add(chunk.len() as u64);
                if size > file.size || size > MAX_RESOURCE_BYTES {
                    return Err(DownloadAttemptError::Fatal(
                        "下载内容超过声明大小，已停止安装".into(),
                    ));
                }
                hash.update(&chunk);
                part.file()
                    .write_all(&chunk)
                    .await
                    .map_err(|_| "资源写入失败，请检查磁盘空间")?;
                if let Some(progress) = progress {
                    progress.emit(
                        state,
                        "resource-download",
                        0,
                        1,
                        size,
                        file.size,
                        &format!("下载 {}", file.filename),
                    );
                }
            }
            part.file().flush().await.map_err(|_| "写入资源文件失败")?;
            part.file().sync_all().await.map_err(|_| "无法保存资源文件")?;
            if size != file.size || format!("{:x}", hash.finalize()) != expected {
                return Err(DownloadAttemptError::Retry(
                    "资源 SHA-512 或大小校验失败，未安装该文件".into(),
                ));
            }
            reject_links(directory)?;
            state.control.checkpoint().await?;
            let checked = safe_join(directory, &file.filename)?;
            if checked.exists() {
                return Err(DownloadAttemptError::Fatal(
                    "下载期间出现同名文件，已保留原文件，请重新检查资源目录".into(),
                ));
            }
            part.publish_new(&checked).map_err(|_| "无法将已校验资源移入目标目录")?;
            if let Some(progress) = progress {
                progress.emit(
                    state,
                    "resource-download",
                    1,
                    1,
                    size,
                    file.size,
                    &format!("已校验 {}", file.filename),
                );
            }
            Ok(checked)
        }
        .await;
        match result {
            Ok(path) => return Ok(path),
            Err(DownloadAttemptError::Fatal(error)) => return Err(error),
            Err(DownloadAttemptError::Retry(error)) => {
                state.control.checkpoint().await?;
                last_error = error;
                if attempt < 2 {
                    state.control.during_cancellable_io(
                        tokio::time::sleep(Duration::from_millis(500 * (attempt + 1))),
                    ).await?;
                }
            }
        }
    }
    Err(last_error)
}
