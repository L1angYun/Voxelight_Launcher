//! Putting an instance back to one of its backups, and finishing that after an interruption.

use crate::{
    archives::{MAX_ZIP_ENTRIES, preflight_zip_file},
    errors::{AppError, AppResult},
    file_inventory::{FileRecord, MAX_TREE_DEPTH, MAX_TREE_FILES, InventoryScope, RESOURCE_HISTORY, collect_files_controlled, collect_files_in_scope, collect_instance_files_controlled, is_resource_history, is_runtime_scratch, runtime_directory_name, sync_checkpoint},
    instance_backups::{BackupManifest, InstanceBackup, backup_entry, backup_inner, read_backup, same_instance},
    instance_guards::{RESTORE_INTENT, RecoveryPaths, RestoreIdentity, RestoreIntent, RestoreKind, RestorePaths, backup_folder, directory_present, instance, intent_paths, pending_restore_tokens, read_intent, require_no_pending_conversion, validate_intent},
    loader_switch::{release_loader_parent, set_loader_parent_hidden},
    models::{Instance, Persisted},
    staging::{StagingDirectory, old_stage, stage_lock_options, stage_token},
    state::LauncherState,
    storage::{checked_absolute, rename_owned_directory, safe_join, validate_id},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, io::{Read, Write}, path::{Path, PathBuf}, sync::Arc};
use tauri::State;
use uuid::Uuid;
use zip::ZipArchive;

pub(crate) fn save_intent(
    stage: &mut StagingDirectory, state: &LauncherState, folder: &Path, intent: &RestoreIntent, files: &[FileRecord],
) -> Result<(), String> {
    // The lock can outlive both the intent and the pack manifest.
    let saved = RestoreLock {
        token: intent.token,
        instance_id: intent.after.id.clone(),
        original: intent.original.clone(),
        published: published_hash(intent.token, &intent.after, files)?,
    };
    let lock = stage.lock_file().ok_or("暂存目录无效")?;
    lock.write_all(&stage_profile(state))
        .and_then(|_| lock.write_all(&serde_json::to_vec(&saved)?))
        .and_then(|_| lock.sync_all())
        .map_err(|e| format!("无法保存恢复记录：{e}"))?;
    write_intent(folder, intent)?;
    stage.preserve();
    Ok(())
}

pub(crate) fn stage_profile(state: &LauncherState) -> [u8; 32] {
    Sha256::digest(state.data_dir.as_os_str().as_encoded_bytes()).into()
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RestoreLock {
    token: Uuid,
    instance_id: String,
    original: Option<RestoreIdentity>,
    published: String,
}

pub(crate) fn published_hash(token: Uuid, instance: &Instance, files: &[FileRecord]) -> Result<String, String> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &(token, file_identity(instance), files)).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn unmarked(path: &Path) -> bool {
    fs::symlink_metadata(path.join(crate::pack_staging::KEPT_STAGE_MARKER))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Whether a file in `root` was written after `time`. Only metadata is read.
pub(crate) fn written_after(root: &Path, time: std::time::SystemTime) -> bool {
    fn visit(dir: &Path, depth: usize, walked: &mut usize, time: std::time::SystemTime) -> bool {
        let Ok(entries) = fs::read_dir(dir) else { return true };
        for entry in entries {
            *walked += 1;
            let Ok(entry) = entry else { return true };
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else { return true };
            if *walked > MAX_TREE_FILES * 2 || depth > MAX_TREE_DEPTH {
                return true;
            }
            if metadata.is_dir() {
                // As in the instance inventory: launcher scratch is no part of it. The
                // inventory still finds an interrupted update in the history.
                let left_out = depth == 1 && is_runtime_scratch(dir) && runtime_directory_name(&path)
                    || depth == 0 && is_resource_history(&path);
                if !left_out && visit(&path, depth + 1, walked, time) {
                    return true;
                }
            } else if !metadata.is_file() || metadata.modified().map_or(true, |modified| modified > time) {
                return true;
            }
        }
        false
    }
    visit(root, 0, &mut 0, time)
}

// A profile can have many instances in one staging folder. Only the exact
// published inventory and the matching pre-swap backup justify removal.
// This runs before the window shows the library, at every start while it keeps
// a copy, so the checks that only read metadata come before any hashing.
pub(crate) fn finish_restore_cleanup(
    state: &LauncherState, stage: &Path, saved: &RestoreLock, locked: std::time::SystemTime,
) -> Option<()> {
    let current = instance(&state.snapshot().ok()?, &saved.instance_id).ok()?;
    let live = checked_absolute(Path::new(&current.game_directory)).ok()?;
    let paths = RestorePaths::new(&live, saved.token).ok()?;
    if paths.stage != stage || directory_present(stage).ok()? || !unmarked(&live) {
        return None;
    }
    let previous = if directory_present(&paths.previous).ok()? {
        if !unmarked(&paths.previous) || paths.previous.canonicalize().ok()?.file_name() != paths.previous.file_name() {
            return None;
        }
        let folder = backup_folder(state, &current.id).ok()?;
        Some(verify_archive(&folder, saved.original.as_ref()?, &current.id).ok()?)
    } else {
        None
    };
    // The lock was written before the swap. A later write, even of the same bytes, keeps the copy.
    if written_after(&live, locked) {
        return None;
    }
    // Up to 0.8.0-beta.4 the history of finished updates was published too.
    let files = [InventoryScope::Instance, InventoryScope::InstanceAndHistory].into_iter().find_map(|scope| {
        let files = collect_files_in_scope(&live, scope, None).ok()?;
        (published_hash(saved.token, &current, &files).ok()? == saved.published).then_some(files)
    })?;
    if let Some((archive, original)) = previous {
        // Scratch an earlier game left is no part of the backup either.
        if !matches_original_inventory(&paths.previous, &original.files).ok()? {
            return None;
        }
        // Check the backup bytes for anything absent from the new live copy.
        let mut file = fs::File::open(archive).ok()?;
        preflight_zip_file(&mut file, MAX_ZIP_ENTRIES as u64, u64::MAX).ok()?;
        let mut zip = ZipArchive::new(file).ok()?;
        for file in original.files {
            if files.binary_search_by(|item| item.relative.cmp(&file.relative)).is_ok_and(|i| files[i] == file) {
                continue;
            }
            let mut entry = zip.by_name(&file.relative).ok()?.take(file.size + 1);
            let mut hash = Sha256::new();
            if std::io::copy(&mut entry, &mut hash).ok()? != file.size || format!("{:x}", hash.finalize()) != file.sha256 {
                return None;
            }
        }
        // The swap was the last thing that ran before the launcher ended.
        if !crate::resource_history::carry_over(&paths.previous, &live) {
            return None;
        }
        // A second interruption now leaves a disposable stage.
        rename_owned_directory(&paths.previous, stage).ok()?;
        fs::remove_dir_all(stage).ok()?;
    }
    Some(())
}

pub(crate) fn claim_stage(state: &LauncherState, path: &Path, orphan: bool) -> Option<fs::File> {
    const MAX_LOCK_BYTES: u64 = 4096;
    let mut lock = stage_lock_options().open(path.with_extension("lock")).ok()?;
    lock.try_lock().ok()?;
    let mut owner = Vec::new();
    if (&mut lock).take(MAX_LOCK_BYTES + 1).read_to_end(&mut owner).ok()? > MAX_LOCK_BYTES as usize {
        return None;
    }
    if owner.is_empty() {
        return (!orphan).then_some(lock);
    }
    let extra = owner.strip_prefix(&stage_profile(state))?;
    let token = stage_token(path.file_name()?.to_str()?, ".restore-")?;
    if !orphan {
        let previous = path.with_file_name(format!(".before-restore-{token}"));
        if directory_present(&previous).ok()? {
            return None;
        }
        if extra.is_empty() {
            return Some(lock);
        }
    }
    let saved: RestoreLock = serde_json::from_slice(extra).ok()?;
    if saved.token != token {
        return None;
    }
    if orphan {
        // The cached intent scan can predate this lock.
        if pending_restore_tokens(state)?.contains(&token) {
            return None;
        }
        let locked = lock.metadata().ok()?.modified().ok()?;
        finish_restore_cleanup(state, path, &saved, locked)?;
    }
    Some(lock)
}

pub(crate) fn sweep_stages(state: &LauncherState, parent: &Path, legacy: bool, matches: impl Fn(&str) -> bool) {
    if checked_absolute(parent).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(parent) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let (name, orphan) = match name.strip_suffix(".lock") {
            Some(stage) if stage_token(stage, ".restore-").is_some() => (stage, true),
            _ => (name, false),
        };
        let path = parent.join(name);
        if !matches(name) || directory_present(&path).ok() != Some(!orphan) {
            continue;
        }
        let lock_path = path.with_extension("lock");
        if checked_absolute(&lock_path).is_err() {
            continue;
        }
        let lock = match fs::symlink_metadata(&lock_path) {
            Ok(metadata) if metadata.is_file() => {
                let Some(lock) = claim_stage(state, &path, orphan) else { continue };
                Some(lock)
            }
            // Old clones include recovery copies promised to the user on a failed publish.
            Err(e) if legacy && !orphan && !name.starts_with(".clone-")
                && e.kind() == std::io::ErrorKind::NotFound && old_stage(&path) => None,
            _ => continue,
        };
        if !orphan && (!unmarked(&path) || fs::remove_dir_all(&path).is_err()) {
            continue;
        }
        if lock.is_some() {
            drop(lock);
            let _ = fs::remove_file(lock_path);
        }
    }
}

/// Restore one hidden instance to the library. Showing a loader parent
/// also detaches the named instances that caused it to be hidden, otherwise the
/// next scan would hide it again.
pub(crate) fn restore_instance_inner(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Instance, String> {
    let _guard = state.operation.try_lock().map_err(|_| "已有安装或启动准备任务运行，请等待完成")?;
    // Allowed while a restore is unfinished: a hidden instance has no page to recover it from.
    state.update(|data| {
        let index = data
            .instances
            .iter()
            .position(|instance| instance.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        let (version_id, game_folder) = {
            let record = &mut data.instances[index];
            record.hidden = false;
            record.folder_missing_since = None;
            if !record.is_version_folder() {
                return Ok(record.clone());
            }
            (record.version_id.clone(), record.game_folder.clone())
        };
        for other in &mut data.instances {
            if other.derived_from.as_deref() == Some(version_id.as_str())
                && crate::models::same_game_folder_path(&other.game_folder, &game_folder)
            {
                other.derived_from = None;
            }
        }
        Ok(data.instances[index].clone())
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedInstance {
    pub(crate) instance_id: String,
    name: String,
    kind: RestoreKind,
    pub(crate) missing: bool,
}

#[tauri::command]
pub fn list_interrupted_instances(
    state: State<'_, Arc<LauncherState>>,
) -> AppResult<Vec<InterruptedInstance>> {
    interrupted_instances(&state).map_err(crate::errors::expected)
}

pub(crate) fn interrupted_instances(state: &LauncherState) -> Result<Vec<InterruptedInstance>, String> {
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    let mut pending = Vec::new();
    if !directory_present(&root)? {
        return Ok(pending);
    }
    // Older scans could expire a record while its directory was parked.
    let data = state.snapshot()?;
    let records: BTreeMap<_, _> = data.instances.iter().map(|item| (item.id.as_str(), item)).collect();
    for entry in fs::read_dir(&root).map_err(|error| error.to_string())? {
        let Ok(entry) = entry else {
            eprintln!("[voxelight/instances] cannot read a backup directory entry");
            continue;
        };
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            eprintln!("[voxelight/instances] invalid backup directory name");
            continue;
        };
        let read = || -> Result<Option<RestoreIntent>, String> {
            if !entry.file_type().map_err(|error| error.to_string())?.is_dir() {
                return Ok(None);
            }
            validate_id(id)?;
            read_intent(&safe_join(&root, id)?)
        };
        let current = records.get(id).copied();
        let intent = match read() {
            Ok(None) => continue,
            Ok(Some(intent)) if restore_at_work(&intent) => continue,
            Ok(Some(intent)) if intent.before.id == id && validate_intent(&intent, current.unwrap_or(&intent.before)).is_ok() => intent,
            _ => {
                eprintln!("[voxelight/instances] cannot read the restore intent for {id:?}");
                continue;
            }
        };
        pending.push(InterruptedInstance {
            instance_id: intent.before.id.clone(),
            name: current.unwrap_or(&intent.before).name.clone(),
            kind: intent.kind,
            missing: current.is_none_or(|item| item.hidden || item.folder_missing_since.is_some()),
        });
    }
    Ok(pending)
}

/// A restore or a pack update holds the lock beside its stage until it ends.
pub(crate) fn restore_at_work(intent: &RestoreIntent) -> bool {
    RestorePaths::new(Path::new(&intent.before.game_directory), intent.token)
        .ok()
        .and_then(|paths| stage_lock_options().open(paths.stage.with_extension("lock")).ok())
        .is_some_and(|lock| matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

pub(crate) fn write_intent(folder: &Path, intent: &RestoreIntent) -> Result<(), String> {
    let output = safe_join(folder, RESTORE_INTENT)?;
    let temporary = safe_join(folder, &format!(".restore-intent-{}.part", Uuid::new_v4()))?;
    let bytes = serde_json::to_vec_pretty(intent).map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    // Same-volume rename which fails on existing target, also when another
    // process was active before the future profile lock. The helper supports
    // regular files in the same parent as well as directory moves.
    let result = written.and_then(|()| rename_owned_directory(&temporary, &output));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result.map_err(|e| format!("无法保存恢复记录：{e}"))
}

pub(crate) fn selected_archive(folder: &Path, id: Uuid) -> Result<(PathBuf, BackupManifest), String> {
    let path = safe_join(folder, &format!("{id}.zip"))?;
    let archive = read_backup(&path)?;
    Ok((path, archive))
}

pub(crate) fn identify_archive(id: Uuid, archive: &BackupManifest) -> Result<RestoreIdentity, String> {
    let bytes = serde_json::to_vec(archive).map_err(|e| e.to_string())?;
    Ok(RestoreIdentity {
        id,
        manifest_sha256: format!("{:x}", Sha256::digest(bytes)),
    })
}

pub(crate) fn verify_archive(
    folder: &Path,
    saved: &RestoreIdentity,
    expected_id: &str,
) -> Result<(PathBuf, BackupManifest), String> {
    let (path, archive) = selected_archive(folder, saved.id)?;
    if archive.instance.id != expected_id
        || saved.manifest_sha256 != identify_archive(saved.id, &archive)?.manifest_sha256
    {
        return Err("恢复记录对应的备份已改变".into());
    }
    Ok((path, archive))
}

/// The part of a registration its directory's files depend on. Which side of
/// a restore or pack update a registration is on is decided by this alone:
/// the rest (name, notes, launch and play time, settings) may have been
/// changed by the user since.
pub(crate) fn file_identity(value: &Instance) -> [&str; 5] {
    [
        &value.id,
        &value.game_directory,
        &value.version_id,
        &value.loader,
        &value.loader_version,
    ]
}

/// `current` moved from `from` to `to` field by field: a field still as
/// `from` has it takes `to`'s value, one changed since keeps its own.
pub(crate) fn rebase_registration(current: &Instance, from: &Instance, to: &Instance) -> Result<Instance, String> {
    let from = serde_json::to_value(from).map_err(|e| e.to_string())?;
    let to = serde_json::to_value(to).map_err(|e| e.to_string())?;
    let mut value = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let (Some(from), Some(to), Some(fields)) = (from.as_object(), to.as_object(), value.as_object_mut()) else {
        return Err("实例信息无效".into());
    };
    // Optional fields are absent from the backup when cleared.
    fields.retain(|key, value| to.contains_key(key) || from.get(key) != Some(value));
    for (key, target) in to {
        if fields.get(key) == from.get(key) {
            fields.insert(key.clone(), target.clone());
        }
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

pub(crate) fn reconcile_loader_parents(data: &mut Persisted, before: &Instance, after: &Instance) {
    if before.derived_from != after.derived_from {
        if let Some(parent) = &before.derived_from {
            release_loader_parent(data, parent, &before.game_folder);
        }
    }
    if !after.hidden && after.folder_missing_since.is_none() {
        if let Some(parent) = &after.derived_from {
            set_loader_parent_hidden(data, parent, &after.game_folder, true);
        }
    }
}

/// Moves the registered instance from `from` to `to` (see
/// `rebase_registration`). Its file identity must be one of theirs; any other
/// belongs to a change this swap does not know.
pub(crate) fn rebase_registered_instance(state: &LauncherState, from: &Instance, to: &Instance) -> Result<Instance, String> {
    state.update(|data| {
        let value = data
            .instances
            .iter_mut()
            .find(|entry| entry.id == from.id)
            .ok_or("实例已被移除")?;
        if file_identity(value) != file_identity(from) && file_identity(value) != file_identity(to) {
            return Err("当前实例信息已改变".into());
        }
        let rebased = rebase_registration(value, from, to)?;
        let previous = std::mem::replace(value, rebased.clone());
        reconcile_loader_parents(data, &previous, &rebased);
        Ok(rebased)
    })
}

pub(crate) fn replace_registered_instance(
    state: &LauncherState,
    expected: &Instance,
    replacement: &Instance,
) -> Result<(), String> {
    rebase_registered_instance(state, expected, replacement).map(|_| ())
}

pub(crate) fn restore_target(state: &LauncherState, current: &Instance) -> AppResult<PathBuf> {
    let data = state.snapshot()?;
    let registered = instance(&data, &current.id)?;
    if file_identity(&registered) != file_identity(current) {
        return Err("当前实例信息已改变".into());
    }
    restore_directory(state, &data.config, &registered)
}

pub(crate) fn restore_directory(state: &LauncherState, config: &crate::models::Config, current: &Instance) -> AppResult<PathBuf> {
    require_no_pending_conversion(state, current)?;
    crate::instance_profiles::require_isolated_instance(current)
        .map_err(crate::errors::expected)?;
    let directory = crate::instance_paths::game_directory(config, &current.version_id, Some(current))?;
    let target = state.games.require_directory_stopped(&directory, Some(&current.id), false)?;
    let configured = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let configured = crate::storage::canonical_game_directory(&configured)?;
    let profile = crate::storage::canonical_game_directory(&state.data_dir)?;
    let source = build_checkout();
    let contains = |parent: &Path, child: &Path| crate::storage::directory_tail(child, parent).is_some();
    let overlaps = |a: &Path, b: &Path| contains(a, b) || contains(b, a);
    // Only an independent instance directory can be replaced in place.
    if contains(&target, &configured) || overlaps(&target, &profile) || source.as_deref().is_some_and(|source| contains(&target, source)) {
        return Err(SHARED_ROOT_RESTORE.into());
    }
    Ok(directory)
}

/// The checkout a development build runs from, which a restore must not
/// replace; it may not exist where the build runs.
#[cfg(any(test, debug_assertions))]
pub(crate) fn build_checkout() -> Option<PathBuf> {
    crate::storage::canonical_game_directory(Path::new(env!("CARGO_MANIFEST_DIR"))).ok()
}

/// A release build names no folder of the machine that built it: the path
/// remapping never rewrites a value env! compiles in.
#[cfg(not(any(test, debug_assertions)))]
pub(crate) fn build_checkout() -> Option<PathBuf> {
    None
}

pub(crate) const SHARED_ROOT_RESTORE: &str = "共享游戏根目录或启动器目录不能原地恢复。请将备份导入为新的独立实例。";

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub instance: Instance,
    pub previous_backup: Option<InstanceBackup>,
    pub previous_directory: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RecoverRestoreResult {
    pub instance: Instance,
    pub previous_backup: Option<InstanceBackup>,
    pub preserved_directory: Option<String>,
}

#[tauri::command]
pub async fn restore_instance_backup(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    backup_id: String,
    request_id: Option<String>,
) -> AppResult<RestoreResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state.operation.lock().await;
            let label = instance(&state.snapshot()?, &instance_id)?.name;
            let task = state.control.begin_with_display("restore", &instance_id, "恢复实例备份", &label)?;
            let arc = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || restore_inner(&arc, &instance_id, &backup_id))
                .await
                .unwrap_or_else(|e| Err(AppError::internal(format!("恢复任务异常：{e}"))));
            state
                .control
                .finish(&task, result.as_ref().err().map(backup_task_error));
            result
        })
        .await
}

pub(crate) fn backup_task_error(error: &AppError) -> &str {
    error.detail.as_deref().unwrap_or(&error.code)
}

#[tauri::command]
pub async fn recover_instance_restore(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    request_id: Option<String>,
) -> AppResult<RecoverRestoreResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state.operation.lock().await;
            validate_id(&instance_id)?;
            let label = state.snapshot()?.instances.into_iter()
                .find(|item| item.id == instance_id)
                .map_or_else(|| instance_id.clone(), |item| item.name);
            let task = state
                .control
                .begin_with_display("restore", &instance_id, "恢复中断的实例备份", &label)?;
            let arc = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || recover_restore_inner(&arc, &instance_id))
                .await
                .unwrap_or_else(|e| Err(AppError::internal(format!("恢复任务异常：{e}"))));
            state
                .control
                .finish(&task, result.as_ref().err().map(backup_task_error));
            result
        })
        .await
}

pub(crate) fn recover_restore_inner(state: &LauncherState, instance_id: &str) -> AppResult<RecoverRestoreResult> {
    let data = state.snapshot()?;
    let registered = data.instances.iter().find(|item| item.id == instance_id);
    let folder = backup_folder(state, instance_id)?;
    let intent = read_intent(&folder)
        .map_err(|err| match registered {
            Some(item) => RecoveryPaths::current(Path::new(&item.game_directory)).error("backup.restoreRecoveryRequired", err),
            None => AppError::new("backup.restoreRecoveryRequired").with_detail(err),
        })?
        .ok_or_else(|| AppError::new("backup.restoreRecoveryMissing"))?;
    let current = registered.unwrap_or(&intent.before);
    if current.id != instance_id {
        return Err(AppError::new("backup.restoreRecoveryRequired"));
    }
    let directory = restore_directory(state, &data.config, current)?;
    let paths = intent_paths(&intent, current, &directory).map_err(|err| {
        RecoveryPaths::current(&directory).error("backup.restoreRecoveryRequired", err)
    })?;
    recover_with_control(state, &folder, &intent, &paths, registered, Some(state)).map_err(|err| {
        if err == crate::downloads::CANCELLED {
            crate::errors::expected(err)
        } else {
            paths.locations(&intent).error("backup.restoreRecoveryRequired", err)
        }
    })
}

pub(crate) fn recover_with_state(
    state: &LauncherState,
    folder: &Path,
    intent: &RestoreIntent,
    paths: &RestorePaths,
    registered: Option<&Instance>,
) -> Result<RecoverRestoreResult, String> {
    // A failed swap must roll back even if cancellation is pending.
    recover_with_control(state, folder, intent, paths, registered, None)
}

fn recover_with_control(
    state: &LauncherState,
    folder: &Path,
    intent: &RestoreIntent,
    paths: &RestorePaths,
    registered: Option<&Instance>,
    control: Option<&LauncherState>,
) -> Result<RecoverRestoreResult, String> {
    let current = registered.unwrap_or(&intent.before);
    // Only what the files depend on says which side the registration is on;
    // a rename, launch time or play time written since stays the user's.
    let identity = file_identity(current);
    if identity != file_identity(&intent.before) && identity != file_identity(&intent.after) {
        return Err("实例已改变，已保留恢复副本".into());
    }

    // A pending recovery should validate against the pinned archive inventory
    // without selecting another user's game or accepting an unrelated snapshot.
    let original = intent
        .original
        .as_ref()
        .map(|backup| verify_archive(folder, backup, &current.id))
        .transpose()?;
    if registered.is_none() {
        // An expired registration may only be rebuilt from the matching pre-swap
        // backup at an instance path owned by a configured game folder.
        let data = state.snapshot()?;
        let owned = data.config.game_folder_roots().iter().any(|folder| {
            let Ok(root) = crate::storage::configured_game_root(Path::new(folder)) else { return false };
            let relative = if current.is_version_folder() {
                format!("versions/{}", current.version_id)
            } else {
                format!("instances/{}", current.id)
            };
            safe_join(&root, &relative).is_ok_and(|path| {
                crate::storage::directory_tail(&paths.live, &path).is_some_and(|tail| tail.as_os_str().is_empty())
            })
        });
        let (_, backup) = original.as_ref().ok_or("恢复记录与当前实例不一致")?;
        if !owned || !same_instance(&backup.instance, current)?
            || data.instances.iter().any(|item| crate::models::same_game_folder_path(&item.game_directory, &current.game_directory))
        {
            return Err("恢复记录与当前实例不一致".into());
        }
    }
    let selected = selected_files(folder, intent, &current.id)?;
    recover_layout_controlled(
        paths,
        original.as_ref().map(|(_, backup)| backup.files.as_slice()),
        &selected,
        control,
    )?;
    // Fields still as the swap wrote them go back; nothing to write when the
    // registration never left `before`.
    let instance = if registered.is_none() {
        state.update(|data| {
            if data.instances.iter().any(|item| item.id == current.id
                || crate::models::same_game_folder_path(&item.game_directory, &current.game_directory))
            {
                return Err("当前实例信息已改变".into());
            }
            data.instances.push(current.clone());
            reconcile_loader_parents(data, &intent.after, current);
            Ok(current.clone())
        })?
    } else if same_instance(&rebase_registration(current, &intent.after, &intent.before)?, current)? {
        current.clone()
    } else {
        rebase_registered_instance(state, &intent.after, &intent.before)?
    };
    let previous_backup = original
        .map(|(path, archive)| {
            fs::metadata(&path).map(|stat| {
                backup_entry(
                    &path,
                    &intent.original.as_ref().unwrap().id.to_string(),
                    stat.len(),
                    &archive,
                )
            })
        })
        .transpose()
        .map_err(|e| e.to_string())?;
    // Until the marker is durable the intent must protect this copy from cleanup.
    let preserved_directory = if directory_present(&paths.stage)? {
        let marker = safe_join(&paths.stage, crate::pack_staging::KEPT_STAGE_MARKER)?;
        fs::OpenOptions::new().write(true).create(true).truncate(false).open(marker)
            .and_then(|file| file.sync_all())
            .map_err(|e| format!("无法标记保留的恢复副本：{e}"))?;
        Some(paths.stage.to_string_lossy().into_owned())
    } else {
        None
    };
    clear_intent(folder)?;
    if intent.kind == RestoreKind::PackUpdate {
        let _ = fs::remove_file(pack_manifest_path(folder, intent.token)?);
    }
    Ok(RecoverRestoreResult {
        instance,
        previous_backup,
        preserved_directory,
    })
}

/// The files the intent's stage must hold: the selected backup's inventory,
/// or the file list a pack update recorded (checked against its hash).
pub(crate) fn selected_files(folder: &Path, intent: &RestoreIntent, instance_id: &str) -> Result<Vec<FileRecord>, String> {
    match intent.kind {
        RestoreKind::Backup => verify_archive(folder, &intent.selected, instance_id).map(|(_, archive)| archive.files),
        RestoreKind::PackUpdate => read_pack_manifest(folder, intent),
    }
}

/// A pack update's stage file list: beside the intent, which stays small
/// however many files a pack has.
pub(crate) fn pack_manifest_path(folder: &Path, token: Uuid) -> Result<PathBuf, String> {
    safe_join(folder, &format!("pack-update-{token}.json"))
}

pub(crate) const MAX_PACK_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

/// Writes the list without replacing anything and returns its hash.
pub(crate) fn write_pack_manifest(folder: &Path, token: Uuid, files: &[FileRecord]) -> Result<String, String> {
    let output = pack_manifest_path(folder, token)?;
    let temporary = safe_join(folder, &format!(".pack-update-{}.part", Uuid::new_v4()))?;
    let bytes = serde_json::to_vec(files).map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|()| rename_owned_directory(&temporary, &output));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|e| format!("无法保存更新文件清单：{e}"))?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

pub(crate) fn read_pack_manifest(folder: &Path, intent: &RestoreIntent) -> Result<Vec<FileRecord>, String> {
    let path = pack_manifest_path(folder, intent.token)?;
    let mut file = fs::File::open(&path).map_err(|e| format!("无法读取更新文件清单：{e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("更新文件清单路径无效".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_PACK_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PACK_MANIFEST_BYTES
        || format!("{:x}", Sha256::digest(&bytes)) != intent.selected.manifest_sha256
    {
        return Err("更新文件清单已改变".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("更新文件清单无效：{e}"))
}

pub(crate) fn clear_intent(folder: &Path) -> Result<(), String> {
    fs::remove_file(safe_join(folder, RESTORE_INTENT)?)
        .map_err(|e| format!("无法清除恢复记录：{e}"))
}

pub(crate) fn matches_original_inventory(path: &Path, original: &[FileRecord]) -> Result<bool, String> {
    original_inventory_matches(path, original, None)
}

fn original_inventory_matches(
    path: &Path, original: &[FileRecord], control: Option<&LauncherState>,
) -> Result<bool, String> {
    // Pre-C2 restore journals may include scratch in their automatic backup.
    // Respect those manifests instead of silently ignoring recorded files.
    let contains_legacy_scratch = original.iter().any(|file| {
        let mut components = Path::new(&file.relative).components();
        components.next().is_some_and(|part| is_runtime_scratch(Path::new(part.as_os_str())))
            && components.next().is_some_and(|part| runtime_directory_name(Path::new(part.as_os_str())))
            && components.next().is_some()
    });
    if contains_legacy_scratch {
        return Ok(collect_files_controlled(path, control)? == original);
    }
    if collect_instance_files_controlled(path, control)? == original {
        return Ok(true);
    }
    // Backups up to 0.8.0-beta.4 also hold the history of finished updates.
    let with_history = original.iter().any(|file| {
        file.relative.split('/').next().is_some_and(|name| name.eq_ignore_ascii_case(RESOURCE_HISTORY))
    });
    Ok(with_history && collect_files_in_scope(path, InventoryScope::InstanceAndHistory, control)? == original)
}

#[cfg(test)]
pub(crate) fn recover_layout(
    paths: &RestorePaths, original: Option<&[FileRecord]>, selected: &[FileRecord],
) -> Result<(), String> {
    recover_layout_controlled(paths, original, selected, None)
}

/// Recover only known layouts and never replace an unrelated or modified live
/// directory. Compare both stage presence and file inventories; old and new
/// may be byte-identical and an empty folder is not equivalent to no folder.
fn recover_layout_controlled(
    paths: &RestorePaths,
    original: Option<&[FileRecord]>,
    selected: &[FileRecord],
    control: Option<&LauncherState>,
) -> Result<(), String> {
    let checkpoint = || control.map_or(Ok(()), sync_checkpoint);
    let (has_live, has_previous, has_stage) = (
        directory_present(&paths.live)?,
        directory_present(&paths.previous)?,
        directory_present(&paths.stage)?,
    );
    if has_stage {
        let mut files = collect_files_controlled(&paths.stage, control)?;
        // Recovery can stop between marking the copy and clearing the intent.
        if !selected.iter().any(|file| file.relative == crate::pack_staging::KEPT_STAGE_MARKER) {
            files.retain(|file| file.relative != crate::pack_staging::KEPT_STAGE_MARKER || file.size != 0);
        }
        if files != selected {
            return Err("暂存恢复目录已改变，已保留所有文件".into());
        }
    }
    if has_previous {
        let original = original.ok_or("恢复前没有活动目录，发现非预期副本")?;
        if !original_inventory_matches(&paths.previous, original, control)? {
            return Err("恢复前目录校验失败，已保留所有文件".into());
        }
        if has_live && (has_stage || collect_files_controlled(&paths.live, control)? != selected) {
            return Err("活动目录不符合本次恢复记录，未覆盖".into());
        }
        // Once the first move starts, finish the swap without interruption.
        checkpoint()?;
        if has_live {
            rename_owned_directory(&paths.live, &paths.stage)
                .map_err(|e| format!("无法保留已发布的备份副本：{e}"))?;
        }
        // If interrupted after parking the selected live, a later recover sees
        // active missing with a verified previous and can resume just this move.
        return rename_owned_directory(&paths.previous, &paths.live)
            .map_err(|e| format!("无法复位恢复前目录：{e}"));
    }
    if let Some(original) = original {
        if !has_live || !original_inventory_matches(&paths.live, original, control)? {
            return Err("恢复前目录不存在或与备份不符，未覆盖活动目录".into());
        }
        checkpoint()?;
    } else if has_live {
        if has_stage || collect_files_controlled(&paths.live, control)? != selected {
            return Err("活动目录不符合本次恢复记录，未覆盖".into());
        }
        checkpoint()?;
        rename_owned_directory(&paths.live, &paths.stage)
            .map_err(|e| format!("无法保留已发布的备份副本：{e}"))?;
    } else {
        checkpoint()?;
    }
    Ok(())
}

/// An automatic switch backup can reuse an ordinary backup. Check the
/// archived dependency against the staged child and the parent it would
/// actually use before touching the live files.
fn check_inherited_loader(backup: &BackupManifest, current: &Instance, stage: &Path) -> AppResult<()> {
    let expected = crate::instance_dependencies::dependencies(&backup.dependencies)
        .ok().and_then(|(_, loader)| loader)
        .or_else(|| {
            let saved = &backup.instance;
            (backup.loader_switch && !saved.loader_version.is_empty())
                .then(|| (saved.loader.clone(), saved.loader_version.clone()))
        });
    let Some((kind, build)) = expected else { return Ok(()) };
    let id = &current.version_id;
    let bytes = crate::storage::read_local_profile(&safe_join(stage, &format!("{id}.json"))?, id)?;
    let profile = crate::merged_profile::normalized(crate::sources::parse_json(&bytes)?);
    let Some(parent) = crate::merged_profile::parent(&profile, id) else { return Ok(()) };
    let root = crate::storage::configured_game_root(Path::new(&current.game_folder))?;
    // Match launch-time library overrides. A recorded build alone cannot
    // override the library inherited from the current parent.
    let parent = crate::version_profiles::resolve_local_chain(&root, parent, None, &[])
        .map_err(|_| AppError::new("backup.loaderChanged"))?;
    let mut effective = crate::merged_profile::merge_metadata(&parent, &profile)?;
    effective["launcherMetadata"] = serde_json::Value::Null;
    let base = parent["_launcherBaseId"].as_str().unwrap_or_default();
    if !crate::version_context::profile_loader(&effective).is_some_and(|(loader, version)| {
        loader == kind && version.strip_prefix(&format!("{base}-")).unwrap_or(&version) == build
    }) {
        return Err(AppError::new("backup.loaderChanged"));
    }
    Ok(())
}

pub(crate) fn restore_inner(
    state: &LauncherState,
    instance_id: &str,
    backup_id: &str,
) -> AppResult<RestoreResult> {
    restore_inner_using(
        state,
        instance_id,
        backup_id,
        rename_owned_directory,
        replace_registered_instance,
    )
}

pub(crate) fn restore_inner_using(
    state: &LauncherState,
    instance_id: &str,
    backup_id: &str,
    move_dir: impl FnMut(&Path, &Path) -> std::io::Result<()>,
    replace: impl FnOnce(&LauncherState, &Instance, &Instance) -> Result<(), String>,
) -> AppResult<RestoreResult> {
    let current = instance(&state.snapshot()?, instance_id)?;
    let directory = restore_target(state, &current)?;
    let folder = backup_folder(state, instance_id)?;
    match read_intent(&folder) {
        Ok(None) => (),
        Ok(Some(pending)) => {
            let locations = intent_paths(&pending, &current, &directory).map_or_else(
                |_| RecoveryPaths::current(&directory).of(pending.kind),
                |paths| paths.locations(&pending),
            );
            return Err(locations.error(
                "backup.restoreRecoveryRequired",
                "此实例有未完成的恢复，请先显式恢复",
            ));
        }
        Err(error) => {
            return Err(
                RecoveryPaths::current(&directory).error("backup.restoreRecoveryRequired", error)
            )
        }
    }

    let selected_id = Uuid::parse_str(backup_id).map_err(|_| AppError::new("backup.notFound"))?;
    if selected_id.to_string() != backup_id {
        return Err(AppError::new("backup.notFound"));
    }
    let (archive, metadata) = selected_archive(&folder, selected_id)
        .map_err(|e| AppError::new("backup.invalid").with_detail(e))?;
    if metadata.instance.id != instance_id {
        return Err(AppError::new("backup.notFound"));
    }
    // A backup of another kind of instance keeps the id but not the layout:
    // the backup a conversion takes first is of the managed instance, without
    // `<name>.json`. Restoring it in place would delete the version profile
    // and turn the record back into a managed one inside versions/. It can
    // still be imported as a new instance.
    if metadata.instance.is_version_folder() != current.is_version_folder()
        || (current.is_version_folder()
            && !metadata.instance.version_id.eq_ignore_ascii_case(&current.version_id))
    {
        return Err(AppError::new(crate::errors::BACKUP_KIND_MISMATCH));
    }
    let mut restored = metadata.instance.clone();
    validate_id(&restored.version_id)?;
    restored.game_directory = current.game_directory.clone();
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&directory, token)?;
    let parent = directory.parent().ok_or("实例目录无效")?;
    crate::disk_space::require_import_space(
        crate::file_inventory::total_size(&metadata.files), crate::disk_space::available_space(parent),
    )?;
    let mut staging = StagingDirectory::create_locked(paths.stage.clone())?;
    if directory_present(&paths.previous)? {
        return Err("恢复副本目录已存在".into());
    }
    crate::archives::extract_zip_controlled(
        &archive,
        staging.path(),
        "",
        &["launcher-backup.json"],
        Some(state),
    )?;
    if collect_files_controlled(staging.path(), Some(state))? != metadata.files {
        return Err(AppError::new("backup.invalid"));
    }

    if current.is_version_folder() {
        check_inherited_loader(&metadata, &current, staging.path())?;
    }

    let (previous_backup, original) = if directory_present(&paths.live)? {
        crate::resource_deletion::recover_game_deletions(state, &paths.live)?;
        let backup = backup_inner(state, &current)?;
        let id = Uuid::parse_str(&backup.id).map_err(|_| "恢复前备份标识无效")?;
        let original = identify_archive(id, &read_backup(Path::new(&backup.path))?)?;
        (Some(backup), Some(original))
    } else {
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        (None, None)
    };
    sync_checkpoint(state)?;
    let intent = RestoreIntent {
        token,
        kind: RestoreKind::Backup,
        before: current.clone(),
        after: restored.clone(),
        original,
        selected: identify_archive(selected_id, &metadata)?,
    };
    save_intent(&mut staging, state, &folder, &intent, &metadata.files)?;

    swap_instance_directory_using(
        state,
        &folder,
        &intent,
        &paths,
        &current,
        &restored,
        move_dir,
        replace,
    )?;
    // The previous folder stays, and with it what could not move.
    let _ = crate::resource_history::carry_over(&paths.previous, &paths.live);
    Ok(RestoreResult {
        instance: restored,
        previous_backup,
        previous_directory: paths.locations(&intent).previous_directory,
    })
}

/// Publish the staged directory that `intent` records: park the live
/// directory, move the stage into place and update the registration. Any
/// failure rolls back from the durable intent; the intent is cleared only after
/// a complete publish. Restore uses it now; pack updates reuse it with their own
/// `after` registration.
#[allow(clippy::too_many_arguments)]
pub(crate) fn swap_instance_directory_using(
    state: &LauncherState,
    folder: &Path,
    intent: &RestoreIntent,
    paths: &RestorePaths,
    current: &Instance,
    after: &Instance,
    mut move_dir: impl FnMut(&Path, &Path) -> std::io::Result<()>,
    replace: impl FnOnce(&LauncherState, &Instance, &Instance) -> Result<(), String>,
) -> AppResult<()> {
    let publish = (|| -> Result<(), String> {
        if intent.original.is_some() {
            move_dir(&paths.live, &paths.previous).map_err(|e| e.to_string())?;
        }
        move_dir(&paths.stage, &paths.live).map_err(|e| e.to_string())?;
        replace(state, current, after)
    })();
    if let Err(error) = publish {
        let on_disk = state
            .snapshot()
            .and_then(|data| instance(&data, &current.id));
        return Err(
            match on_disk.and_then(|on_disk| recover_with_state(state, folder, intent, paths, Some(&on_disk))) {
                Ok(_) => paths.locations(intent).error("backup.restoreRolledBack", error),
                Err(recovery) => paths.locations(intent).error(
                    "backup.restoreRecoveryRequired",
                    format!("{error}; {recovery}"),
                ),
            },
        );
    }
    clear_intent(folder).map_err(|error| {
        paths
            .locations(intent)
            .error("backup.restoreRecoveryRequired", error)
    })
}
