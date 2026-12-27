//! The game folders in the settings, and opening a folder on the desktop.

use crate::{
    errors::{AppResult, expected},
    models::{Config, same_game_folder_path},
    state::{LauncherState, Shared},
    storage::{safe_join, validate_id},
};
use serde_json::{Value, json};
use std::{path::{Path, PathBuf}, sync::Arc};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

/// Switch the active game folder. The renderer may only select a folder that is
/// already configured, so this never turns a typed path into a trusted root.
#[tauri::command]
pub fn set_active_game_folder(state: Shared<'_>, path: String) -> AppResult<Config> {
    set_active_game_folder_inner(&state, &path).map(Config::with_folder_availability).map_err(expected)
}

pub(crate) fn set_active_game_folder_inner(
    state: &LauncherState,
    path: &str,
) -> Result<Config, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err(crate::errors::GAME_FOLDER_NOT_FOUND.into());
    }
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后切换游戏目录")?;
    let saved = state.update(|data| {
        data.config.normalize_game_folders();
        if !data
            .config
            .game_folders
            .iter()
            .any(|folder| crate::models::same_game_folder_path(&folder.path, path))
        {
            return Err(crate::errors::GAME_FOLDER_NOT_FOUND.to_string());
        }
        data.config.game_directory = path.to_owned();
        data.config.normalize_game_folders();
        Ok(data.config.clone())
    })?;
    Ok(saved)
}

/// Open one configured game folder without making it the active folder.
#[tauri::command]
pub async fn open_game_folder(
    app: AppHandle,
    state: Shared<'_>,
    path: String,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let directory = game_folder_to_open(&state.snapshot()?.config, &path).map_err(expected)?;
            app.opener()
                .open_path(crate::storage::display_profile_path(&directory), None::<&str>)
                .map_err(|error| {
                    eprintln!("[voxelight/game-folders] could not open {}: {error}", directory.display());
                    expected(format!(
                        "{}{}",
                        crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX,
                        crate::errors::GAME_FOLDER_OPEN_FAILED
                    ))
                })
        })
        .await
}

/// The configured folder `path` names, ready to open. A failure carries a
/// reason code the interface translates, never system text.
pub(crate) fn game_folder_to_open(config: &Config, path: &str) -> Result<PathBuf, String> {
    if !config
        .game_folders
        .iter()
        .any(|folder| crate::models::same_game_folder_path(&folder.path, path))
    {
        return Err(crate::errors::GAME_FOLDER_NOT_FOUND.into());
    }
    crate::storage::configured_game_root(Path::new(path)).map_err(|error| {
        eprintln!("[voxelight/game-folders] unusable folder {path}: {error}");
        format!(
            "{}{}",
            crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX,
            crate::errors::GAME_FOLDER_INVALID_PATH
        )
    })
}

/// One rail row's instance count. Bootstrap only returns the active folder's
/// instances, so the folder list asks for the numbers it cannot derive.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameFolderCount {
    pub path: String,
    pub available: bool,
    pub instances: usize,
}

#[tauri::command]
pub fn list_game_folder_counts(state: Shared<'_>) -> AppResult<Vec<GameFolderCount>> {
    list_game_folder_counts_inner(state.inner().as_ref())
}

pub(crate) fn list_game_folder_counts_inner(
    state: &LauncherState,
) -> AppResult<Vec<GameFolderCount>> {
    let data = state.snapshot()?;
    let visible = crate::instance_records::visible_instances(&data);
    let config = data.config.with_folder_availability();
    Ok(config
        .game_folders
        .iter()
        .map(|folder| {
            let current = crate::models::same_game_folder_path(
                &folder.path,
                &config.game_directory,
            );
            let instances = visible
                .iter()
                .filter(|instance| {
                    if instance.game_folder.is_empty() {
                        // A legacy record belongs to the folder that is open.
                        current
                    } else {
                        crate::models::same_game_folder_path(
                            &instance.game_folder,
                            &folder.path,
                        )
                    }
                })
                .count();
            GameFolderCount {
                path: folder.path.clone(),
                available: folder.available,
                instances,
            }
        })
        .collect())
}

/// Voxelight's own files inside a game folder. Game data, worlds, profiles and
/// other launchers' files are never in this list.
pub(crate) const GAME_FOLDER_SETTINGS_FILES: &[&str] = &["icon.png", "icon.jpg", "icon.webp"];
pub(crate) const GAME_FOLDER_SETTINGS_DIRECTORY: &str = ".voxelight-icon";

/// Older callers omit nextActive and save the folder list separately.
///
/// Deletes only:
/// - `versions/<instance>/.voxelight-icon/{icon.png,icon.jpg,icon.webp}` that
///   Voxelight copied from a modpack;
/// - the matching custom icon files under the launcher's `instance-icons`
///   directory;
/// - the folder's instance records and, when nextActive is supplied, its
///   entry in the configured folder list.
///
/// The folder itself, `versions/`, profiles, worlds, mods, staging and cache
/// directories are left untouched.
#[tauri::command]
pub async fn remove_game_folder_settings(
    state: Shared<'_>,
    path: String,
    next_active: Option<String>,
    request_id: Option<String>,
) -> AppResult<Value> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let state = state.inner().clone();
            tokio::task::spawn_blocking(move || remove_game_folder_settings_inner(&state, &path, next_active.as_deref()))
                .await
                .map_err(|error| expected(format!("清理游戏文件夹设置失败：{error}")))?
                .map_err(expected)
        })
        .await
}

pub(crate) fn remove_game_folder_settings_inner(
    state: &Arc<LauncherState>,
    path: &str,
    next_active: Option<&str>,
) -> Result<Value, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后清理游戏文件夹设置".to_owned())?;
    let (root, instances) = state.update(|data| {
        let config = &mut data.config;
        let path = config.game_folders.iter()
            .find(|folder| same_game_folder_path(&folder.path, path))
            .ok_or(crate::errors::GAME_FOLDER_NOT_FOUND)?.path.clone();
        let root = PathBuf::from(&path);
        if !root.is_absolute() {
            return Err(crate::errors::GAME_FOLDER_NOT_FOUND.into());
        }
        if let Some(next) = next_active {
            config.game_folders.retain(|folder| !same_game_folder_path(&folder.path, &path));
            let successor = config.game_folders.iter()
                .find(|folder| same_game_folder_path(&folder.path, next))
                .ok_or(crate::errors::GAME_FOLDER_NOT_FOUND)?;
            if same_game_folder_path(&config.game_directory, &path) {
                config.game_directory.clone_from(&successor.path);
            }
            config.normalize_game_folders();
        }
        let instances = data.instances.extract_if(.., |instance| {
            !instance.game_folder.is_empty() && same_game_folder_path(&instance.game_folder, &path)
        }).collect::<Vec<_>>();
        for instance in &instances {
            crate::instance_guards::require_no_pending_restore_for(state, instance)?;
        }
        Ok((root, instances))
    })?;

    let mut deleted = Vec::new();
    let versions = root.join("versions");
    if let Ok(entries) = std::fs::read_dir(&versions) {
        for entry in entries.flatten() {
            let icon_dir = entry.path().join(GAME_FOLDER_SETTINGS_DIRECTORY);
            let Ok(metadata) = std::fs::symlink_metadata(&icon_dir) else {
                continue;
            };
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            for name in GAME_FOLDER_SETTINGS_FILES {
                let icon = icon_dir.join(name);
                let Ok(file) = std::fs::symlink_metadata(&icon) else {
                    continue;
                };
                if !file.is_file() || file.file_type().is_symlink() {
                    continue;
                }
                match std::fs::remove_file(&icon) {
                    Ok(()) => deleted.push(icon.to_string_lossy().into_owned()),
                    Err(error) => eprintln!("[voxelight/game-folders] could not remove {}: {error}", icon.display()),
                }
            }
            // The directory is Voxelight's; remove it only once its known
            // files are gone and nothing the user put there remains.
            let _ = std::fs::remove_dir(&icon_dir);
        }
    }

    let icon_root = state.data_dir.join("instance-icons");
    for instance in &instances {
        let Some(icon) = instance.icon_path.as_deref() else {
            continue;
        };
        if !matches!(crate::instance_backups::icon_is_referenced(state, icon), Ok(false)) {
            continue;
        }
        let icon = Path::new(icon);
        if icon.parent() != Some(icon_root.as_path()) {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(icon) else {
            continue;
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            continue;
        }
        match std::fs::remove_file(icon) {
            Ok(()) => deleted.push(icon.to_string_lossy().into_owned()),
            Err(error) => eprintln!("[voxelight/game-folders] could not remove {}: {error}", icon.display()),
        }
    }
    let removed = instances.len();
    Ok(json!({ "deleted": deleted, "instances": removed }))
}

pub(crate) fn registered_folder(
    state: &LauncherState, kind: &str, version_id: Option<&str>, instance_id: Option<&str>,
) -> Result<PathBuf, String> {
    if kind == "logs" {
        return crate::storage::checked_absolute(&safe_join(&state.data_dir, "logs")?);
    }
    let data = state.snapshot()?;
    if kind == "gameLogs" {
        let version = version_id.ok_or("未指定版本")?;
        let instance = crate::instance_paths::target_instance(&data, version, instance_id)?;
        let directory = crate::instance_paths::game_directory(&data.config, version, instance)?;
        let logs = safe_join(&directory, "logs")?;
        return Ok(if logs.is_dir() { logs } else { directory });
    }
    if kind == "instance" {
        let id = instance_id.ok_or("未指定实例")?;
        validate_id(id)?;
        let value = crate::instance_guards::instance(&data, id)?;
        return crate::instance_paths::game_directory(&data.config, &value.version_id, Some(&value));
    }
    let root = crate::storage::configured_game_root(Path::new(&data.config.game_directory))?;
    let directory = match kind {
        "game" => root,
        "instances" => safe_join(&root, "instances")?,
        "version" => {
            let id = version_id.ok_or("未指定版本")?;
            validate_id(id)?;
            let version = safe_join(&root, &format!("versions/{id}"))?;
            if !version.is_dir() {
                return Err(crate::errors::GAME_FOLDER_NOT_FOUND.into());
            }
            version
        }
        _ => return Err("不支持的文件夹类型".into()),
    };
    crate::storage::checked_absolute(&directory)
}

#[tauri::command]
pub async fn open_folder(
    app: AppHandle,
    state: Shared<'_>,
    kind: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let folder_error = |detail: String| crate::errors::AppError::new("storage.folderUnavailable").with_detail(detail);
            let directory = registered_folder(&state, &kind, version_id.as_deref(), instance_id.as_deref()).map_err(folder_error)?;
            // Looking up a stale registered instance should not create its directory.
            if !matches!(kind.as_str(), "instance" | "gameLogs" | "version") {
                std::fs::create_dir_all(&directory).map_err(|error| folder_error(error.to_string()))?;
            }
            if !directory.is_dir() { return Err(folder_error("实例目录不存在".into())); }
            app.opener().open_path(crate::storage::display_profile_path(&directory), None::<&str>)
                .map_err(|error| folder_error(error.to_string()))
        })
        .await
}
