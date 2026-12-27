//! Backups of an instance: writing, listing and pruning them.

use crate::{
    archives::{MAX_METADATA, MAX_ZIP_BYTES, MAX_ZIP_ENTRIES, ZipPreflightError, preflight_zip_file},
    disk_space::ArchiveSpace,
    errors::{AppResult, instances::{BACKUP_CHANGED, BACKUP_NO_SPACE_AVAILABLE, BACKUP_NO_SPACE_NEEDED, BACKUP_NO_SPACE_PREFIX}},
    file_inventory::{FileRecord, collect_instance_files_controlled, sync_checkpoint},
    instance_guards::{RecoveryPaths, backup_folder, directory_present, instance, intent_paths, read_intent, require_no_pending_restore_for, stopped_instance_directory},
    models::Instance, staging::stage_token, state::LauncherState,
    storage::{checked_absolute, publish_archive_file, retry_transient_io, safe_join, validate_id},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::{Read, Seek, Write}, path::{Path, PathBuf}, sync::Arc};
use tauri::State;
use uuid::Uuid;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const ICON_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "ico"];

#[derive(Default)]
pub(crate) struct PendingIcon(pub(crate) Option<PathBuf>);

impl Drop for PendingIcon {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            if let Err(error) = retry_transient_io(|| fs::remove_file(path)) {
                eprintln!("[voxelight/instances] could not remove {}: {error}", path.display());
            }
        }
    }
}

pub(crate) fn custom_icon_path(state: &LauncherState, icon: &str) -> Option<PathBuf> {
    let path = Path::new(icon);
    if path.parent()? != state.data_dir.join("instance-icons")
        || !ICON_EXTENSIONS.contains(&path.extension()?.to_str()?)
        || stage_token(path.file_stem()?.to_str()?, "")?.get_version_num() != 4
        || !fs::symlink_metadata(path).ok()?.is_file()
    {
        return None;
    }
    checked_absolute(path).ok()
}

// A local backup records the path to a custom icon, not its bytes. A
// previous instance may also have shared that icon with another instance.
pub(crate) fn icon_is_referenced(state: &LauncherState, icon: &str) -> Result<bool, String> {
    let uses_icon = |item: &Instance| item.icon_path.as_deref()
        .is_some_and(|other| crate::models::same_game_folder_path(icon, other));
    if state.snapshot()?.instances.iter().any(uses_icon) {
        return Ok(true);
    }
    let root = state.data_dir.join("instance-backups");
    if !directory_present(&root)? {
        return Ok(false);
    }
    for folder in fs::read_dir(root).map_err(|e| e.to_string())? {
        let folder = folder.map_err(|e| e.to_string())?;
        if !folder.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let folder = checked_absolute(&folder.path())?;
        for entry in fs::read_dir(folder).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().and_then(|s| s.to_str()) == Some("zip")
                && path.file_stem().and_then(|s| s.to_str()).is_some_and(|id| Uuid::parse_str(id).is_ok())
                && uses_icon(&read_backup(&path)?.instance)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(crate) fn release_unused_icon(state: &LauncherState, icon: Option<&str>) {
    let Some(icon) = icon else { return };
    if let Some(path) = custom_icon_path(state, icon) {
        // If even one backup cannot be checked, keep the image.
        if matches!(icon_is_referenced(state, icon), Ok(false)) {
            drop(PendingIcon(Some(path)));
        }
    }
}

pub(crate) fn same_instance(a: &Instance, b: &Instance) -> Result<bool, String> {
    Ok(serde_json::to_value(a).map_err(|e| e.to_string())?
        == serde_json::to_value(b).map_err(|e| e.to_string())?)
}

pub(crate) const MIB: u64 = 1024 * 1024;
/// Left free on the backup drive, so a backup never fills the system drive.
pub(crate) const BACKUP_SPACE_RESERVE: u64 = 256 * MIB;
/// Automatic pre-switch backups kept per instance, the newest first.
pub(crate) const LOADER_SWITCH_BACKUPS_KEPT: usize = 2;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceBackup {
    pub id: String,
    pub instance_id: String,
    pub version_id: String,
    pub created_at: String,
    pub path: String,
    pub size: u64,
    #[serde(default)]
    pub loader_switch: bool,
    /// Written by an earlier operation and only borrowed as this one's restore
    /// point, so an operation that did not happen leaves it alone.
    #[serde(skip)]
    pub(crate) reused: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupManifest {
    pub(crate) format_version: u32,
    pub(crate) instance: Instance,
    pub(crate) created_at: String,
    pub(crate) files: Vec<FileRecord>,
    #[serde(default)]
    pub(crate) dependencies: BTreeMap<String, String>,
    /// Marks the automatic backups taken before a loader switch, the only
    /// ones the launcher prunes. Absent (false) for every other backup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) loader_switch: bool,
}

pub(crate) async fn backup_instance_for_state(
    state: &Arc<LauncherState>,
    instance_id: String,
) -> Result<InstanceBackup, String> {
    let _operation = state.operation.lock().await;
    let value = instance(&state.snapshot()?, &instance_id)?;
    require_no_pending_restore_for(state, &value)?;
    let task = state.control.begin_with_display("backup", &instance_id, &value.name, &value.name)?;
    let arc = state.clone();
    let result = tokio::task::spawn_blocking(move || backup_inner(&arc, &value))
        .await
        .unwrap_or_else(|e| Err(format!("备份任务异常：{e}")));
    state
        .control
        .finish(&task, result.as_ref().err().map(String::as_str));
    result
}

pub(crate) fn list_instance_backups_for_state(
    state: &LauncherState,
    instance_id: &str,
) -> Result<BackupHistory, String> {
    let data = state.snapshot()?;
    let current = instance(&data, instance_id)?;
    let folder = backup_folder(state, instance_id)?;
    let mut history = backup_history(&folder, instance_id)?;
    let resolved = crate::instance_paths::game_directory(&data.config, &current.version_id, Some(&current));
    let live = resolved.as_deref().unwrap_or_else(|_| Path::new(&current.game_directory));
    history.recovery = match read_intent(&folder) {
        Ok(Some(intent)) => Some(intent_paths(&intent, &current, live).map_or_else(
            |_| RecoveryPaths::current(live).of(intent.kind),
            |paths| paths.locations(&intent),
        )),
        Err(_) => Some(RecoveryPaths::current(live)),
        Ok(None) => None,
    };
    Ok(history)
}

pub(crate) fn backup_file_options(size: u64) -> SimpleFileOptions {
    let large = size >= 4_000_000_000;
    SimpleFileOptions::default()
        .compression_method(if large {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        })
        .large_file(large)
        .unix_permissions(0o644)
}

/// Files up to this size never reach the ratio at which a reader refuses an archive.
pub(crate) const ALWAYS_DEFLATED: u64 = 64 * 1024;

/// Whether a file is so repetitive that readers would take the packed copy for a ZIP bomb.
/// Ordinary files are told apart after their first few kilobytes.
pub(crate) fn packs_too_small(file: &mut fs::File, size: u64) -> std::io::Result<bool> {
    struct Count(u64);
    impl Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len() as u64;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    if size <= ALWAYS_DEFLATED {
        return Ok(false);
    }
    // Well below the 1000:1 that `suspicious_ratio` allows.
    let enough = size / 500;
    let mut packed = flate2::write::DeflateEncoder::new(Count(0), flate2::Compression::default());
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        packed.write_all(&buffer[..read])?;
        if packed.get_ref().0 > enough {
            return Ok(false);
        }
    }
    Ok(packed.finish()?.0 <= enough)
}

pub(crate) fn write_archive_controlled(
    source: &Path,
    output: &Path,
    files: &[FileRecord],
    manifest_name: &str,
    manifest: &[u8],
    control: Option<&LauncherState>,
) -> Result<(), String> {
    write_archive_using(source, output, files, manifest_name, manifest, control, &crate::disk_space::available_space)
}

pub(crate) fn write_archive_using(
    source: &Path,
    output: &Path,
    files: &[FileRecord],
    manifest_name: &str,
    manifest: &[u8],
    control: Option<&LauncherState>,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> Result<(), String> {
    if manifest.len() > MAX_METADATA {
        return Err("备份清单过大".into());
    }
    // The reader counts the manifest as one ZIP member and includes its expanded bytes.
    if files.len() >= MAX_ZIP_ENTRIES {
        return Err("ZIP 文件数量超过限制".into());
    }
    let expanded = files.iter().fold(manifest.len() as u64, |total, file| total.saturating_add(file.size));
    if expanded > MAX_ZIP_BYTES {
        return Err("ZIP 解压大小超过限制".into());
    }
    let output = checked_absolute(output)?;
    if output.exists() {
        return Err("导出文件已经存在，请另选文件名，现有文件未覆盖".into());
    }
    let parent = output.parent().ok_or("导出目录无效")?;
    checked_absolute(parent)?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temp = safe_join(
        parent,
        &format!(".launcher-export-{}.part", uuid::Uuid::new_v4()),
    )?;
    let space = ArchiveSpace::new(parent, free_space);
    let result = (|| {
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        let mut zip = ZipWriter::new(space.file(file));
        zip.start_file(manifest_name, backup_file_options(manifest.len() as u64))
            .map_err(|e| e.to_string())?;
        zip.write_all(manifest).map_err(|e| e.to_string())?;
        for record in files {
            if let Some(state) = control {
                sync_checkpoint(state)?;
            }
            if record.relative.eq_ignore_ascii_case(manifest_name) {
                return Err("实例包含与备份清单冲突的文件名，无法导出".into());
            }
            let path = safe_join(source, &record.relative)?;
            let mut source_file = fs::File::open(path).map_err(|e| match e.kind() {
                // A program that came with the game removed its own file.
                std::io::ErrorKind::NotFound => BACKUP_CHANGED.to_owned(),
                _ => e.to_string(),
            })?;
            let mut options = backup_file_options(record.size);
            if packs_too_small(&mut source_file, record.size).map_err(|e| e.to_string())? {
                options = options.compression_method(CompressionMethod::Stored);
            }
            source_file.rewind().map_err(|e| e.to_string())?;
            zip.start_file(&record.relative, options).map_err(|e| e.to_string())?;
            std::io::copy(&mut source_file, &mut zip).map_err(|e| e.to_string())?;
        }
        zip.finish()
            .map_err(|e| e.to_string())?
            .sync_all()
            .map_err(|e| e.to_string())?;
        crate::archives::inspect_zip_limits_controlled(&temp, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES, control)?;
        if collect_instance_files_controlled(source, control)? != files {
            return Err(BACKUP_CHANGED.into());
        }
        if output.exists() {
            return Err("导出期间出现同名文件，已保留该文件".into());
        }
        crate::test_points::at(&output, "archive-publish");
        if let Some(state) = control {
            sync_checkpoint(state)?;
        }
        publish_archive_file(&temp, &output).map_err(|e| e.to_string())
    })();
    result.map_err(|error| {
        let _ = fs::remove_file(temp);
        space.explain(expanded, error)
    })
}

pub(crate) fn read_backup(path: &Path) -> Result<BackupManifest, String> {
    checked_absolute(path)?;
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    preflight_zip_file(&mut file, MAX_ZIP_ENTRIES as u64, u64::MAX).map_err(|error| match error {
        ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".to_owned(),
        ZipPreflightError::DirectoryTooLarge | ZipPreflightError::Invalid => {
            "不是本启动器创建的实例备份".to_owned()
        }
    })?;
    let mut zip = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut entry = zip
        .by_name("launcher-backup.json")
        .map_err(|_| "不是本启动器创建的实例备份")?;
    if entry.size() > MAX_METADATA as u64 {
        return Err("备份清单过大".into());
    }
    let mut bytes = Vec::new();
    (&mut entry)
        .take(MAX_METADATA as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_METADATA {
        return Err("备份清单解压后过大".into());
    }
    let manifest: BackupManifest = serde_json::from_slice(&bytes).map_err(|_| "备份清单无效")?;
    if manifest.format_version != 1 {
        return Err("不支持此备份格式版本".into());
    }
    Ok(manifest)
}

pub(crate) fn backup_inner(
    state: &LauncherState,
    value: &Instance,
) -> Result<InstanceBackup, String> {
    write_backup(state, value, false, &|_| None)
}

/// The automatic backup before a loader switch. Unlike the others it runs
/// without the user asking for it and must never fill the system drive: it
/// reuses a backup that already holds the same instance, and otherwise checks
/// the free space of its drive first.
pub(crate) fn loader_switch_backup(
    state: &LauncherState,
    value: &Instance,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> Result<InstanceBackup, String> {
    write_backup(state, value, true, free_space)
}

/// `free_space` reports what the backup folder's drive has free; `None`
/// skips the check (unknown, or a backup the user asked for).
pub(crate) fn write_backup(
    state: &LauncherState,
    value: &Instance,
    loader_switch: bool,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> Result<InstanceBackup, String> {
    crate::instance_profiles::require_isolated_instance(value)?;
    let source = stopped_instance_directory(state, value)?;
    let files = collect_instance_files_controlled(&source, Some(state))?;
    validate_id(&value.id)?;
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    let folder = safe_join(&root, &value.id)?;
    if crate::storage::directory_tail(&folder, &source).is_some() {
        return Err("备份目录不能位于被备份的实例内部".into());
    }
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let dependencies = crate::instance_dependencies::instance_dependencies(state, value).unwrap_or_default();
    if loader_switch {
        if let Some(backup) = reusable_backup(state, value, &folder, &source, &files, &dependencies)? {
            return Ok(backup);
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let path = safe_join(&folder, &format!("{id}.zip"))?;
    let created = chrono::Utc::now().to_rfc3339();
    let metadata = BackupManifest {
        format_version: 1,
        instance: value.clone(),
        created_at: created.clone(),
        files: files.clone(),
        dependencies,
        loader_switch,
    };
    let manifest = serde_json::to_vec(&metadata).map_err(|e| e.to_string())?;
    require_backup_space(backup_space_needed(&files, manifest.len()), free_space(&folder))?;
    write_archive_controlled(
        &source,
        &path,
        &files,
        "launcher-backup.json",
        &manifest,
        Some(state),
    )?;
    Ok(InstanceBackup {
        id,
        loader_switch,
        instance_id: value.id.clone(),
        version_id: value.version_id.clone(),
        created_at: created,
        size: fs::metadata(&path).map_err(|e| e.to_string())?.len(),
        path: path.to_string_lossy().into_owned(),
        reused: false,
    })
}

/// The newest backup that already holds the instance as it is. Like a new one,
/// it counts only if the files have not changed while it was being checked.
pub(crate) fn reusable_backup(
    state: &LauncherState,
    value: &Instance,
    folder: &Path,
    source: &Path,
    files: &[FileRecord],
    dependencies: &BTreeMap<String, String>,
) -> Result<Option<InstanceBackup>, String> {
    for backup in backup_history(folder, &value.id)?.backups {
        sync_checkpoint(state)?;
        let same = read_backup(Path::new(&backup.path)).is_ok_and(|archive| {
            archive.files == files
                && archive.dependencies == *dependencies
                && same_instance(&archive.instance, value).unwrap_or(false)
        });
        if same && archive_holds(state, Path::new(&backup.path), files)? {
            if collect_instance_files_controlled(source, Some(state))? != files {
                return Err(BACKUP_CHANGED.into());
            }
            return Ok(Some(InstanceBackup { reused: true, ..backup }));
        }
    }
    Ok(None)
}

/// Whether the archive holds the listed files, each as recorded, and nothing
/// else: a restore refuses anything more. The list alone cannot tell, since an
/// old archive may have been damaged on the drive. Only a cancelled task is an
/// error.
pub(crate) fn archive_holds(state: &LauncherState, path: &Path, files: &[FileRecord]) -> Result<bool, String> {
    let Some(mut zip) = fs::File::open(path).ok().and_then(|file| ZipArchive::new(file).ok()) else {
        return Ok(false);
    };
    // The manifest is an entry of its own.
    if zip.len() != files.len() + 1 {
        return Ok(false);
    }
    for record in files {
        sync_checkpoint(state)?;
        let Ok(mut entry) = zip.by_name(&record.relative) else {
            return Ok(false);
        };
        let mut hash = Sha256::new();
        let intact = entry.size() == record.size
            && std::io::copy(&mut entry, &mut hash).is_ok()
            && format!("{:x}", hash.finalize()) == record.sha256;
        if !intact {
            return Ok(false);
        }
    }
    Ok(true)
}

/// An upper bound for the archive: the content stored or deflated (deflate
/// can grow incompressible data a little), two ZIP headers per file, the
/// manifest, and the reserve left free on the drive.
pub(crate) fn backup_space_needed(files: &[FileRecord], manifest: usize) -> u64 {
    let content = files
        .iter()
        .fold(0u64, |total, file| total.saturating_add(file.size));
    let headers = files.iter().fold(0u64, |total, file| {
        total.saturating_add(2 * file.relative.len() as u64 + 128)
    });
    content
        .saturating_add(content / 100)
        .saturating_add(headers)
        .saturating_add(manifest as u64)
        .saturating_add(BACKUP_SPACE_RESERVE)
}

pub(crate) fn require_backup_space(needed: u64, available: Option<u64>) -> Result<(), String> {
    match available {
        Some(available) if available < needed => Err(format!(
            "{BACKUP_NO_SPACE_PREFIX}{BACKUP_NO_SPACE_NEEDED}{}{BACKUP_NO_SPACE_AVAILABLE}{} MB",
            needed.div_ceil(MIB),
            available / MIB
        )),
        _ => Ok(()),
    }
}

/// Keeps LOADER_SWITCH_BACKUPS_KEPT automatic pre-switch backups of one
/// instance, `keep` (the one the switch just took) and the newest of the
/// others, and deletes older ones of that kind. `keep` is never a candidate,
/// since a clock set back after the earlier backups dates it before them.
/// Nothing is pruned unless `keep` is one of them. Manual, restore and
/// modpack-update backups are never touched, and nothing is pruned while a
/// restore record exists, since that record names backups. Returns how many
/// were removed.
pub(crate) fn prune_loader_switch_backups(
    state: &LauncherState,
    instance_id: &str,
    keep: &str,
) -> Result<usize, String> {
    let folder = backup_folder(state, instance_id)?;
    if !directory_present(&folder)? || !matches!(read_intent(&folder), Ok(None)) {
        return Ok(0);
    }
    let mut kept = false;
    let mut switches = Vec::new();
    for entry in fs::read_dir(&folder).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().and_then(|s| s.to_str()) != Some("zip") || Uuid::parse_str(id).is_err() {
            continue;
        }
        if !checked_absolute(&path).is_ok_and(|_| path.is_file()) {
            continue;
        }
        let Ok(manifest) = read_backup(&path) else {
            continue;
        };
        if !manifest.loader_switch || manifest.instance.id != instance_id {
            continue;
        }
        if id == keep {
            kept = true;
        } else {
            switches.push((manifest.created_at, id.to_owned(), path.clone(), manifest.instance.icon_path));
        }
    }
    if !kept {
        return Ok(0);
    }
    switches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut removed = 0;
    for (_, _, path, icon) in switches
        .into_iter()
        .skip(LOADER_SWITCH_BACKUPS_KEPT.saturating_sub(1))
    {
        retry_transient_io(|| fs::remove_file(&path)).map_err(|e| e.to_string())?;
        release_unused_icon(state, icon.as_deref());
        removed += 1;
    }
    Ok(removed)
}

/// Removes a backup this launcher just wrote whose operation did not happen.
pub(crate) fn discard_backup(state: &LauncherState, backup: &InstanceBackup) -> Result<(), String> {
    Uuid::parse_str(&backup.id).map_err(|_| "备份标识无效")?;
    let path = safe_join(&backup_folder(state, &backup.instance_id)?, &format!("{}.zip", backup.id))?;
    checked_absolute(&path)?;
    let icon = read_backup(&path).ok().and_then(|archive| archive.instance.icon_path);
    retry_transient_io(|| fs::remove_file(&path)).map_err(|e| e.to_string())?;
    release_unused_icon(state, icon.as_deref());
    Ok(())
}

#[tauri::command]
pub async fn backup_instance(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    request_id: Option<String>,
) -> AppResult<InstanceBackup> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            backup_instance_for_state(state.inner(), instance_id).await.map_err(crate::errors::expected)
        })
        .await
}

// Planned replacement for instance backup listing / restoration in instances.rs.
// Application calls remain local to this module and only explicit restore /
// recover commands acquire the write lock; listing does not perform recovery.
#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BackupWarningReason {
    Invalid,
    WrongInstance,
    Unreadable,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BackupWarning {
    pub(crate) file_name: String,
    pub(crate) reason: BackupWarningReason,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupHistory {
    pub(crate) backups: Vec<InstanceBackup>,
    pub(crate) warnings: Vec<BackupWarning>,
    recovery: Option<RecoveryPaths>,
}

/// Only the profile owner runs this under the startup operation lock.
/// Personal exports outside the launcher backup tree belong to the user.
pub(crate) fn sweep_partial_backups(state: &LauncherState) {
    let Ok(root) = checked_absolute(&state.data_dir.join("instance-backups")) else { return };
    let Ok(folders) = fs::read_dir(root) else { return };
    for entry in folders.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str() else { continue };
        let Ok(folder) = backup_folder(state, id) else { continue };
        if !directory_present(&folder).unwrap_or(false) {
            continue;
        }
        let Ok(files) = fs::read_dir(folder) else { continue };
        for file in files.flatten() {
            let name = file.file_name();
            let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".part")) else { continue };
            if stage_token(stem, ".launcher-export-").is_some()
                && file.file_type().is_ok_and(|kind| kind.is_file())
                && checked_absolute(&file.path()).is_ok()
            {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

pub(crate) fn backup_history(folder: &Path, instance_id: &str) -> Result<BackupHistory, String> {
    let mut history = BackupHistory {
        backups: Vec::new(),
        warnings: Vec::new(),
        recovery: None,
    };
    if !directory_present(folder)? {
        return Ok(history);
    }
    for entry in fs::read_dir(folder).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().and_then(|s| s.to_str()) != Some("zip") || Uuid::parse_str(id).is_err()
        {
            continue;
        }
        let (archive, length) = match checked_absolute(&path)
            .and_then(|_| fs::metadata(&path).map_err(|e| e.to_string()))
        {
            Ok(stat) if stat.is_file() => match read_backup(&path) {
                Ok(archive) => (archive, stat.len()),
                Err(_) => {
                    history.warnings.push(BackupWarning {
                        file_name: entry.file_name().to_string_lossy().into_owned(),
                        reason: BackupWarningReason::Invalid,
                    });
                    continue;
                }
            },
            _ => {
                history.warnings.push(BackupWarning {
                    file_name: entry.file_name().to_string_lossy().into_owned(),
                    reason: BackupWarningReason::Unreadable,
                });
                continue;
            }
        };
        if archive.instance.id != instance_id {
            history.warnings.push(BackupWarning {
                file_name: entry.file_name().to_string_lossy().into_owned(),
                reason: BackupWarningReason::WrongInstance,
            });
            continue;
        }
        history
            .backups
            .push(backup_entry(&path, id, length, &archive));
    }
    history.backups.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    history
        .warnings
        .sort_by(|a, b| a.file_name.cmp(&b.file_name));
    Ok(history)
}

pub(crate) fn backup_entry(path: &Path, id: &str, length: u64, archive: &BackupManifest) -> InstanceBackup {
    InstanceBackup {
        id: id.into(),
        instance_id: archive.instance.id.clone(),
        version_id: archive.instance.version_id.clone(),
        loader_switch: archive.loader_switch,
        created_at: archive.created_at.clone(),
        path: path.to_string_lossy().into_owned(),
        size: length,
        reused: false,
    }
}

#[tauri::command]
pub fn list_instance_backups(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
) -> AppResult<BackupHistory> {
    let data = state.snapshot()?;
    let current = instance(&data, &instance_id)?;
    let folder = backup_folder(&state, &instance_id)?;
    let mut history = backup_history(&folder, &instance_id)?;
    let resolved = crate::instance_paths::game_directory(&data.config, &current.version_id, Some(&current));
    let live = resolved.as_deref().unwrap_or_else(|_| Path::new(&current.game_directory));
    history.recovery = match read_intent(&folder) {
        Ok(Some(intent)) => Some(intent_paths(&intent, &current, live).map_or_else(
            |_| RecoveryPaths::current(live).of(intent.kind),
            |paths| paths.locations(&intent),
        )),
        Err(_) => Some(RecoveryPaths::current(live)),
        Ok(None) => None,
    };
    Ok(history)
}
