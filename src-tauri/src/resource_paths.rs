//! Resolve and identify resource destinations before a download or on restart.

use crate::{
    models::{Instance, Persisted, ResourceCreation},
    resource_request::{ResourceKind, ResourceRequest, ResourceTarget},
    storage::{linked, safe_join, validate_id},
};
use std::{fs, path::{Path, PathBuf}};

/// Uses the same version/instance selection as JVM launching.
pub(crate) fn resource_directory(
    data: &Persisted,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
) -> Result<PathBuf, String> {
    safe_join(&resource_game(data, version_id, instance_id)?, kind.folder())
}

pub(crate) fn resource_game(
    data: &Persisted, version_id: &str, instance_id: Option<&str>,
) -> Result<PathBuf, String> {
    validate_id(version_id)?;
    // A request that names only a version still means the instance of that
    // version, exactly like launch. Otherwise a shared instance would receive
    // files in the version folder (or the reverse) depending on a global flag.
    let instance = crate::instance_paths::target_instance(data, version_id, instance_id)?;
    if let Some(instance) = instance {
        if instance.version_id != version_id {
            return Err("所选实例和 Minecraft 版本不一致，请重新选择".into());
        }
    }
    let game_directory = crate::instance_paths::game_directory(&data.config, version_id, instance)?;
    reject_links(&game_directory)?;
    Ok(game_directory)
}

/// Reject reparse points as well as ordinary links, including a linked game root.
pub(crate) fn reject_links(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("游戏目录必须为绝对路径".into());
    }
    for component in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(component) {
            if linked(&metadata) {
                return Err("资源目录包含符号链接或目录联接，拒绝访问外部目标".into());
            }
        }
    }
    Ok(())
}

/// A replacement registration gets a new creation time. Changing isolation
/// changes the content path. Both must match for any retry.
pub(crate) fn install_destination(
    data: &Persisted, version_id: &str, instance_id: Option<&str>, resource_type: &str,
) -> Result<String, String> {
    let instance = crate::instance_paths::target_instance(data, version_id, instance_id)?;
    let registration = instance.map(|item| (&item.id, &item.created_at));
    let kind = ResourceKind::parse(resource_type)?;
    let directory = resource_directory(data, version_id, instance_id, kind)?;
    let identity = serde_json::to_vec(&(directory, registration)).map_err(|error| error.to_string())?;
    Ok(crate::storage::sha256_bytes(&identity))
}

/// Capture the actual final registration before the download journal is changed.
pub(crate) fn creation_receipt(
    data: &Persisted, task: &str, request: &ResourceRequest, instance: &Instance,
) -> ResourceCreation {
    let profile = Path::new(&instance.game_directory).join(format!("{}.json", instance.version_id));
    let owned = data.owned_profiles.get(&crate::loader_switch::owned_profile_key(&profile));
    let identity = serde_json::json!([
        task, request, instance.id, instance.created_at, instance.version_id,
        instance.game_folder, instance.game_directory, owned,
    ]);
    ResourceCreation {
        task_id: task.into(),
        instance_id: instance.id.clone(),
        identity: crate::storage::sha256_bytes(identity.to_string().as_bytes()),
    }
}

/// Only the original registration can turn a Create into an Existing retry.
pub(crate) fn recover_creation(
    receipt: &ResourceCreation, data: &Persisted, folder: &str, request: ResourceRequest,
) -> Option<(ResourceRequest, String)> {
    let ResourceTarget::Create { name, .. } = &request.target else { return None };
    let mut matches = data.instances.iter().filter(|item| item.id == receipt.instance_id);
    let instance = matches.next()?;
    if matches.next().is_some() || !instance.is_version_folder() || !instance.isolated
        || instance.hidden || instance.folder_missing_since.is_some() || instance.version_id != name.trim()
        || creation_receipt(data, &receipt.task_id, &request, instance).identity != receipt.identity
        || !data.config.game_folder_roots().contains(&instance.game_folder)
    {
        return None;
    }
    // Resolve from the configured folder only. The journal's path is a
    // comparison guard and can never select a directory to read or write.
    let root = crate::storage::configured_game_root(Path::new(&instance.game_folder)).ok()?;
    if root != Path::new(folder) {
        return None;
    }
    let directory = safe_join(&root, &format!("versions/{}", instance.version_id)).ok()?;
    if directory != Path::new(&instance.game_directory) {
        return None;
    }
    let profile = safe_join(&directory, &format!("{}.json", instance.version_id)).ok()?;
    let bytes = crate::storage::read_local_profile(&profile, &instance.version_id).ok()?;
    if !crate::loader_switch::profile_hash_matches(&data.owned_profiles, &profile, &bytes) {
        return None;
    }
    let destination = install_destination(
        data, &instance.version_id, Some(&instance.id), &request.resource_type,
    ).ok()?;
    Some((into_instance(request, instance), destination))
}

/// A Create request as an install into the instance it made (other requests unchanged).
pub(crate) fn into_instance(request: ResourceRequest, instance: &Instance) -> ResourceRequest {
    match request.target {
        ResourceTarget::Create { file_id, resource_version_id, .. } => ResourceRequest {
            target: ResourceTarget::Existing {
                version_id: instance.version_id.clone(),
                instance_id: Some(instance.id.clone()),
                file_id,
                resource_version_id,
            },
            ..request
        },
        target => ResourceRequest { target, ..request },
    }
}
