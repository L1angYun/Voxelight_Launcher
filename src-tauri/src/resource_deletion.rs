//! Deleting several files of an instance at once, and finishing it after an interruption.

use crate::{
    errors::{AppResult, expected},
    instance_guards::require_target_stopped,
    resource_request::{ResourceKind, resource_file_name},
    state::LauncherState,
    storage::{linked, remove_emptied_dir, retry_transient_io, validate_id},
    version_context::reject_links,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, io::Read, path::{Path, PathBuf}};

/// Every resource writer's guard: the target's game is stopped and no restore
/// or pack update of the instance is unfinished.
pub(crate) fn require_resource_stopped(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> AppResult<()> {
    if let Some(id) = require_target_stopped(state, version_id, instance_id)? {
        crate::instance_guards::require_no_pending_restore(state, &id)?;
    }
    let data = state.snapshot()?;
    let instance = crate::instance_paths::target_instance(&data, version_id, instance_id)?;
    let game = crate::instance_paths::game_directory(&data.config, version_id, instance)?;
    recover_game_deletions(state, &game)?;
    Ok(())
}

pub(crate) const DELETE_STAGE_PREFIX: &str = ".launcher-delete-";
/// The batch's file list, locked while the batch runs.
pub(crate) const DELETE_INTENT: &str = "delete-intent.json";
/// Present once every file is in the stage: the deletion is final.
pub(crate) const DELETE_COMMITTED: &str = "committed";
pub(crate) const MAX_DELETE_INTENT_BYTES: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
pub(crate) struct DeleteIntent {
    pub(crate) files: Vec<DeleteEntry>,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct DeleteEntry {
    pub(crate) folder: String,
    pub(crate) name: String,
}

pub(crate) fn write_delete_intent(path: &Path, intent: &DeleteIntent) -> std::io::Result<fs::File> {
    use std::io::Write;
    let temporary = path.with_extension("part");
    let mut file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&temporary)?;
    file.lock()?;
    file.write_all(&serde_json::to_vec(intent)?)?;
    file.sync_all()?;
    crate::storage::publish_archive_file(&temporary, path)?;
    Ok(file)
}

pub(crate) fn deletion_warning(logs: &Path, message: &str) {
    let line = format!("{} [warn] [resources] {message}\n", chrono::Utc::now().to_rfc3339());
    if let Err(error) = crate::process_output::append_log(logs, &line) {
        eprintln!("[voxelight/resources] {message} (logging failed: {error})");
    }
}

/// Move every selected file into one stage, then delete the stage's files.
/// The stage records the batch first, so a launcher that exits midway puts
/// it back (or finishes a committed one) at the next start.
pub(crate) fn delete_batch_using(
    logs: &Path,
    paths: &[(PathBuf, ResourceKind)],
    file_names: &[String],
    folders: &HashSet<&str>,
    move_file: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> AppResult<()> {
    let directory = paths[0].0.parent().ok_or("资源目录无效")?;
    let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir(&stage).map_err(|e| format!("无法创建独立暂存目录：{e}"))?;
    let intent_path = stage.join(DELETE_INTENT);
    let committed = stage.join(DELETE_COMMITTED);
    // Two folders can have a file with the same name.
    let cleanup = |published: bool| {
        if published {
            let _ = retry_transient_io(|| fs::remove_file(&committed));
            let _ = retry_transient_io(|| fs::remove_file(&intent_path));
        }
        for folder in folders {
            let _ = remove_emptied_dir(&stage.join(folder));
        }
        let _ = remove_emptied_dir(&stage);
    };
    for folder in folders {
        if let Err(error) = fs::create_dir(stage.join(folder)) {
            cleanup(false);
            return Err(expected(format!("无法创建独立暂存目录：{error}")));
        }
    }
    let record = DeleteIntent {
        files: paths.iter().zip(file_names)
            .map(|((_, kind), name)| DeleteEntry { folder: kind.folder().into(), name: name.clone() })
            .collect(),
    };
    let intent = match write_delete_intent(&intent_path, &record) {
        Ok(intent) => intent,
        Err(error) => {
            cleanup(false);
            return Err(expected(format!("无法创建独立暂存目录：{error}")));
        }
    };
    let staged = |index: usize| stage.join(paths[index].1.folder()).join(&file_names[index]);
    let mut failed = None;
    for (index, name) in file_names.iter().enumerate() {
        if move_file(&paths[index].0, &staged(index)).is_err() {
            failed = Some((index, format!("无法删除资源文件：{name}")));
            break;
        }
    }
    if failed.is_none() {
        if let Err(error) = fs::OpenOptions::new().write(true).create_new(true).open(&committed)
            .and_then(|file| file.sync_all())
        {
            let _ = fs::remove_file(&committed);
            failed = Some((file_names.len(), format!("无法删除资源文件：{error}")));
        }
    }
    if let Some((count, message)) = failed {
        // Rollback must never overwrite a file that appeared at the original path.
        let mut removed = Vec::new();
        for i in (0..count).rev() {
            if move_file(&staged(i), &paths[i].0).is_err() {
                removed.push(format!("{}:{}", paths[i].1.project_type(), file_names[i]));
            }
        }
        if !removed.is_empty() {
            // The record stays, so the next start tries to put these back again.
            let detail = format!("{}{}", crate::errors::RESOURCE_DELETE_INCOMPLETE_PREFIX, stage.display());
            return Err(expected(detail).with_param("removed", removed));
        }
        drop(intent);
        cleanup(true);
        return Err(expected(message));
    }
    // Cleanup cannot turn an already committed deletion into a partial failure.
    // A file it cannot remove keeps the record for the next start.
    let mut kept = false;
    for index in 0..file_names.len() {
        let path = staged(index);
        if let Err(error) = retry_transient_io(|| fs::remove_file(&path)) {
            kept = true;
            deletion_warning(logs, &format!("kept {} for cleanup: {error}", path.display()));
        }
    }
    if !kept {
        drop(intent);
        cleanup(true);
    }
    Ok(())
}

/// Under the operation lock, put back a batch that stopped before it committed and
/// finish the cleanup of one that committed. Whatever cannot be reclaimed is
/// kept in its stage and logged.
pub(crate) fn recover_interrupted_deletions(state: &LauncherState) {
    let Ok(data) = state.snapshot() else { return };
    let mut games = HashSet::new();
    for folder in data.config.game_folder_roots() {
        let Ok(root) = crate::storage::configured_game_root(Path::new(&folder)) else { continue };
        if let Ok(entries) = fs::read_dir(root.join("versions")) {
            games.extend(entries.flatten().map(|entry| entry.path()));
        }
        games.insert(root);
    }
    for item in &data.instances {
        if let Ok(directory) = crate::instance_paths::game_directory(&data.config, &item.version_id, Some(item)) {
            games.insert(directory);
        }
    }
    for game in games {
        if let Err(error) = crate::resource_history::batch::recover_interrupted(state, &game) {
            deletion_warning(&state.data_dir.join("logs"), &format!("{}: {error}", game.display()));
            continue;
        }
        let _ = recover_game_deletions(state, &game);
        if let Err(error) = crate::local_import::recover(state, &game) {
            deletion_warning(&state.data_dir.join("logs"), &format!("{}: {error}", game.display()));
        }
        remove_empty_stages(&game);
    }
}

/// A scanner can hold the folders of a deletion longer than it waited. Without a record they are
/// only empty, and none that holds something is ever removed.
fn remove_empty_stages(game: &Path) {
    let folders = [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader].map(ResourceKind::folder);
    for directory in folders.map(|folder| game.join(folder)) {
        if reject_links(&directory).is_err() {
            continue;
        }
        for entry in fs::read_dir(&directory).into_iter().flatten().flatten() {
            let stage = entry.path();
            if entry.file_name().to_str().and_then(|name| crate::staging::stage_token(name, DELETE_STAGE_PREFIX)).is_none()
                || reject_links(&stage).is_err()
                || fs::read_dir(&stage).map_or(true, |mut inside| {
                    inside.any(|item| !item.is_ok_and(|item| item.file_name().to_str().is_some_and(|name| folders.contains(&name))))
                })
            {
                continue;
            }
            for folder in folders {
                let _ = fs::remove_dir(stage.join(folder));
            }
            let _ = fs::remove_dir(&stage);
        }
    }
}

// The stage in one resource folder can hold files from all three.
pub(crate) fn deletion_stages(game: &Path, include_unpublished: bool) -> Result<Vec<PathBuf>, String> {
    let mut stages = Vec::new();
    for kind in [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader] {
        let directory = game.join(kind.folder());
        reject_links(&directory)?;
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(crate::errors::RESOURCE_RECOVERY_REQUIRED.into()),
        };
        for entry in entries {
            let entry = entry.map_err(|_| crate::errors::RESOURCE_RECOVERY_REQUIRED)?;
            if entry.file_name().to_str().and_then(|name| crate::staging::stage_token(name, DELETE_STAGE_PREFIX)).is_none() {
                continue;
            }
            let stage = entry.path();
            reject_links(&stage)?;
            if entry.file_type().map_err(|_| crate::errors::RESOURCE_RECOVERY_REQUIRED)?.is_dir()
                && (stage.join(DELETE_INTENT).try_exists().unwrap_or(true)
                    || include_unpublished && stage.join(DELETE_INTENT).with_extension("part").try_exists().unwrap_or(true))
            {
                stages.push(stage);
            }
        }
    }
    Ok(stages)
}

pub(crate) fn deletion_pending(stage: &Path) -> String {
    format!("{}{}", crate::errors::RESOURCE_DELETE_INCOMPLETE_PREFIX, stage.display())
}

pub(crate) fn require_no_deletions(game: &Path) -> Result<(), String> {
    if let Some(stage) = deletion_stages(game, false)?.first() {
        return Err(deletion_pending(stage));
    }
    Ok(())
}

/// Only callers holding the operation lock may retry a deletion.
pub(crate) fn recover_game_deletions(state: &LauncherState, game: &Path) -> Result<(), String> {
    let stages = deletion_stages(game, true)?;
    if stages.is_empty() {
        return Ok(());
    }
    crate::resource_history::batch::require_idle(game)?;
    crate::instance_guards::require_directory_available(state, game)?;
    state.games.require_directory_stopped(game, None, false)?;
    let mut pending = None;
    for stage in stages {
        if let Err(error) = recover_deletion(&stage) {
            deletion_warning(&state.data_dir.join("logs"), &format!("{}: {error}", stage.display()));
            pending.get_or_insert_with(|| deletion_pending(&stage));
        }
    }
    pending.map_or(Ok(()), Err)
}

// An interrupted write can leave only the locked record and empty folders.
// Never discard the record if any staged resource or unknown entry remains.
pub(crate) fn reclaim_empty_deletion(stage: &Path, path: &Path, file: fs::File) -> Result<(), String> {
    for kind in [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader] {
        let folder = stage.join(kind.folder());
        if fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir() && !linked(&m)) {
            let _ = remove_emptied_dir(&folder);
        }
    }
    if !fs::read_dir(stage).is_ok_and(|mut entries| {
        matches!(entries.next(), Some(Ok(entry)) if entry.path() == path) && entries.next().is_none()
    }) {
        return Err(deletion_pending(stage));
    }
    drop(file);
    retry_transient_io(|| fs::remove_file(path))
        .and_then(|_| remove_emptied_dir(stage))
        .map_err(|error| error.to_string())
}

pub(crate) fn recover_deletion(stage: &Path) -> Result<(), String> {
    let intent_path = stage.join(DELETE_INTENT);
    reject_links(&intent_path)?;
    let mut intent = match fs::OpenOptions::new().read(true).write(true).open(&intent_path) {
        Ok(intent) => intent,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let path = intent_path.with_extension("part");
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && !linked(&meta) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                _ => return Err(deletion_pending(stage)),
            }
            // A later cleanup would invalidate any inventory that captured this file.
            let file = fs::OpenOptions::new().read(true).write(true).open(&path)
                .map_err(|_| deletion_pending(stage))?;
            file.try_lock().map_err(|_| deletion_pending(stage))?;
            return reclaim_empty_deletion(stage, &path, file);
        }
        Err(error) => return Err(format!("cannot open the deletion record in {}: {error}", stage.display())),
    };
    match intent.try_lock() {
        Ok(()) => {}
        // Another launcher is running this deletion.
        Err(fs::TryLockError::WouldBlock) => return Err(deletion_pending(stage)),
        Err(fs::TryLockError::Error(error)) => {
            return Err(format!("cannot lock the deletion record in {}: {error}", stage.display()))
        }
    }
    let mut bytes = Vec::new();
    (&mut intent).take(MAX_DELETE_INTENT_BYTES).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    let record: DeleteIntent = match serde_json::from_slice(&bytes) {
        Ok(record) => record,
        // Legacy writers could stop partway through the final file itself.
        Err(error) if error.is_eof() && (bytes.len() as u64) < MAX_DELETE_INTENT_BYTES => {
            return reclaim_empty_deletion(stage, &intent_path, intent);
        }
        Err(_) => return Err(format!("the deletion record in {} is invalid; its files are kept", stage.display())),
    };
    let game = stage.parent().and_then(Path::parent).ok_or("invalid resource folder")?;
    let committed = match fs::symlink_metadata(stage.join(DELETE_COMMITTED)) {
        Ok(meta) if meta.is_file() && !linked(&meta) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        _ => return Err(format!("cannot determine deletion phase in {}; its files are kept", stage.display())),
    };
    let kinds = [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader];
    let mut retained = Vec::new();
    for entry in &record.files {
        if validate_id(&entry.name).is_err() || !kinds.iter().any(|kind| {
            kind.folder() == entry.folder && kind.accepts(resource_file_name(&entry.name).0)
        }) {
            return Err(format!("the deletion record in {} is invalid; its files are kept", stage.display()));
        }
        let staged = stage.join(&entry.folder).join(&entry.name);
        reject_links(&staged)?;
        match fs::symlink_metadata(&staged) {
            Ok(meta) if meta.is_file() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => {
                retained.push(staged.display().to_string());
                continue;
            }
        }
        let reclaimed = if committed {
            match retry_transient_io(|| fs::remove_file(&staged)) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        } else {
            // Never over a file that appeared at the original path since.
            let destination = game.join(&entry.folder).join(&entry.name);
            reject_links(&destination)?;
            crate::storage::publish_archive_file(&staged, &destination)
        };
        if reclaimed.is_err() {
            retained.push(staged.display().to_string());
        }
    }
    if !retained.is_empty() {
        return Err(format!("an interrupted deletion kept these files: {}", retained.join(", ")));
    }
    drop(intent);
    let _ = retry_transient_io(|| fs::remove_file(stage.join(DELETE_COMMITTED)));
    let _ = retry_transient_io(|| fs::remove_file(&intent_path));
    for entry in &record.files {
        let _ = remove_emptied_dir(&stage.join(&entry.folder));
    }
    remove_emptied_dir(stage).map_err(|error| format!("cannot remove {}: {error}", stage.display()))
}
