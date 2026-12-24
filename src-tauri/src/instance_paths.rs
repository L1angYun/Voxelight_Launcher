//! Which instance a request means, and the folder that instance runs in.

use crate::{models::{Config, Instance, Persisted}, storage::{safe_join, validate_id}};
use std::path::{Path, PathBuf};


pub fn game_directory(
    config: &Config,
    version_id: &str,
    instance: Option<&Instance>,
) -> Result<PathBuf, String> {
    validate_id(version_id)?;
    let configured = Path::new(&config.game_directory);
    if let Some(instance) = instance {
        if instance.version_id != version_id {
            return Err("实例绑定版本与请求不一致".into());
        }
        let path = crate::storage::to_process_path(Path::new(&instance.game_directory))?;
        crate::storage::validate_absolute_syntax(&path)?;
        let configured = crate::storage::to_process_path(configured)?;
        if configured.is_absolute() {
            if let Some(relative) = crate::storage::directory_tail(&path, &configured) {
                let root = crate::storage::configured_game_root(&configured)?;
                return crate::storage::checked_absolute(&root.join(relative));
            }
        }
        // A registered instance from a previously configured root remains
        // usable. The path comes from the record, never from the renderer.
        let identity = crate::storage::canonical_game_directory(&path)?;
        return crate::storage::to_process_path(&identity);
    }
    let root = crate::storage::configured_game_root(configured)?;
    if config.version_isolation {
        crate::storage::checked_absolute(&safe_join(&root, &format!("versions/{version_id}"))?)
    } else {
        Ok(root)
    }
}

/// A backend caller that names only a version (a shortcut, Lumen or MCP) uses
/// the matching version-folder instance of the active game folder, so its
/// stored isolation and settings apply.
pub(crate) fn version_instance_for_launch(data: &Persisted, version_id: &str) -> Option<String> {
    data.instances
        .iter()
        .find(|instance| {
            instance.is_version_folder()
                && instance.version_id == version_id
                && !instance.hidden
                && instance.folder_missing_since.is_none()
                && (instance.game_folder.is_empty()
                    || crate::models::same_game_folder_path(
                        &instance.game_folder,
                        &data.config.game_directory,
                    ))
        })
        .map(|instance| instance.id.clone())
}

/// The instance a resource, log, server or diagnosis request targets. A caller
/// that names only a version gets the version-folder instance of the active
/// game folder, exactly as `launch` does, so the stored isolation applies.
pub(crate) fn target_instance<'a>(
    data: &'a Persisted,
    version_id: &str,
    instance_id: Option<&str>,
) -> Result<Option<&'a Instance>, String> {
    if let Some(id) = instance_id {
        let instance = data
            .instances
            .iter()
            .find(|instance| instance.id == id)
            .ok_or("实例不存在")?;
        return Ok(Some(instance));
    }
    let id = version_instance_for_launch(data, version_id)
        .or_else(|| {
            // A just-created version folder can exist before the next scan has
            // registered it; resolve it by folder name in the active folder.
            data.instances
                .iter()
                .find(|instance| {
                    instance.is_version_folder()
                        && instance.version_id == version_id
                        && !instance.hidden
                        && instance.folder_missing_since.is_none()
                        && crate::models::same_game_folder_path(
                            &instance.game_folder,
                            &data.config.game_directory,
                        )
                })
                .map(|instance| instance.id.clone())
        });
    Ok(id.and_then(|id| {
        data.instances
            .iter()
            .find(|instance| instance.id == id)
    }))
}
