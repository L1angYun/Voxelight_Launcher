//! Backing up a world and bringing one in.

mod direct_copy;
#[cfg(test)]
mod tests;

use direct_copy::PendingCopy;
use crate::{
    content::{MAX_WORLD_BYTES, MAX_WORLD_FILES, World, copy_content, copy_content_checked, game_root, hash, world_info},
    instance_guards::stopped_game_root,
    path_grants::{PathGrants, PathUse},
    state::LauncherState,
    storage::{safe_join, validate_id},
};
use serde::Serialize;
use serde_json::json;
use std::{collections::HashSet, fs, io::{Read, Seek}, path::Path, sync::Arc};
use tauri::{AppHandle, State};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const WORLD_MANIFEST: &str = "launcher-world-backup.json";
pub(crate) const MAX_WORLD_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WorldBackup {
    pub path: String,
    pub files: usize,
    pub size_bytes: u64,
}

pub(crate) fn backup_world_inner(
    state: &LauncherState,
    root: &Path,
    folder: &str,
    output: &Path,
) -> Result<WorldBackup, String> {
    backup_world_using(state, root, folder, output, &crate::disk_space::available_space)
}

pub(crate) fn backup_world_using(
    state: &LauncherState,
    root: &Path,
    folder: &str,
    output: &Path,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> Result<WorldBackup, String> {
    validate_id(folder)?;
    let world = safe_join(&safe_join(root, "saves")?, folder)?;
    if !safe_join(&world, "level.dat")?.is_file() {
        return Err("世界目录缺少 level.dat".into());
    }
    let output = crate::storage::checked_absolute(&crate::storage::to_process_path(output)?)?;
    let parent = output.parent().ok_or("备份目录无效")?;
    let parent_identity = crate::storage::canonical_game_directory(parent)?;
    let world_identity = crate::storage::canonical_game_directory(&world)?;
    if crate::storage::directory_tail(&parent_identity, &world_identity).is_some() {
        return Err("备份文件不能写入正在备份的世界目录".into());
    }
    if output.exists() {
        return Err("目标文件已存在，原文件未覆盖".into());
    }
    if !output
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
    {
        return Err("世界备份需要保存为 .zip".into());
    }
    let files = crate::file_inventory::collect_files_controlled(&world, Some(state))?;
    let total = files.iter().map(|file| file.size).sum();
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temporary = safe_join(
        parent,
        &format!(".world-backup-{}.part", uuid::Uuid::new_v4()),
    )?;
    let space = crate::disk_space::ArchiveSpace::new(parent, free_space);
    let result = (|| {
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|e| e.to_string())?;
        let mut archive = ZipWriter::new(space.file(file));
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644)
            .large_file(true);
        for file in &files {
            crate::file_inventory::sync_checkpoint(state)?;
            let mut source = fs::File::open(safe_join(&world, &file.relative)?).map_err(|e| e.to_string())?;
            let options = if crate::instance_backups::packs_too_small(&mut source, file.size).map_err(|e| e.to_string())? {
                options.compression_method(CompressionMethod::Stored)
            } else {
                options
            };
            source.rewind().map_err(|e| e.to_string())?;
            archive
                .start_file(format!("{folder}/{}", file.relative), options)
                .map_err(|e| e.to_string())?;
            copy_content(state, source, &mut archive)?;
        }
        crate::file_inventory::sync_checkpoint(state)?;
        archive
            .start_file(WORLD_MANIFEST, options)
            .map_err(|e| e.to_string())?;
        let manifest = serde_json::to_vec_pretty(&json!({
            "formatVersion": 1, "worldFolder": folder, "createdAt": chrono::Utc::now().to_rfc3339(), "files": files
        })).map_err(|e| e.to_string())?;
        copy_content(state, manifest.as_slice(), &mut archive)?;
        archive
            .finish()
            .map_err(|e| e.to_string())?
            .sync_all()
            .map_err(|e| e.to_string())?;
        inspect_world_archive_limits_plan(&temporary, MAX_WORLD_FILES, MAX_WORLD_BYTES)?;
        if crate::file_inventory::collect_files_controlled(&world, Some(state))? != files {
            return Err("备份期间世界发生变化，请退出游戏后重试；原世界未改变".into());
        }
        if output.exists() {
            return Err("备份期间出现同名目标文件，未覆盖".into());
        }
        crate::file_inventory::sync_checkpoint(state)?;
        crate::storage::publish_archive_file(&temporary, &output)
            .map_err(|error| format!("无法提交备份：{error}"))?;
        Ok(WorldBackup {
            path: output.to_string_lossy().into_owned(),
            files: files.len(),
            size_bytes: total,
        })
    })();
    // Never remove a selected output or source world on any error.
    result.map_err(|error: String| {
        // A refused backup does not leave its staging `.part` file behind.
        let _ = fs::remove_file(&temporary);
        space.explain(total, error)
    })
}

#[tauri::command]
pub async fn backup_world(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    output_path: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<WorldBackup> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let write = state.admit_file_write()?;
            let output_path = crate::storage::display_profile_path(&grants.consume(PathUse::WorldWrite, &output_path, &window)?);
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            let task = state
                .control
                .begin("world-backup", &world_folder, "备份世界")?;
            let shared = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || {
                let _write = write;
                backup_world_inner(&shared, &root, &world_folder, Path::new(&output_path))
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            if let Ok(backup) = &result {
                crate::launcher_log::log(
                    &app,
                    &state,
                    "info",
                    format!("世界备份已保存：{}", backup.path),
                );
            }
            result.map_err(crate::errors::expected)
        })
        .await
}

pub(crate) fn inspect_world_archive_limits_plan(
    path: &Path,
    max_files: usize,
    max_bytes: u64,
) -> Result<(String, u64), String> {
    crate::storage::checked_absolute(path)?;
    let zip_size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if zip_size > MAX_WORLD_BYTES + MAX_WORLD_MANIFEST_BYTES {
        return Err("世界 ZIP 超过 32 GiB".into());
    }
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    crate::archives::preflight_zip_file(
        &mut file,
        u64::try_from(max_files).unwrap_or(u64::MAX).saturating_add(1),
        u64::MAX,
    )
    .map_err(|error| match error {
        crate::archives::ZipPreflightError::TooManyEntries => "ZIP 条目超过 100000 个".to_owned(),
        crate::archives::ZipPreflightError::DirectoryTooLarge
        | crate::archives::ZipPreflightError::Invalid => "文件不是有效 ZIP 压缩包".to_owned(),
    })?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    if archive.len() > max_files + 1 {
        return Err("ZIP 条目超过 100000 个".into());
    }
    let mut names = HashSet::new();
    let mut total = 0u64;
    let mut manifest = None;
    let mut candidates = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let entry_name = entry.name().map_err(|e| e.to_string())?;
        let name = entry_name.trim_end_matches('/');
        if name.is_empty() {
            continue;
        }
        crate::storage::safe_relative(name)?;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err("ZIP 包含重复或仅大小写不同的路径".into());
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("世界 ZIP 不允许符号链接".into());
        }
        total = total.checked_add(entry.size()).ok_or("世界 ZIP 大小溢出")?;
        if entry_name == WORLD_MANIFEST && !entry.is_dir()
            && entry.size() <= MAX_WORLD_MANIFEST_BYTES && entry.compressed_size() <= MAX_WORLD_MANIFEST_BYTES
        {
            manifest = Some((entry.size(), entry.compressed_size()));
        }
        if !entry.is_dir()
            && crate::archives::suspicious_ratio(entry.size(), entry.compressed_size())
        {
            return Err("ZIP 压缩比例异常，拒绝解压".into());
        }
        if !entry.is_dir() && (name == "level.dat" || name.ends_with("/level.dat")) {
            candidates.push(name.trim_end_matches("level.dat").to_owned());
        }
    }
    candidates.sort_by_key(|prefix| prefix.matches('/').count());
    let prefix = candidates
        .first()
        .ok_or("ZIP 中未找到 Java 版 level.dat，不是可导入的世界")?
        .clone();
    if candidates
        .iter()
        .skip(1)
        .any(|candidate| candidate.matches('/').count() == prefix.matches('/').count())
    {
        return Err("ZIP 包含多个世界，请分别导入单个世界".into());
    }
    // Only the root manifest outside the imported directory is launcher overhead.
    let manifest = manifest.filter(|_| !prefix.is_empty());
    if archive.len() > max_files + usize::from(manifest.is_some()) {
        return Err("ZIP 条目超过 100000 个".into());
    }
    let (size, compressed) = manifest.unwrap_or_default();
    if total - size > max_bytes {
        return Err("世界 ZIP 解压超过 32 GiB".into());
    }
    if zip_size > MAX_WORLD_BYTES + compressed {
        return Err("世界 ZIP 超过 32 GiB".into());
    }
    let expanded = total - size;
    if crate::archives::suspicious_ratio(expanded, zip_size) {
        return Err("ZIP 压缩比例异常，拒绝解压".into());
    }
    Ok((prefix, expanded))
}

pub(crate) fn copy_world_files(
    state: &LauncherState,
    source: &Path,
    target: &Path,
    files: &[crate::file_inventory::FileRecord],
) -> Result<(), String> {
    // Minecraft treats level.dat as the publication marker, even during a fallback copy.
    let pending = safe_join(target, &format!(".world-import-{}.part", uuid::Uuid::new_v4()))?;
    for file in files {
        crate::file_inventory::sync_checkpoint(state)?;
        let from = safe_join(source, &file.relative)?;
        let to = if file.relative == "level.dat" {
            pending.clone()
        } else {
            safe_join(target, &file.relative)?
        };
        fs::create_dir_all(to.parent().ok_or("ZIP 路径无效")?).map_err(|e| e.to_string())?;
        let input = fs::File::open(from).map_err(|e| e.to_string())?;
        let mut output = fs::File::create_new(&to).map_err(|e| e.to_string())?;
        let copied = copy_content(state, input.take(file.size + 1), &mut output)?;
        output.sync_all().map_err(|e| e.to_string())?;
        drop(output);
        if copied != file.size || hash(state, &to)? != file.sha256 {
            return Err(crate::file_inventory::COPY_MISMATCH.into());
        }
    }
    if crate::file_inventory::collect_files_controlled(source, Some(state))? != files {
        return Err(crate::file_inventory::COPY_CHANGED.into());
    }
    let level = safe_join(target, "level.dat")?;
    crate::file_inventory::sync_checkpoint(state)?;
    crate::storage::publish_archive_file(&pending, &level).map_err(|e| e.to_string())
}

pub(crate) fn copy_world_fallback(
    state: &LauncherState,
    root: &Path,
    source: &Path,
    destination: &Path,
    files: &[crate::file_inventory::FileRecord],
) -> Result<(), String> {
    let outside = safe_join(root, &format!(".world-import-{}", uuid::Uuid::new_v4()))?;
    if let Ok(mut staged) = crate::staging::StagingDirectory::create(outside) {
        copy_world_files(state, source, staged.path(), files)?;
        crate::file_inventory::sync_checkpoint(state)?;
        if crate::storage::rename_owned_directory(staged.path(), destination).is_ok() {
            staged.preserve();
            return Ok(());
        }
        // Directory moves can fail even when individual files can be published.
        // Reuse the verified copy so no partial file ever occupies its final name.
        return PendingCopy::start(state, staged.path(), destination, files);
    }

    // If the outer stage itself was refused, keep level.dat one folder below
    // the scratch directory so that Minecraft cannot mistake it for a save.
    let saves = destination.parent().ok_or("世界目录无效")?;
    let scratch = safe_join(saves, &format!(".world-import-{}", uuid::Uuid::new_v4()))?;
    let staged = crate::staging::StagingDirectory::create(scratch)?;
    let payload = safe_join(staged.path(), "files")?;
    copy_world_files(state, source, &payload, files)?;
    PendingCopy::start(state, &payload, destination, files)
}

pub(crate) fn import_world_inner(
    state: &LauncherState,
    root: &Path,
    path: &Path,
    name: Option<String>,
) -> Result<World, String> {
    let (prefix, expanded_bytes) = inspect_world_archive_limits_plan(
        path,
        MAX_WORLD_FILES,
        MAX_WORLD_BYTES,
    )?;
    let saves = safe_join(root, "saves")?;
    let mut folder = name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            prefix
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            path.file_stem()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "导入的世界".into());
    validate_id(&folder)?;
    if folder.starts_with(".world-import-") {
        return Err(crate::errors::content::WORLD_RESERVED_NAME.into());
    }
    let requested = safe_join(&saves, &folder)?;
    let pending = PendingCopy::find(&requested);
    if pending.is_none() && requested.exists() {
        if name.as_deref().is_some_and(|name| !name.trim().is_empty()) {
            return Err("同名世界已存在，请使用新的世界目录名".into());
        }
        folder = format!(
            "{folder}-import-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
    }
    let destination = safe_join(&saves, &folder)?;
    crate::disk_space::require_import_space(expanded_bytes, crate::disk_space::available_space(&root))?;
    // Keep unfinished worlds outside saves, on the same volume.
    let stage = safe_join(root, &format!(".world-import-{}", uuid::Uuid::new_v4()))?;
    let mut staged = crate::staging::StagingDirectory::create(stage)?;
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    crate::archives::preflight_zip_file(
        &mut file,
        u64::try_from(MAX_WORLD_FILES).unwrap_or(u64::MAX).saturating_add(1),
        u64::MAX,
    )
    .map_err(|error| match error {
        crate::archives::ZipPreflightError::TooManyEntries => "ZIP 条目超过 100000 个".to_owned(),
        crate::archives::ZipPreflightError::DirectoryTooLarge
        | crate::archives::ZipPreflightError::Invalid => "文件不是有效 ZIP 压缩包".to_owned(),
    })?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut written = 0u64;
    let mut next_space_check = 0u64;
    for index in 0..archive.len() {
        crate::file_inventory::sync_checkpoint(state)?;
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let entry_name = entry.name().map_err(|e| e.to_string())?;
        let Some(relative) = entry_name.strip_prefix(&prefix).map(str::to_owned) else {
            continue;
        };
        if relative.is_empty() || entry.is_dir() {
            continue;
        }
        let target = safe_join(staged.path(), &relative)?;
        fs::create_dir_all(target.parent().ok_or("ZIP 路径无效")?).map_err(|e| e.to_string())?;
        let expected = entry.size();
        let mut output = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(target)
            .map_err(|e| e.to_string())?;
        let before = written;
        let copied = copy_content_checked(
            state,
            entry.by_ref().take(expected + 1),
            &mut output,
            |chunk_copied| {
                written = before
                    .checked_add(chunk_copied)
                    .ok_or("世界 ZIP 大小溢出")?;
                if written >= next_space_check {
                    next_space_check = written.saturating_add(4 * 1024 * 1024);
                    let remaining = expanded_bytes.saturating_sub(written);
                    crate::disk_space::require_import_space(
                        remaining,
                        crate::disk_space::available_space(&root),
                    )?;
                }
                Ok(())
            },
        )?;
        if copied != expected {
            return Err("世界 ZIP 解压长度与清单不符，原世界未改变".into());
        }
        written = before
            .checked_add(copied)
            .ok_or("世界 ZIP 大小溢出")?;
        if written > expanded_bytes {
            return Err("世界 ZIP 解压超过 32 GiB".into());
        }
        output.sync_all().map_err(|e| e.to_string())?;
    }
    crate::file_inventory::sync_checkpoint(state)?;
    let mut world = world_info(staged.path(), &folder)?;
    if let Some(error) = world.error.take() {
        return Err(error);
    }
    crate::file_inventory::sync_checkpoint(state)?;
    fs::create_dir_all(&saves).map_err(|e| e.to_string())?;
    if let Some(pending) = pending {
        let files = crate::file_inventory::collect_files_controlled(staged.path(), Some(state))?;
        pending.finish(state, staged.path(), &destination, &files)?;
        return Ok(world);
    }
    if destination.exists() {
        staged.preserve();
        return Err("导入期间出现同名世界，未覆盖；暂存副本保留".into());
    }
    if let Err(error) = crate::storage::rename_owned_directory(staged.path(), &destination) {
        let files = crate::file_inventory::collect_files_controlled(staged.path(), Some(state))?;
        if let Err(copy_error) = copy_world_fallback(state, root, staged.path(), &destination, &files) {
            if copy_error == crate::downloads::CANCELLED {
                return Err(copy_error);
            }
            staged.preserve();
            return Err(format!(
                "世界目录提交失败（{error}），校验复制也失败（{copy_error}）；暂存副本保留于 {}",
                staged.path().display()
            ));
        }
        // The verified fallback succeeds even when Windows disallows renaming a
        // newly created directory. Preserve its source instead of changing ACLs.
        world.warning = Some(format!(
            "Windows 拒绝目录改名，已用校验复制导入；恢复用暂存副本保留于 {}",
            staged.path().display()
        ));
    }
    staged.preserve();
    Ok(world)
}

#[tauri::command]
pub async fn import_world(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    path: String,
    name: Option<String>,
    request_id: Option<String>,
) -> crate::errors::AppResult<World> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let write = state.admit_file_write()?;
            let path = crate::storage::display_profile_path(&grants.consume(PathUse::WorldRead, &path, &window)?);
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let path = crate::storage::checked_absolute(Path::new(&path))?;
            if !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
            {
                return Err("请选择 Java 世界 .zip 文件".into());
            }
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            let task = state.control.begin("world-import", &version_id, "导入世界")?;
            let shared = state.inner().clone();
            let result =
                tokio::task::spawn_blocking(move || {
                    let _write = write;
                    import_world_inner(&shared, &root, &path, name)
                })
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()));
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result.map_err(crate::errors::expected)
        })
        .await
}

#[cfg(test)]
pub(crate) fn inspect_world_archive(path: &Path) -> Result<String, String> {
    inspect_world_archive_limits(path, MAX_WORLD_FILES, MAX_WORLD_BYTES)
}

#[cfg(test)]
pub(crate) fn inspect_world_archive_limits(path: &Path, max_files: usize, max_bytes: u64) -> Result<String, String> {
    inspect_world_archive_limits_plan(path, max_files, max_bytes)
        .map(|(prefix, _)| prefix)
}
