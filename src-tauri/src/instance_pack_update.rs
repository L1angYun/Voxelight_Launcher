//! Swapping the files of a modpack update in, with the old ones kept until it is done.

use crate::{
    errors::AppResult,
    file_inventory::{FileRecord, InventoryScope, collect_files_controlled, collect_instance_files_controlled, copy_into_snapshot, sync_checkpoint, total_size},
    instance_backups::{InstanceBackup, backup_inner, discard_backup, read_backup},
    instance_guards::{RecoveryPaths, RestoreIdentity, RestoreIntent, RestoreKind, RestorePaths, backup_folder, directory_present, intent_paths, read_intent},
    instance_restore::{SHARED_ROOT_RESTORE, identify_archive, pack_manifest_path, replace_registered_instance, restore_target, save_intent, swap_instance_directory_using, write_pack_manifest},
    models::Instance, staging::StagingDirectory, state::LauncherState, storage::rename_owned_directory,
};
use std::{fs, path::{Path, PathBuf}};
use uuid::Uuid;

/// Only the fresh automatic backup belongs to this preparation. Cancellation
/// can arrive during the initial copy, later downloads or final verification.
struct PreparationBackup {
    path: Option<PathBuf>,
    cancellation: crate::downloads::TaskCancellation,
}

impl Drop for PreparationBackup {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            if self.cancellation.check().is_err()
                && crate::storage::checked_absolute(path).is_ok()
                && path.parent().is_some_and(|folder| matches!(read_intent(folder), Ok(None)))
            {
                let _ = crate::storage::retry_transient_io(|| fs::remove_file(path));
            }
        }
    }
}

/// A pack update's copy of an instance: beside the live directory, owned by
/// this update until its intent takes it over.
pub(crate) struct PackStage {
    pub(crate) token: Uuid,
    pub(crate) paths: RestorePaths,
    pub(crate) staging: StagingDirectory,
    pub(crate) folder: PathBuf,
    pub(crate) original: RestoreIdentity,
    pub(crate) previous_backup: InstanceBackup,
    preparation: PreparationBackup,
    /// The live files as copied (instance scope).
    pub(crate) files: Vec<FileRecord>,
}

impl PackStage {
    pub(crate) fn path(&self) -> &Path {
        self.staging.path()
    }
}

pub(crate) struct PackUpdateDone {
    pub(crate) instance: Instance,
    pub(crate) previous_backup: InstanceBackup,
    /// The old directory, kept when it changed while the update ran.
    pub(crate) previous_directory: Option<String>,
}

/// The directory a modpack update may replace: the same rules as a restore
/// (stopped, not a shared root), and no unfinished restore or update.
pub(crate) fn pack_update_target(state: &LauncherState, current: &Instance) -> AppResult<PathBuf> {
    let directory = restore_target(state, current).map_err(|error| {
        if error.detail.as_deref() == Some(SHARED_ROOT_RESTORE)
            || error.code == crate::errors::INSTANCE_SHARED_ROOT
        {
            crate::errors::expected(crate::errors::modpacks::SHARED_ROOT)
        } else {
            error
        }
    })?;
    let folder = backup_folder(state, &current.id)?;
    match read_intent(&folder) {
        Ok(None) => Ok(directory),
        Ok(Some(pending)) => {
            let locations = intent_paths(&pending, current, &directory).map_or_else(
                |_| RecoveryPaths::current(&directory).of(pending.kind),
                |paths| paths.locations(&pending),
            );
            Err(locations.error("backup.restoreRecoveryRequired", "此实例有未完成的恢复，请先显式恢复"))
        }
        Err(error) => Err(RecoveryPaths::current(&directory).error("backup.restoreRecoveryRequired", error)),
    }
}

/// An automatic backup of the live directory, then a verified copy of it
/// (instance scope) beside it, which the update changes. The drive needs room for
/// that copy and for the `added` bytes of new files.
pub(crate) fn stage_pack_update(state: &LauncherState, current: &Instance, added: u64) -> AppResult<PackStage> {
    stage_pack_update_using(state, current, added, &crate::disk_space::available_space)
}

pub(crate) fn stage_pack_update_using(
    state: &LauncherState,
    current: &Instance,
    added: u64,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> AppResult<PackStage> {
    let directory = pack_update_target(state, current)?;
    let folder = backup_folder(state, &current.id)?;
    // With no intent pending, a file list left by an update whose cleanup
    // failed belongs to nothing.
    sweep_pack_manifests(&folder);
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&directory, token)?;
    if directory_present(&paths.previous)? || directory_present(&paths.stage)? {
        return Err("更新副本目录已存在".into());
    }
    crate::resource_deletion::recover_game_deletions(state, &directory)?;
    let previous_backup = backup_inner(state, current)?;
    let preparation = PreparationBackup {
        path: (!previous_backup.reused).then(|| PathBuf::from(&previous_backup.path)),
        cancellation: state.control.task_cancellation(),
    };
    crate::test_points::at(&directory, "backup");
    let id = Uuid::parse_str(&previous_backup.id).map_err(|_| "更新前备份标识无效")?;
    let backed_up = read_backup(Path::new(&previous_backup.path))?;
    let original = identify_archive(id, &backed_up)?;
    let files = collect_instance_files_controlled(&directory, Some(state))?;
    // The copy is of what the backup holds: recovery restores the backup, and
    // the old directory is removed only while it still matches the copy.
    if files != backed_up.files {
        return Err(crate::errors::modpacks::PLAN_CHANGED.into());
    }
    let parent = directory.parent().ok_or("实例目录无效")?;
    if let Err(error) = crate::disk_space::require_import_space(total_size(&files).saturating_add(added), free_space(parent)) {
        let _ = discard_backup(state, &previous_backup);
        return Err(error.into());
    }
    let staging = StagingDirectory::create_locked(paths.stage.clone())?;
    copy_into_snapshot(&directory, staging.path(), &files, InventoryScope::Instance, Some(state))?;
    Ok(PackStage { token, paths, staging, folder, original, previous_backup, preparation, files })
}

/// Checks that the changed copy holds exactly `expected`, records the intent,
/// swaps the copy in like a restore (a failure rolls back from the intent),
/// then removes the previous directory: the automatic backup keeps it.
pub(crate) fn commit_pack_update(
    state: &LauncherState,
    stage: PackStage,
    current: &Instance,
    after: &Instance,
    expected: &[FileRecord],
) -> AppResult<PackUpdateDone> {
    commit_pack_update_using(state, stage, current, after, expected, rename_owned_directory, replace_registered_instance)
}

pub(crate) fn commit_pack_update_using(
    state: &LauncherState,
    stage: PackStage,
    current: &Instance,
    after: &Instance,
    expected: &[FileRecord],
    move_dir: impl FnMut(&Path, &Path) -> std::io::Result<()>,
    replace: impl FnOnce(&LauncherState, &Instance, &Instance) -> Result<(), String>,
) -> AppResult<PackUpdateDone> {
    let PackStage { token, paths, mut staging, folder, original, previous_backup, mut preparation, files } = stage;
    let actual = collect_files_controlled(staging.path(), Some(state))?;
    if !same_files(&actual, expected) {
        return Err(crate::errors::modpacks::STAGE_MISMATCH.into());
    }
    // The live directory must still be what was copied and backed up: the
    // intent describes it by that backup, and a change made meanwhile would
    // otherwise be parked out of sight.
    if collect_instance_files_controlled(&paths.live, Some(state))? != files {
        return Err(crate::errors::modpacks::PLAN_CHANGED.into());
    }
    let manifest_sha256 = write_pack_manifest(&folder, token, &actual)?;
    // The last point a cancel stops the update; the swap below runs to the end
    // or rolls back from the intent.
    let intent = RestoreIntent {
        token,
        kind: RestoreKind::PackUpdate,
        before: current.clone(),
        after: after.clone(),
        original: Some(original),
        selected: RestoreIdentity { id: token, manifest_sha256 },
    };
    let durable = sync_checkpoint(state).and_then(|()| save_intent(&mut staging, state, &folder, &intent, &actual));
    if let Err(error) = durable {
        let _ = fs::remove_file(pack_manifest_path(&folder, token)?);
        return Err(error.into());
    }
    // Recovery owns the backup as soon as the intent is durable.
    preparation.path = None;
    swap_instance_directory_using(state, &folder, &intent, &paths, current, after, move_dir, replace)?;
    let _ = fs::remove_file(pack_manifest_path(&folder, token)?);
    let carried = crate::resource_history::carry_over(&paths.previous, &paths.live);
    // The old directory goes only while it still is what the copy was made
    // from (the backup holds that); a change made during the update stays.
    if carried && directory_present(&paths.previous).unwrap_or(false)
        && collect_instance_files_controlled(&paths.previous, None).is_ok_and(|old| old == files)
    {
        // Removing a large folder takes a while. Under the stage's name, which
        // its lock still claims, the startup sweep finishes what an ended
        // process left; a folder kept on purpose never gets that name.
        let removed = if rename_owned_directory(&paths.previous, &paths.stage).is_ok() {
            &paths.stage
        } else {
            &paths.previous
        };
        crate::test_points::at(&paths.live, "cleanup");
        let _ = fs::remove_dir_all(removed);
    }
    let previous_directory = directory_present(&paths.previous)
        .unwrap_or(true)
        .then(|| paths.previous.to_string_lossy().into_owned());
    Ok(PackUpdateDone { instance: after.clone(), previous_backup, previous_directory })
}

/// The same files, names compared without case.
pub(crate) fn same_files(a: &[FileRecord], b: &[FileRecord]) -> bool {
    let keyed = |records: &[FileRecord]| {
        let mut keys: Vec<_> = records
            .iter()
            .map(|record| (record.relative.to_lowercase(), record.size, record.sha256.to_ascii_lowercase()))
            .collect();
        keys.sort();
        keys
    };
    keyed(a) == keyed(b)
}

/// Removes file lists (and their partial writes) of pack updates that have
/// no intent; called only while no intent is pending.
pub(crate) fn sweep_pack_manifests(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let token = name
            .strip_prefix("pack-update-")
            .and_then(|rest| rest.strip_suffix(".json"))
            .or_else(|| name.strip_prefix(".pack-update-").and_then(|rest| rest.strip_suffix(".part")));
        if token.is_some_and(|token| Uuid::parse_str(token).is_ok())
            && fs::symlink_metadata(entry.path()).is_ok_and(|stat| stat.is_file())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}
