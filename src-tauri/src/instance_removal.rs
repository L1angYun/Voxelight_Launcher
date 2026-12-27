//! Taking an instance off the list, bringing it back, and deleting its files.

use crate::{
    errors::{AppResult, expected},
    instance_profiles::{dependant_names, dependant_records},
    models::{Instance, Persisted},
    recycle_bin::recycle_path,
    state::{LauncherState, Shared},
    storage::safe_join,
};
use std::path::{Path, PathBuf};

/// Names shown in the delete confirmation before the user commits. Reading is
/// read-only and never touches a folder.
#[tauri::command]
pub async fn list_instance_dependants(
    state: Shared<'_>,
    instance_id: String,
) -> AppResult<Vec<String>> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || list_instance_dependants_inner(&state, &instance_id))
        .await
        .map_err(|error| expected(format!("检查实例依赖任务异常：{error}")))?
        .map_err(expected)
}

pub(crate) fn list_instance_dependants_inner(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Vec<String>, String> {
    let data = state.snapshot()?;
    let instance = data
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
    if !instance.is_version_folder() {
        return Ok(Vec::new());
    }
    let root = crate::storage::configured_game_root(Path::new(&instance.game_folder))?;
    dependant_names(state, &data, &root, &instance.version_id)
}

#[tauri::command]
pub fn list_hidden_instances(state: Shared<'_>) -> AppResult<Vec<Instance>> {
    Ok(hidden_instances(&state.snapshot()?))
}

pub(crate) fn hidden_instances(data: &Persisted) -> Vec<Instance> {
    data
        .instances
        .iter()
        .filter(|instance| instance.hidden && instance.folder_missing_since.is_none())
        .filter(|instance| {
            instance.game_folder.is_empty()
                || crate::models::same_game_folder_path(
                    &instance.game_folder,
                    &data.config.game_directory,
                )
        })
        .cloned()
        .collect()
}

#[tauri::command]
pub fn restore_instance(state: Shared<'_>, instance_id: String) -> AppResult<Instance> {
    crate::instance_restore::restore_instance_inner(&state, &instance_id).map_err(expected)
}

#[tauri::command]
pub fn remove_instance(state: Shared<'_>, instance_id: String, hide: Option<bool>) -> AppResult<Vec<Instance>> {
    remove_instance_inner(&state, &instance_id, hide.unwrap_or(false)).map_err(expected)
}

pub(crate) fn remove_instance_inner(
    state: &LauncherState,
    instance_id: &str,
    hide: bool,
) -> Result<Vec<Instance>, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后移除实例")?;
    crate::instance_guards::require_no_pending_restore(state, instance_id)?;
    state.games.require_instance_stopped(instance_id)?;
    let mut icon = None;
    let instances = state.update(|data| {
        let target = data
            .instances
            .iter_mut()
            .find(|i| i.id == instance_id)
            .ok_or("实例不存在")?;
        if hide || target.is_version_folder() {
            target.hidden = true;
            return Ok(data.instances.clone());
        }
        icon = target.icon_path.take();
        data.instances.retain(|i| i.id != instance_id);
        // Removing a managed registration never deletes saves, mods or any directory.
        Ok(data.instances.clone())
    })?;
    crate::instance_backups::release_unused_icon(state, icon.as_deref());
    Ok(instances)
}

#[tauri::command]
pub async fn delete_instance(
    window: tauri::WebviewWindow,
    state: Shared<'_>,
    instance_id: String,
    confirmed: bool,
    permanent: Option<bool>,
    request_id: Option<String>,
) -> AppResult<Vec<Instance>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let state = state.inner().clone();
            let id = instance_id.clone();
            let permanent = permanent.unwrap_or(false);
            let owner = recycle_owner(&window);
            tokio::task::spawn_blocking(move || {
                delete_instance_with_owner(&state, &id, confirmed, permanent, owner)
            })
                .await
                .map_err(|error| expected(format!("实例删除任务异常：{error}")))?
                .map_err(expected)
        })
        .await
}

/// The launcher window as the owner of any dialog the shell still shows while
/// recycling (a folder too large for the bin). An owned dialog opens in front
/// of the launcher instead of somewhere behind it while the delete holds the
/// operation lock.
pub(crate) fn recycle_owner(window: &tauri::WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        window.hwnd().ok().map(|hwnd| hwnd.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// The delete without a window to own a shell dialog; tests use it.
#[cfg(test)]
pub(crate) fn delete_instance_inner(
    state: &LauncherState,
    instance_id: &str,
    confirmed: bool,
    permanent: bool,
) -> Result<Vec<Instance>, String> {
    delete_instance_with_owner(state, instance_id, confirmed, permanent, None)
}

/// Delete an instance's record, and its folder through the Recycle Bin or,
/// when `permanent`, for good. `owner` is the launcher window that owns any
/// dialog the shell still shows.
pub(crate) fn delete_instance_with_owner(
    state: &LauncherState,
    instance_id: &str,
    confirmed: bool,
    permanent: bool,
    owner: Option<isize>,
) -> Result<Vec<Instance>, String> {
    if !confirmed {
        return Err(crate::errors::INSTANCE_DELETE_CONFIRM_REQUIRED.into());
    }
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后删除实例")?;
    let data = state.snapshot()?;
    let mut matches = data.instances.iter().filter(|item| item.id == instance_id);
    let instance = matches.next().cloned().ok_or(crate::errors::INSTANCE_FOLDER_UNSAFE)?;
    if matches.next().is_some() {
        return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
    }
    let config = data.config.clone();
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let root_identity = crate::storage::canonical_game_directory(&root)?;
    let profile_identity = crate::storage::canonical_game_directory(&state.data_dir)?;
    crate::instance_guards::require_no_pending_restore(state, instance_id)?;
    state.games.require_instance_stopped(instance_id)?;
    let directory = if instance.is_version_folder() {
        // Only the version folder itself is deleted: never the root's saves,
        // libraries or assets.
        let owning_root = crate::storage::configured_game_root(Path::new(&instance.game_folder))?;
        let directory = crate::storage::checked_absolute(&safe_join(
            &owning_root,
            &format!("versions/{}", instance.version_id),
        )?)?;
        // Deleting a folder that other instances inherit from breaks their
        // launches. A running dependant is a running game, even when it shares
        // the root game directory.
        let dependants = dependant_records(state, &data, &owning_root, &instance.version_id)?;
        if !dependants.is_empty() {
            for (_, record, folder) in &dependants {
                if let Some(record) = record {
                    state.games.require_directory_stopped(
                        &stored_path(&record.game_directory)?,
                        Some(&record.id),
                        false,
                    )?;
                } else {
                    // A profile-only dependant has no record; its version
                    // folder is the launch directory.
                    state.games.require_directory_stopped(
                        &safe_join(&owning_root, &format!("versions/{folder}"))?,
                        None,
                        false,
                    )?;
                }
            }
            return Err(format!(
                "{}{}",
                crate::errors::INSTANCE_DELETE_DEPENDANTS_PREFIX,
                dependants
                    .into_iter()
                    .map(|(name, _, _)| name)
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        state
            .games
            .require_directory_stopped(&directory, Some(instance_id), false)?;
        directory
    } else {
        let directory = crate::storage::checked_absolute(Path::new(&instance.game_directory))?;
        let identity = crate::storage::canonical_game_directory(&directory)?;
        let instances_dir = crate::storage::canonical_game_directory(
            &safe_join(&root, "instances").map_err(|error| format!("{error}"))?,
        )?;
        let relative = crate::storage::directory_tail(&identity, &instances_dir)
            .ok_or_else(|| crate::errors::INSTANCE_FOLDER_UNSAFE.to_string())?;
        let mut components = relative.components();
        let one_component = matches!(components.next(), Some(std::path::Component::Normal(_)))
            && components.next().is_none();
        if !one_component
            || identity == root_identity
            || identity == profile_identity
            || crate::storage::directory_tail(&identity, &root_identity)
                .is_some_and(|tail| {
                    let first = tail
                        .components()
                        .next()
                        .map(|part| part.as_os_str().to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default();
                    matches!(first.as_str(), "libraries" | "assets" | "versions")
                })
        {
            return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
        }
        state
            .games
            .require_directory_stopped(&directory, Some(instance_id), false)?;
        directory
    };
    if !directory.is_dir() {
        return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
    }
    // A scan cannot infer deletion from a missing managed folder. Record
    // the exact target before either permanent removal or recycling.
    if !instance.is_version_folder() {
        state.update(|data| {
            data.pending_managed_deletions.insert(instance.id.clone(), crate::models::ManagedDeletion {
                game_directory: instance.game_directory.clone(),
                created_at: instance.created_at.clone(),
            });
            Ok(())
        })?;
    }
    let removed = if permanent {
        std::fs::remove_dir_all(&directory)
            .map_err(|error| format!("无法删除实例文件夹：{error}"))
    } else {
        recycle_path(&directory, owner).map_err(|error| {
            if error.starts_with(crate::errors::INSTANCE_RECYCLE_UNAVAILABLE_PREFIX)
                || error.starts_with(crate::errors::INSTANCE_RECYCLE_FAILED_PREFIX)
            {
                error
            } else {
                format!("{}{error}", crate::errors::INSTANCE_RECYCLE_FAILED_PREFIX)
            }
        })
    };
    if let Err(error) = removed {
        if !instance.is_version_folder() {
            let _ = state.update(|data| {
                data.pending_managed_deletions.remove(instance_id);
                Ok(())
            });
        }
        return Err(error);
    }
    crate::test_points::at(&directory, "instance-removed");
    let save = || state.update(|data| {
        forget_deleted_instance(data, &instance);
        Ok(data.instances.clone())
    });
    let instances = save().or_else(|_| save())?;
    crate::instance_backups::release_unused_icon(state, instance.icon_path.as_deref());
    Ok(instances)
}

fn forget_deleted_instance(data: &mut Persisted, instance: &Instance) {
    data.pending_managed_deletions.remove(&instance.id);
    data.instances.retain(|item| item.id != instance.id);
    if let Some(parent) = &instance.derived_from {
        crate::loader_switch::release_loader_parent(data, parent, &instance.game_folder);
    }
}

/// Called with the operation lock. Never retry a filesystem deletion. A
/// replacement or a still-present folder cancels the old request, and an
/// unavailable parent leaves the decision for a later refresh.
pub(crate) fn recover_managed_deletions(state: &LauncherState, snapshot: &Persisted) -> Result<(), String> {
    for (id, pending) in &snapshot.pending_managed_deletions {
        let directory = Path::new(&pending.game_directory);
        let Some(parent) = directory.parent() else { continue };
        let Ok(present) = crate::instance_guards::directory_present(directory) else { continue };
        if !present && !crate::instance_guards::directory_present(parent).unwrap_or(false) {
            continue;
        }
        let icon = state.update(|data| {
            if data.pending_managed_deletions.get(id) != Some(pending) {
                return Ok(None);
            }
            data.pending_managed_deletions.remove(id);
            let Some(item) = data.instances.iter().find(|item| {
                !present && !item.is_version_folder() && item.id == *id
                    && item.game_directory == pending.game_directory && item.created_at == pending.created_at
            }).cloned() else { return Ok(None) };
            forget_deleted_instance(data, &item);
            Ok(item.icon_path)
        })?;
        crate::instance_backups::release_unused_icon(state, icon.as_deref());
    }
    Ok(())
}

/// A stored display path is absolute; validate it the same way before using it
/// in a running-game check.
pub(crate) fn stored_path(value: &str) -> Result<PathBuf, String> {
    crate::storage::checked_absolute(Path::new(value))
}
