//! The saved records of instances: which folder one belongs to, who depends on it.

use crate::{
    game_folders::{probe_folders, probe_present_folder},
    instance_guards::normalized_folder_identity, loader_switch::owned_profile_key,
    models::{Instance, Persisted},
    state::LauncherState,
    storage::{retry_transient_io, safe_join, sha256_bytes},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

/// Stable ID for a version-folder instance. It is derived from the folder and
/// version name so a scan can merge the stored settings without a sidecar file.
/// The folder half matches the frontend's `sameGameFolderPath`: separators are
/// forward slashes, a trailing slash is dropped and the spelling is lowercased.
pub(crate) fn version_instance_id(folder: &str, version: &str) -> String {
    let mut hasher = Sha256::new();
    let folder = normalized_folder_identity(folder);
    hasher.update(folder.as_bytes());
    hasher.update([0]);
    hasher.update(version.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    format!("vx-{}", &digest[..32])
}

pub(crate) fn set_version_directory(record: &mut Instance, directory: &str) {
    if let Some(relative) = record.icon_path.as_deref().and_then(|path| {
        pack_icon_relative(Path::new(&record.game_directory), Path::new(path))
    }) {
        record.icon_path = Some(crate::storage::display_profile_path(&Path::new(directory).join(relative)));
    }
    record.game_directory = crate::storage::display_profile_path(Path::new(directory));
}

/// Record a version profile Voxelight wrote so a later scan and launch can
/// trust it even when the id is not one of Mojang's.
pub(crate) fn remember_owned_profile(
    state: &LauncherState,
    path: &Path,
    bytes: &[u8],
) -> Result<(), String> {
    let key = owned_profile_key(path);
    let hash = sha256_bytes(bytes);
    state.update(|data| {
        data.owned_profiles.insert(key, hash);
        Ok(())
    })
}

pub(crate) fn profile_is_owned(data: &Persisted, path: &Path) -> bool {
    fs::read(path)
        .map(|bytes| profile_hash_matches(&data.owned_profiles, path, &bytes))
        .unwrap_or(false)
}

/// Whether these bytes are exactly the profile Voxelight wrote at this path.
/// Used by the launch resolver to trust its own named instance profiles.
pub(crate) fn profile_hash_matches(
    owned: &std::collections::BTreeMap<String, String>,
    path: &Path,
    bytes: &[u8],
) -> bool {
    owned
        .get(&owned_profile_key(path))
        .is_some_and(|expected| *expected == sha256_bytes(bytes))
}

/// The instances the library shows: never a hidden record, and never one whose
/// version folder is currently missing.
pub(crate) fn visible_instances(data: &Persisted) -> Vec<Instance> {
    let folders = data.config.game_folder_roots();
    data.instances
        .iter()
        .filter(|instance| !instance.hidden && instance.folder_missing_since.is_none())
        .filter(|instance| !instance.is_version_folder() || folders.iter().any(|folder| {
            crate::models::same_game_folder_path(folder, &instance.game_folder)
        }))
        .cloned()
        .collect()
}

#[cfg(test)]
pub(crate) fn version_dependants(root: &Path, target: &str) -> Result<Vec<String>, String> {
    version_dependants_including(root, target, Vec::new())
}

/// Every version folder in `root` whose profile inherits from `target` through
/// `inheritsFrom` or `jar`, directly or through another dependant. Deleting
/// the target would break all of them, so it must be refused.
pub(crate) fn version_dependants_including(
    root: &Path, target: &str, pending: Vec<(String, Vec<u8>)>,
) -> Result<Vec<String>, String> {
    let same = |left: &str, right: &str| crate::models::same_version_folder(root, left, right);
    let versions = safe_join(root, "versions")?;
    let mut profiles: Vec<(String, Vec<String>)> = Vec::new();
    let mut add_profile = |name: String, bytes: &[u8]| -> Result<(), String> {
        let metadata = serde_json::from_slice::<serde_json::Map<String, Value>>(bytes)
            .map(|metadata| crate::merged_profile::normalized(Value::Object(metadata)))
            .map_err(|error| format!("无法解析版本 {name} 的配置：{error}"))?;
        // A `jar` in a complete version only names the file it was copied from.
        let complete = crate::merged_profile::minecraft_version(&metadata).is_some();
        let mut parents = Vec::new();
        for key in if complete { &["inheritsFrom"][..] } else { &["inheritsFrom", "jar"][..] } {
            if let Some(parent) = metadata.get(key).and_then(Value::as_str).filter(|parent| !parent.is_empty()) {
                if !parents.iter().any(|value: &String| same(value, parent)) {
                    parents.push(parent.to_owned());
                }
            }
        }
        if !parents.is_empty() {
            profiles.push((name, parents));
        }
        Ok(())
    };
    for (name, bytes) in pending {
        add_profile(name, &bytes)?;
    }
    let entries = match retry_transient_io(|| fs::read_dir(&versions)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("无法读取版本文件夹：{error}")),
    };
    for (index, entry) in entries.enumerate() {
        if index >= 20_000 {
            return Err("版本文件夹条目过多，无法完整检查实例依赖".into());
        }
        let entry = entry.map_err(|error| format!("无法读取版本文件夹：{error}"))?;
        if retry_transient_io(|| entry.file_type()).map_err(|error| error.to_string())?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if same(&name, target) {
            continue;
        }
        // Only read here, so a linked version folder counts as well.
        let path = entry.path().join(format!("{name}.json"));
        let bytes = match retry_transient_io(|| fs::read(&path)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("无法读取版本 {name} 的配置：{error}")),
        };
        add_profile(name, &bytes)?;
    }
    let mut broken: Vec<String> = Vec::new();
    let mut affected: Vec<String> = vec![target.to_owned()];
    loop {
        let mut grew = false;
        for (name, parents) in &profiles {
            if broken.iter().any(|value| same(value, name)) {
                continue;
            }
            if parents
                .iter()
                .any(|parent| affected.iter().any(|value| same(value, parent)))
            {
                broken.push(name.clone());
                affected.push(name.clone());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    broken.sort_by_key(|name| name.to_ascii_lowercase());
    Ok(broken)
}

/// A confirmed missing local folder blocks Play, whether its drive is away or
/// the folder was moved.
pub(crate) fn game_folder_missing(folder: &str) -> bool {
    probe_folders(&[folder.to_owned()], probe_present_folder)[0]
}

/// Every game folder that can hold version profiles: the configured roots and
/// each instance's own `game_folder`, which may lie outside the configured roots.
pub(crate) fn version_game_roots(data: &Persisted) -> Vec<String> {
    let mut roots = data.config.game_folder_roots();
    for instance in &data.instances {
        let folder = instance.game_folder.trim();
        if folder.is_empty()
            || roots
                .iter()
                .any(|root| crate::models::same_game_folder_path(root, folder))
        {
            continue;
        }
        roots.push(folder.to_owned());
    }
    roots
}

/// The loader a version folder starts with, read from its files.
pub(crate) struct EffectiveLoader {
    pub(crate) kind: String,
    pub(crate) build: String,
    /// In the instance's own profile, not in a parent's.
    pub(crate) embedded: bool,
}

/// `None` when the profile cannot be read, or names another loader or build than its parent.
pub(crate) fn effective_loader(current: &Instance) -> Option<EffectiveLoader> {
    let root = crate::storage::configured_game_root(Path::new(&current.game_folder)).ok()?;
    let id = &current.version_id;
    let path = safe_join(&root, &format!("versions/{id}/{id}.json")).ok()?;
    let bytes = crate::storage::read_local_profile(&path, id).ok()?;
    let profile = crate::merged_profile::normalized(crate::sources::parse_json(&bytes).ok()?);
    let parent = crate::merged_profile::parent(&profile, id)?;
    let (game, loader, build) = crate::version_context::installed_version(&root, parent).ok()?;
    if let Some((kind, version)) = crate::version_context::profile_loader(&profile) {
        let version = version.strip_prefix(&format!("{game}-")).unwrap_or(&version);
        if loader == "vanilla" && !version.is_empty() {
            return Some(EffectiveLoader { kind: kind.into(), build: version.into(), embedded: true });
        }
        if kind != loader || (!version.is_empty() && version != build) {
            return None;
        }
    }
    Some(EffectiveLoader { kind: loader, build, embedded: false })
}

pub(crate) const PACK_ICON_SUBDIRECTORY: &str = ".voxelight-icon";

/// Only paths the pack installer can assign, relative to its instance directory.
pub(crate) fn pack_icon_relative<'a>(directory: &Path, path: &'a Path) -> Option<&'a Path> {
    let relative = path.strip_prefix(directory).ok()?;
    match relative.parent()?.to_str()? {
        "" | PACK_ICON_SUBDIRECTORY => {}
        _ => return None,
    }
    matches!(
        relative.file_name()?.to_str()?,
        "icon.png" | "icon.jpg" | "icon.webp"
    )
    .then_some(relative)
}

pub(crate) fn replace_metadata(value: &mut Instance, changes: &[(String, Value)]) -> Result<(), String> {
    let mut json = serde_json::to_value(&*value).map_err(|e| e.to_string())?;
    let object = json.as_object_mut().ok_or("实例信息无效")?;
    for (key, value) in changes {
        object.insert(key.clone(), value.clone());
    }
    *value = serde_json::from_value(json).map_err(|e| e.to_string())?;
    Ok(())
}
