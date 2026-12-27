//! Giving an instance its own game folder, or the shared one.

use crate::{
    errors::{AppResult, expected},
    models::Instance,
    state::{LauncherState, Shared},
    storage::{safe_join, validate_id},
};
use std::path::Path;

/// Flip one version-folder instance between shared and own game directory.
/// Nothing is moved: turning isolation on starts with empty `saves/` and
/// `mods/`, optionally copying the shared worlds after the user confirmed it.
#[tauri::command]
pub async fn set_instance_isolation(
    state: Shared<'_>,
    instance_id: String,
    isolated: bool,
    copy_worlds: Option<bool>,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let state = state.inner().clone();
            let copy_worlds = copy_worlds.unwrap_or(false);
            tokio::task::spawn_blocking(move || {
                set_instance_isolation_inner(&state, &instance_id, isolated, copy_worlds)
            })
            .await
            .map_err(|error| expected(format!("修改实例隔离任务异常：{error}")))?
            .map_err(expected)
        })
        .await
}

pub(crate) fn set_instance_isolation_inner(
    state: &LauncherState,
    instance_id: &str,
    isolated: bool,
    copy_worlds: bool,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后修改实例隔离")?;
    // An unfinished restore or pack update names this game directory; a
    // switch would make its recovery refuse the instance for good.
    crate::instance_guards::require_no_pending_restore(state, instance_id)?;
    let data = state.snapshot()?;
    let current = data
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .cloned()
        .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
    if !current.is_version_folder() {
        return Err("只有版本文件夹实例可以切换游戏目录".into());
    }
    let config = data.config.clone();
    let owner = if current.game_folder.is_empty() { &config.game_directory } else { &current.game_folder };
    let root = crate::storage::configured_game_root(Path::new(owner))?;
    let version_dir = crate::storage::checked_absolute(&safe_join(
        &root,
        &format!("versions/{}", current.version_id),
    )?)?;
    let current_directory = crate::instance_paths::game_directory(&config, &current.version_id, Some(&current))?;
    // A missing mods folder can be parked beside its recovery journal.
    crate::resource_transactions::require_no_resource_transaction(&current_directory)?;
    if !current.isolated && isolated {
        crate::resource_transactions::require_no_resource_transaction(&version_dir)?;
    }
    state
        .games
        .require_directory_stopped(&current_directory, Some(instance_id), false)?;
    if copy_worlds && !isolated {
        return Err("只有切换到独立游戏目录时才能复制世界".into());
    }
    if isolated {
        state
            .games
            .require_directory_stopped(&version_dir, Some(instance_id), false)?;
        std::fs::create_dir_all(version_dir.join("saves"))
            .map_err(|error| format!("无法创建实例存档目录：{error}"))?;
        std::fs::create_dir_all(version_dir.join("mods"))
            .map_err(|error| format!("无法创建实例模组目录：{error}"))?;
        if copy_worlds {
            copy_shared_worlds(&root, &version_dir)?;
        }
    }
    let directory = if isolated { version_dir } else { root };
    state.update(|data| {
        let record = data
            .instances
            .iter_mut()
            .find(|item| item.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        // Even an unplayed instance must not adopt another folder's evidence.
        data.session_files.entry(record.id.clone()).or_default().directory
            .get_or_insert_with(|| crate::storage::display_profile_path(&current_directory));
        record.isolated = isolated;
        record.game_directory = crate::storage::display_profile_path(&directory);
        Ok(record.clone())
    })
}

/// Copy the shared `saves` world folders into a version folder. Each world is
/// copied to a temporary name and renamed only when complete, so a full disk or
/// a cancelled copy never leaves a half world that a retry would skip.
pub(crate) fn copy_shared_worlds(root: &Path, version_dir: &Path) -> Result<(), String> {
    let shared = crate::storage::checked_absolute(&safe_join(root, "saves")?)?;
    if !shared.is_dir() {
        return Ok(());
    }
    let target = crate::storage::checked_absolute(&safe_join(version_dir, "saves")?)?;
    let mut copied = 0;
    for entry in std::fs::read_dir(&shared).map_err(|error| format!("无法读取共享存档：{error}"))? {
        if copied >= 2000 {
            return Err("共享存档数量超过 2000，已停止复制".into());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if !metadata.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let destination = target.join(&name);
        if destination.try_exists().map_err(|error| error.to_string())? {
            // The previous attempt may have published this world before
            // another failed. Never silently select a stale or different save.
            if !destination.is_dir()
                || crate::file_inventory::collect_files(&path)? != crate::file_inventory::collect_files(&destination)?
            {
                return Err(crate::errors::INSTANCE_WORLD_COPY_CONFLICT.into());
            }
            continue;
        }
        copy_world_atomically(root, &path, &target, &name)?;
        copied += 1;
    }
    Ok(())
}

/// Old launchers staged copies in saves. A playable world can have the same
/// name as a legacy stage, so keep any directory with world metadata.
pub(crate) fn cleanup_stale_world_copies(state: &LauncherState) {
    let Ok(config) = state.snapshot().map(|data| data.config) else {
        return;
    };
    for folder in config.game_folder_roots() {
        let Ok(root) = crate::storage::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        let Ok(versions) = safe_join(&root, "versions") else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(&versions) else {
            continue;
        };
        for version in entries.flatten() {
            let Ok(metadata) = std::fs::symlink_metadata(version.path()) else {
                continue;
            };
            if !metadata.is_dir() || crate::storage::checked_absolute(&version.path()).is_err() {
                continue;
            }
            let name = version.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if validate_id(name).is_err() {
                continue;
            }
            let Ok(saves) = safe_join(&version.path(), "saves") else {
                continue;
            };
            let Ok(copies) = std::fs::read_dir(&saves) else {
                continue;
            };
            for entry in copies.flatten() {
                let name = entry.file_name();
                let path = entry.path();
                if crate::staging::stage_token(&name.to_string_lossy(), ".voxelight-world-").is_none()
                    || crate::storage::checked_absolute(&path).is_err()
                    || !path.is_dir()
                    || !crate::staging::old_stage(&path)
                {
                    continue;
                }
                if ["level.dat", "level.dat_old", "region", "playerdata"].iter().all(|name| {
                    std::fs::symlink_metadata(path.join(name)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                }) {
                    let _ = std::fs::remove_dir_all(path);
                }
            }
        }
    }
}

/// Copy one world into `target` under `name`. The copy is built under a
/// temporary name and renamed only when complete, so a failure never leaves a
/// half world that a later retry would treat as already copied.
pub(crate) fn copy_world_atomically(root: &Path, source: &Path, target: &Path, name: &std::ffi::OsStr) -> Result<(), String> {
    let files = crate::file_inventory::collect_files(source)?;
    let stage = crate::pack_staging::pack_staging_directory(root)?;
    let temporary = stage.path().join("world");
    crate::file_inventory::copy_snapshot(source, &temporary, &files)?;
    std::fs::create_dir_all(target).map_err(|error| format!("无法创建实例存档目录：{error}"))?;
    crate::storage::rename_owned_directory(&temporary, &target.join(name))
        .map_err(|error| format!("无法提交存档 {}：{error}", name.to_string_lossy()))
}
