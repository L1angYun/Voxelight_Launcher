//! The version folder of an instance: its name, and the profile file in it.

use crate::{
    errors::instances::BASE_VERSION_UNKNOWN,
    models::{Config, Instance, Persisted, same_game_folder_path},
    state::LauncherState,
    storage::{MAX_FOLDER_BYTES, MAX_FOLDER_CHARS, safe_join, validate_id, validate_version_folder_name},
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Visible instances of the active game folder. Legacy managed records have no
/// game folder and stay visible everywhere, as before.
pub(crate) fn active_folder_instances(data: &Persisted) -> Vec<Instance> {
    crate::instance_records::visible_instances(data)
        .into_iter()
        .filter(|instance| {
            instance.game_folder.is_empty()
                || crate::models::same_game_folder_path(
                    &instance.game_folder,
                    &data.config.game_directory,
                )
        })
        .collect()
}

pub(crate) fn validate_instance_name(name: &str) -> Result<String, String> {
    let name = name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("实例名需要为 1–80 个可显示字符".into());
    }
    Ok(name)
}

/// Shared by every path that creates a `versions/<folder>`: a named instance
/// with an official id and a different base stops the launch resolver's chain.
pub(crate) fn official_version_name(
    state: &LauncherState,
    config: &Config,
    name: &str,
) -> bool {
    crate::manifests::cached_official_version_ids(state, &config.download_source).contains(name)
}

/// Copy, conversion and imports may not create a folder whose name is an
/// official Minecraft version. The create paths keep their narrower rule so a
/// vanilla install may still use the id the installer is creating.
pub(crate) fn require_non_official_folder_name(
    state: &LauncherState,
    config: &Config,
    name: &str,
) -> Result<(), String> {
    if official_version_name(state, config, name) {
        Err(crate::errors::INSTANCE_OFFICIAL_NAME.into())
    } else {
        Ok(())
    }
}

pub(crate) fn folder_name_taken(root: &Path, name: &str) -> bool {
    let Ok(versions) = safe_join(root, "versions") else {
        return true;
    };
    let Ok(entries) = std::fs::read_dir(versions) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case(name)
    })
}

pub(crate) fn default_loader_label(loader: &str) -> &'static str {
    match loader {
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        "optifine" => "OptiFine",
        _ => "",
    }
}

pub(crate) fn default_instance_name(
    root: &Path,
    game_version: &str,
    loader: &str,
) -> String {
    let label = default_loader_label(loader);
    let base = if label.is_empty() {
        game_version.to_owned()
    } else {
        format!("{game_version}-{label}")
    };
    unique_version_folder_name(root, &base, "instance")
}

/// The profile value for a standard instance folder: a child of the official
/// vanilla version, as PCL and HMCL write. Loader metadata (libraries, main
/// class, arguments) is copied from the installed loader profile.
pub(crate) fn instance_profile_value(
    root: &Path,
    name: &str,
    game_version: &str,
    installed_id: &str,
    loader: &str,
) -> Result<Value, String> {
    let vanilla = || json!({ "id": name, "inheritsFrom": game_version });
    if installed_id == game_version {
        return Ok(vanilla());
    }
    let path = safe_join(root, &format!("versions/{installed_id}/{installed_id}.json"))?;
    let installed = std::fs::read(&path)
        .map_err(|error| format!("无法读取加载器配置：{error}"))
        .and_then(|bytes| {
            serde_json::from_slice::<Value>(&bytes).map_err(|error| format!("加载器配置无效：{error}"))
        });
    let normalized = installed.clone().map(crate::merged_profile::normalized).unwrap_or_default();
    // A complete version already holds the vanilla arguments. The new folder
    // continues that version instead of adding them a second time.
    if crate::merged_profile::is_complete(&normalized) {
        return Ok(json!({ "id": name, "inheritsFrom": installed_id }));
    }
    if loader == "vanilla" {
        return Ok(vanilla());
    }
    let mut profile = installed?;
    // A child of a loader version has the loader only through that parent.
    let parent = crate::merged_profile::parent(&normalized, installed_id).unwrap_or(game_version);
    if let Some(object) = profile.as_object_mut() {
        object.insert("id".into(), json!(name));
        object.insert("inheritsFrom".into(), json!(parent));
        object.remove("jar");
    }
    Ok(profile)
}

/// Write `versions/<name>/<name>.json` under `directory`. `root` is the game
/// folder used for the ownership key, which may differ while a pack is staged.
pub(crate) fn write_instance_profile_at(
    state: &LauncherState,
    root: &Path,
    directory: &Path,
    name: &str,
    game_version: &str,
    installed_id: &str,
    loader: &str,
) -> Result<(), String> {
    let profile = instance_profile_value(root, name, game_version, installed_id, loader)?;
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|error| error.to_string())?;
    write_instance_profile_bytes(directory, name, &bytes)?;
    let ownership_path = safe_join(&safe_join(root, &format!("versions/{name}"))?, &format!("{name}.json"))?;
    crate::instance_records::remember_owned_profile(state, &ownership_path, &bytes)
}

pub(crate) fn write_instance_profile_bytes(
    directory: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let path = safe_join(directory, &format!("{name}.json"))?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("无法写入实例版本配置：{error}"))?;
    use std::io::Write;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("无法写入实例版本配置：{error}"))
}

/// Write the profile that makes `<root>/versions/<name>/` a launchable child of
/// the official vanilla version, as PCL and HMCL do. The folder and file are
/// created exclusively and the file's hash is recorded so later launches can
/// trust it.
pub(crate) fn write_instance_profile(
    state: &LauncherState,
    root: &Path,
    name: &str,
    game_version: &str,
    installed_id: &str,
    loader: &str,
) -> Result<(), String> {
    crate::instance_guards::require_version_available(state, root, name)?;
    let directory = safe_join(root, &format!("versions/{name}"))?;
    // Scanning can run before registration. Publish only a complete,
    // independently playable folder, including its isolation directories.
    let mut stage = crate::pack_staging::pack_staging_directory(root)?;
    prepare_isolated_folders(stage.path())?;
    let profile = instance_profile_value(root, name, game_version, installed_id, loader)?;
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|error| error.to_string())?;
    write_instance_profile_bytes(stage.path(), name, &bytes)?;
    crate::instance_guards::require_version_available(state, root, name)?;
    if directory.try_exists().map_err(|error| error.to_string())? {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    // A scan after an interrupted registration must recognize the replacement
    // even if the retained instance was already isolated.
    let key = crate::loader_switch::owned_profile_key(&safe_join(&directory, &format!("{name}.json"))?);
    let hash = crate::storage::sha256_bytes(&bytes);
    let pending = state.update(|data| {
        let retained = data.instances.iter().find(|item| {
            crate::models::matches_version_folder(item, &root.to_string_lossy(), name)
        }).map(|item| item.id.clone());
        if let Some(id) = &retained {
            data.pending_named_isolations.insert(id.clone(), hash.clone());
        }
        data.owned_profiles.insert(key, hash);
        Ok(retained)
    })?;
    stage.publish(&directory).map_err(|error| {
        if let Some(id) = pending {
            let _ = state.update(|data| {
                data.pending_named_isolations.remove(&id);
                Ok(())
            });
        }
        error.to_string()
    })
}

#[cfg(test)]
pub(crate) fn rewrite_version_folder_profile(
    state: &LauncherState,
    instance: &Instance,
    installed_id: &str,
    loader: &str,
) -> Result<String, String> {
    rewrite_version_folder_profile_with(state, instance, installed_id, loader, |_, _, _| Ok(()), |path, bytes| {
        crate::instance_records::remember_owned_profile(state, path, bytes)?;
        Ok(instance.version_id.clone())
    })
}

/// The owner hash and registration must commit together after the live rename.
pub(crate) fn rewrite_version_folder_profile_with<T>(
    state: &LauncherState,
    instance: &Instance,
    installed_id: &str,
    loader: &str,
    prepare: impl FnOnce(&Path, &[u8], &[u8]) -> Result<(), String>,
    commit: impl FnOnce(&Path, &[u8]) -> Result<T, String>,
) -> Result<T, String> {
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&instance.game_folder))
        .or_else(|_| crate::storage::configured_game_root(Path::new(&config.game_directory)))?;
    let folder = &instance.version_id;
    let profile = version_folder_profile_value(state, &root, folder, installed_id, loader)?;
    replace_version_folder_profile(&root, folder, &profile, prepare, commit)
}

/// Write the loader's own parts of `installed_id` into an instance that already
/// runs that build: its libraries. Arguments and everything else stay. `None`
/// when the instance has them all, and nothing is written.
pub(crate) fn refresh_loader_libraries(
    state: &LauncherState,
    root: &Path,
    instance: &Instance,
    installed_id: &str,
    loader: &str,
) -> Result<Option<Value>, String> {
    let folder = &instance.version_id;
    let installed = version_folder_profile_value(state, root, folder, installed_id, loader)?;
    let path = safe_join(root, &format!("versions/{folder}/{folder}.json"))?;
    let mut profile = crate::sources::parse_json(&crate::storage::read_local_profile(&path, folder)?)?;
    let before = profile.clone();
    if let (Some(own), Some(fresh)) = (profile["libraries"].as_array_mut(), installed["libraries"].as_array()) {
        // Old profiles list a JAR and its natives under one name.
        let named = |list: &[Value], name: &Value| list.iter().filter(|entry| entry["name"] == *name).cloned().collect::<Vec<_>>();
        for library in fresh {
            let name = &library["name"];
            let wanted = named(fresh, name);
            if named(own, name) != wanted {
                let at = own.iter().position(|entry| entry["name"] == *name).unwrap_or(own.len());
                own.retain(|entry| entry["name"] != *name);
                own.splice(at..at, wanted);
            }
        }
    }
    Ok((profile != before).then_some(profile))
}

pub(crate) fn replace_version_folder_profile<T>(
    root: &Path,
    folder: &str,
    profile: &Value,
    prepare: impl FnOnce(&Path, &[u8], &[u8]) -> Result<(), String>,
    commit: impl FnOnce(&Path, &[u8]) -> Result<T, String>,
) -> Result<T, String> {
    validate_version_folder_name(folder)?;
    require_child_version(root, folder)?;
    replace_checked_profile(root, folder, profile, None, prepare, commit)
}

pub(crate) fn replace_checked_profile<T>(
    root: &Path,
    folder: &str,
    profile: &Value,
    expected: Option<&str>,
    prepare: impl FnOnce(&Path, &[u8], &[u8]) -> Result<(), String>,
    commit: impl FnOnce(&Path, &[u8]) -> Result<T, String>,
) -> Result<T, String> {
    let directory = safe_join(root, &format!("versions/{folder}"))?;
    let path = safe_join(&directory, &format!("{folder}.json"))?;
    let existing = std::fs::read(&path).map_err(|error| format!("无法读取实例版本配置：{error}"))?;
    if expected.is_some_and(|hash| crate::storage::sha256_bytes(&existing) != hash) {
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    let current: Value = serde_json::from_slice(&existing)
        .map_err(|error| format!("实例版本配置无效：{error}"))?;
    if !current["id"].as_str().is_some_and(|id| crate::models::same_version_folder(root, id, folder)) {
        return Err("实例版本配置的 ID 与其文件夹不一致，已保留原文件".into());
    }
    let bytes = serde_json::to_vec_pretty(profile).map_err(|error| error.to_string())?;
    prepare(&path, &existing, &bytes)?;
    if expected.is_some() && std::fs::read(&path).ok().as_ref() != Some(&existing) {
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    replace_profile_bytes(&directory, folder, &bytes)?;
    commit(&path, &bytes).map_err(|error| {
        let rollback = match std::fs::read(&path) {
            Ok(live) if live == existing => Ok(()),
            Ok(live) if live == bytes => replace_profile_bytes(&directory, folder, &existing),
            Ok(_) => Err(crate::errors::STORAGE_STATE_CHANGED.to_owned()),
            Err(read) => Err(read.to_string()),
        };
        match rollback {
            Ok(()) => error,
            Err(reason) => format!("{}{reason}（{error}）", crate::errors::LOADER_ROLLBACK_FAILED_PREFIX),
        }
    })
}

/// Rewrite a version folder's profile inside a staging copy. No backup is
/// written there: the copied folder either publishes with this profile in the
/// expected file list or the whole stage is discarded.
pub(crate) fn rewrite_version_folder_profile_at(
    state: &LauncherState,
    instance: &Instance,
    directory: &Path,
    installed_id: &str,
    loader: &str,
) -> Result<String, String> {
    let folder = instance.version_id.clone();
    validate_version_folder_name(&folder)?;
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&instance.game_folder))
        .or_else(|_| crate::storage::configured_game_root(Path::new(&config.game_directory)))?;
    let profile = version_folder_profile_value(state, &root, &folder, installed_id, loader)?;
    write_version_folder_profile_at(state, &root, directory, &folder, &profile)?;
    Ok(folder)
}

pub(crate) fn version_folder_profile_value(
    state: &LauncherState,
    root: &Path,
    folder: &str,
    installed_id: &str,
    loader: &str,
) -> Result<Value, String> {
    let base = crate::version_context::version_context_for(state, root, installed_id)
        .map(|(base, _)| base)
        .unwrap_or_else(|_| installed_id.to_owned());
    require_own_version_profile(state, root, folder, &base)?;
    instance_profile_value(root, folder, &base, installed_id, loader)
}

/// A loader switch rewrites `versions/<folder>/<folder>.json` in place, which
/// is only safe for an instance's own profile. It is refused for an official
/// version id (the vanilla profile every instance of that version inherits), a
/// profile whose base is the folder itself (a complete standalone profile; the
/// rewrite would make it inherit from itself) and a folder that other version
/// folders or managed instances inherit from. It is also refused for a loader
/// installer's own folder (see `loader_installer_folder`).
pub(crate) fn require_own_version_profile(
    state: &LauncherState,
    root: &Path,
    folder: &str,
    base: &str,
) -> Result<(), String> {
    let data = state.snapshot()?;
    if base.eq_ignore_ascii_case(folder)
        || official_version_name(state, &data.config, folder)
        || !dependant_names(state, &data, root, folder)?.is_empty()
    {
        return Err(crate::errors::INSTANCE_LOADER_SWITCH_SHARED.into());
    }
    if loader_installer_folder(&data, root, folder) {
        return Err(crate::errors::INSTANCE_LOADER_SWITCH_INSTALLER_FOLDER.into());
    }
    Ok(())
}

/// Whether `versions/<folder>/` is the output of a loader installer, such as
/// `fabric-loader-0.16.9-1.21.1` installed from Downloads. The next install of
/// that loader, which every create or import with it runs, rewrites
/// `<folder>.json` without a backup, so a loader switched in place there would
/// silently launch the old loader again. Such a folder is named the way the
/// Fabric, Quilt, Forge, NeoForge and OptiFine installers name what they
/// install; a profile Voxelight's own installer wrote also counts when the
/// folder name carries its loader version and Voxelight did not write it as
/// an instance's own profile.
pub(crate) fn loader_installer_folder(data: &Persisted, root: &Path, folder: &str) -> bool {
    if installer_shaped_folder_name(folder) {
        return true;
    }
    let Ok(path) = safe_join(root, &format!("versions/{folder}/{folder}.json")) else {
        return false;
    };
    let Some(profile) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return false;
    };
    let metadata = &profile["launcherMetadata"];
    let loader_version = metadata["loaderVersion"].as_str().unwrap_or_default().to_ascii_lowercase();
    metadata["officialVanillaBase"].is_string()
        && !loader_version.is_empty()
        && folder.to_ascii_lowercase().contains(&loader_version)
        && !crate::instance_records::profile_is_owned(data, &path)
}

/// The version ids the loader installers write: `fabric-loader-<loader>-<mc>`,
/// `quilt-loader-<loader>-<mc>`, `neoforge-21.1.77`, `<mc>-forge-47.2.0` (also
/// the older `1.7.10-Forge10.13.4.1614-1.7.10`) and `<mc>-OptiFine_HD_U_J1`.
/// A default instance name such as `1.21.1-Forge`, `1.21.1-Forge-2` or
/// `1.21.1-OptiFine` carries no loader version and does not match. Those ids
/// are made of version strings only, so a name with a space, such as the
/// default copy name `fabric-loader-0.16.9-1.21.1 Copy`, is never one of them.
pub(crate) fn installer_shaped_folder_name(folder: &str) -> bool {
    if !folder
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._+-".contains(character))
    {
        return false;
    }
    let name = folder.to_ascii_lowercase();
    let starts_with_digit = |text: &str| text.starts_with(|character: char| character.is_ascii_digit());
    if name.starts_with("fabric-loader-") || name.starts_with("quilt-loader-") {
        return true;
    }
    if name.strip_prefix("neoforge-").is_some_and(starts_with_digit) {
        return true;
    }
    let Some((minecraft, rest)) = name.split_once('-') else {
        return false;
    };
    if !starts_with_digit(minecraft) {
        return false;
    }
    if let Some(edition) = rest.strip_prefix("optifine_") {
        return !edition.is_empty();
    }
    rest.strip_prefix("neoforge")
        .or_else(|| rest.strip_prefix("forge"))
        .map(|version| version.strip_prefix('-').unwrap_or(version))
        .is_some_and(|version| starts_with_digit(version) && version.contains('.'))
}

/// The installer always writes to the active game folder.
pub(crate) fn require_active_loader_folder(config: &Config, instance: &Instance) -> Result<(), String> {
    if instance.is_version_folder() && !same_game_folder_path(&instance.game_folder, &config.game_directory) {
        return Err("实例不存在，请刷新实例列表".into());
    }
    Ok(())
}

/// The same refusal for a version-folder instance before its loader switch
/// takes a backup or installs anything. `base` is the Minecraft version the
/// instance resolves to now.
pub(crate) fn require_switchable_instance(
    state: &LauncherState,
    instance: &Instance,
    base: &str,
) -> Result<(), String> {
    if !instance.is_version_folder() {
        return Ok(());
    }
    let config = state.snapshot()?.config;
    require_active_loader_folder(&config, instance)?;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    require_child_version(&root, &instance.version_id)?;
    require_own_version_profile(state, &root, &instance.version_id, base)
}

/// A complete version holds the only copy of its arguments and libraries, so
/// the generic child writer must never replace it. Standalone Fabric updates
/// edit only known entries in a checked copy of the original profile.
pub(crate) fn require_child_version(root: &Path, folder: &str) -> Result<(), String> {
    match crate::version_context::version_context(root, folder) {
        Ok((end, _)) if end.eq_ignore_ascii_case(folder) => Err(crate::errors::INSTANCE_LOADER_SWITCH_SHARED.into()),
        _ => Ok(()),
    }
}

/// Write one profile into a live or staged version folder with a same-volume
/// replace. The old profile is never left beside it as a stray `.backup-*`.
/// Ownership is recorded for the live `<root>/versions/<folder>/<folder>.json`
/// where the profile is published, never for the staging copy's path.
pub(crate) fn write_version_folder_profile_at(
    state: &LauncherState,
    root: &Path,
    directory: &Path,
    folder: &str,
    profile: &Value,
) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(profile).map_err(|error| error.to_string())?;
    replace_profile_bytes(directory, folder, &bytes)?;
    let published = safe_join(&safe_join(root, &format!("versions/{folder}"))?, &format!("{folder}.json"))?;
    crate::instance_records::remember_owned_profile(state, &published, &bytes)
}

pub(crate) fn replace_profile_bytes(directory: &Path, folder: &str, bytes: &[u8]) -> Result<(), String> {
    let path = safe_join(directory, &format!("{folder}.json"))?;
    let temporary = safe_join(directory, &format!(".profile-{}.tmp", uuid::Uuid::new_v4()))?;
    std::fs::write(&temporary, bytes).map_err(|error| format!("无法写入实例版本配置：{error}"))?;
    if let Err(error) = std::fs::rename(&temporary, &path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("无法更新实例版本配置：{error}"));
    }
    Ok(())
}

/// A scan may see a published copy or import before it is registered. Keep
/// missing folders and loader parents reserved so their old settings stay put.
pub(crate) fn version_folder_name_registered(instances: &[Instance], owner: &str, name: &str) -> bool {
    // Match the scanner's case folding before the new directory exists.
    let same_name = |saved: &str| saved.chars().flat_map(char::to_uppercase)
        .eq(name.chars().flat_map(char::to_uppercase));
    instances.iter().any(|instance| {
        ((instance.is_version_folder() && same_name(&instance.version_id))
            || instance.derived_from.as_deref().is_some_and(same_name))
            && same_game_folder_path(&instance.game_folder, owner)
    })
}

pub(crate) fn unique_unreserved_version_folder_name(
    state: &LauncherState,
    instances: &[Instance],
    owner: &str,
    root: &Path,
    desired: &str,
    fallback: &str,
) -> String {
    unique_version_folder_name_unless(root, desired, fallback, |name| {
        version_folder_name_registered(instances, owner, name)
            // An unfinished restore or conversion can also hold a missing name.
            || crate::instance_guards::require_version_available(state, root, name).is_err_and(|error| {
                matches!(error.as_str(), crate::errors::RESTORE_PENDING | crate::errors::CONVERSION_PENDING)
            })
    })
}

/// Turn a pack or instance display name into a safe, unique version folder name.
pub(crate) fn unique_version_folder_name(root: &Path, desired: &str, fallback: &str) -> String {
    unique_version_folder_name_unless(root, desired, fallback, |_| false)
}

/// As `unique_version_folder_name`, also passing over the names `reserved`
/// holds although no folder has them now.
pub(crate) fn unique_version_folder_name_unless(
    root: &Path,
    desired: &str,
    fallback: &str,
    reserved: impl Fn(&str) -> bool,
) -> String {
    let taken = |name: &str| folder_name_taken(root, name) || reserved(name);
    let mut cleaned = [desired, fallback].into_iter().find_map(|name| {
        let mut stem = String::new();
        for mut character in name.trim().chars().take(MAX_FOLDER_CHARS) {
            if character.is_control() || "<>:\"/\\|?*;".contains(character) {
                character = '-';
            }
            if stem.len() + character.len_utf8() > MAX_FOLDER_BYTES {
                break;
            }
            stem.push(character);
        }
        validate_version_folder_name(stem.trim_end_matches(['.', ' '])).ok()
    }).unwrap_or_else(|| "instance".into());
    if !taken(&cleaned) {
        return cleaned;
    }
    for suffix in 2..=999 {
        let suffix = format!("-{suffix}");
        while cleaned.len() + suffix.len() > MAX_FOLDER_BYTES
            || cleaned.chars().count() + suffix.len() > MAX_FOLDER_CHARS
        {
            cleaned.pop();
        }
        let candidate = format!("{cleaned}{suffix}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    uuid::Uuid::new_v4().to_string()
}

// A scan can discover the published folder before its registration is saved.
pub(crate) fn prepare_isolated_folders(directory: &Path) -> Result<(), String> {
    for name in ["saves", "mods"] {
        std::fs::create_dir_all(safe_join(directory, name)?)
            .map_err(|error| format!("无法创建实例目录 {name}：{error}"))?;
    }
    Ok(())
}

/// An official vanilla folder: a terminal profile without a loader whose main
/// class is the vanilla client's, or whose folder is an official version id.
/// A copy of it inherits it, exactly like a PCL or HMCL child, instead of
/// becoming a standalone profile named after the copy.
pub(crate) fn vanilla_terminal_profile(
    state: &LauncherState,
    config: &Config,
    profile: &Value,
    source_id: &str,
) -> bool {
    if profile.get("inheritsFrom").is_some() || crate::version_context::detect_loader(profile).is_some() {
        return false;
    }
    matches!(
        profile["mainClass"].as_str(),
        Some("net.minecraft.client.main.Main" | "net.minecraft.client.Minecraft")
    ) || official_version_name(state, config, source_id)
}

/// The real Minecraft version of the copied profile. A merged or vanilla
/// standalone profile has no `inheritsFrom`; writing one keeps the chain and
/// makes the copy launch as the same game version instead of its folder name.
pub(crate) fn copy_profile_base(
    root: &Path,
    source: &Instance,
    name: &str,
    profile: &Value,
) -> Result<String, String> {
    let installed = |candidate: &str| {
        validate_id(candidate).is_ok()
            && candidate != name
            && !candidate.eq_ignore_ascii_case(&source.version_id)
            && safe_join(root, &format!("versions/{candidate}/{candidate}.json"))
                .is_ok_and(|path| path.is_file())
    };
    for key in ["inheritsFrom", "jar"] {
        if let Some(base) = profile[key].as_str().filter(|base| installed(base)) {
            return Ok(base.to_owned());
        }
    }
    if let Some(base) = profile["launcherMetadata"]["officialVanillaBase"]
        .as_str()
        .filter(|base| installed(base))
    {
        return Ok(base.to_owned());
    }
    if let Some(id) = profile["id"].as_str().filter(|id| installed(id)) {
        return Ok(id.to_owned());
    }
    // A merged profile id such as "fabric-loader-0.16.9-1.21.1" or
    // "1.21.1-forge-52.0.0" still names its vanilla version.
    let mut candidates: Vec<String> = std::fs::read_dir(safe_join(root, "versions")?)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .filter(|candidate| installed(candidate))
                .collect()
        })
        .unwrap_or_default();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.len()));
    for candidate in candidates {
        let names = [
            source.version_id.as_str(),
            profile["id"].as_str().unwrap_or_default(),
        ];
        let named = names.iter().any(|id| id.eq_ignore_ascii_case(&candidate));
        let prefixed = names.iter().any(|id| {
            id.starts_with(&format!("{candidate}-")) || id.ends_with(&format!("-{candidate}"))
        });
        if named || prefixed {
            return Ok(candidate);
        }
    }
    Err(crate::errors::instances::BASE_VERSION_UNKNOWN.into())
}

/// Without a replacement base, only the id and a self-referencing jar change.
pub(crate) fn copy_profile_metadata(
    profile: &Value,
    name: &str,
    base: Option<&str>,
    source_id: &str,
) -> serde_json::Map<String, Value> {
    if base.is_none() {
        let mut object = profile.as_object().cloned().unwrap_or_default();
        object.insert("id".into(), json!(name));
        if object
            .get("jar")
            .and_then(Value::as_str)
            .is_some_and(|jar| jar.eq_ignore_ascii_case(source_id))
        {
            object.insert("jar".into(), json!(name));
        }
        return object;
    }
    let loader = crate::version_context::detect_loader(profile);
    // A child that only names its parent's JAR is a child too, whatever its loader.
    let child = profile.get("inheritsFrom").is_some()
        || base.is_some_and(|base| base != source_id && profile["jar"].as_str() == Some(base));
    let mut object = if loader.is_some() || child {
        profile.as_object().cloned().unwrap_or_default()
    } else {
        serde_json::Map::new()
    };
    object.insert("id".into(), json!(name));
    if let Some(base) = base {
        object.insert("inheritsFrom".into(), json!(base));
    }
    // The inherited base supplies the client download and jar.
    object.remove("jar");
    object
}

/// Whether an instance has its own game directory. Records written before the
/// version-folder model are launcher-managed and therefore isolated.
pub(crate) fn instance_is_isolated(instance: &Instance) -> bool {
    !instance.is_version_folder() || instance.isolated
}

pub(crate) fn require_isolated_instance(instance: &Instance) -> Result<(), String> {
    if instance_is_isolated(instance) {
        Ok(())
    } else {
        Err(crate::errors::INSTANCE_SHARED_ROOT.into())
    }
}

/// Every instance that would stop launching if `folder_name` were deleted.
/// `None` is a version folder with no record; legacy managed records are
/// matched by their `versionId` exactly like a profile dependency.
pub(crate) fn dependant_records(
    state: &LauncherState,
    data: &Persisted,
    root: &Path,
    folder_name: &str,
) -> Result<Vec<(String, Option<Instance>, String)>, String> {
    let owner = root.to_string_lossy();
    let mut dependants = Vec::new();
    let pending = crate::instance_guards::pending_version_profiles(state, data, root)?;
    for folder in crate::instance_records::version_dependants_including(root, folder_name, pending)? {
        let record = data
            .instances
            .iter()
            .find(|instance| crate::models::matches_version_folder(instance, &owner, &folder))
            .cloned();
        dependants.push((
            record.as_ref().map_or_else(|| folder.clone(), |value| value.name.clone()),
            record,
            folder,
        ));
    }
    for instance in &data.instances {
        if instance.is_version_folder()
            || !crate::models::same_version_folder(root, &instance.version_id, folder_name)
            || (!instance.game_folder.trim().is_empty()
                && !crate::models::same_game_folder_path(&instance.game_folder, &owner))
            || dependants
                .iter()
                .any(|(_, record, _)| record.as_ref().is_some_and(|value| value.id == instance.id))
        {
            continue;
        }
        dependants.push((
            instance.name.clone(),
            Some(instance.clone()),
            instance.version_id.clone(),
        ));
    }
    Ok(dependants)
}

/// Names of the instances that would stop launching if `folder_name` were
/// deleted, using their display names where a record exists.
pub(crate) fn dependant_names(state: &LauncherState, data: &Persisted, root: &Path, folder_name: &str) -> Result<Vec<String>, String> {
    Ok(dependant_records(state, data, root, folder_name)?
        .into_iter()
        .map(|(name, _, _)| name)
        .collect())
}

/// Folder in the launcher data directory that keeps version profiles a loader
/// install replaced. A copy never stays beside the live profile in
/// `versions/`, where other launchers list it.
pub(crate) const PROFILE_BACKUP_FOLDER: &str = "profile-backups";

/// Keep a copy of `source`, the profile of version `id`, in the data folder as
/// `profile-backups/<id>-<token>.json`. The replaced profile may be the only
/// copy of another launcher's file, so it is kept, not deleted.
pub(crate) fn keep_profile_backup(
    data_dir: &Path,
    id: &str,
    token: &str,
    source: &Path,
) -> Result<PathBuf, String> {
    validate_id(id)?;
    let folder = crate::storage::checked_absolute(&data_dir.join(PROFILE_BACKUP_FOLDER))?;
    std::fs::create_dir_all(&folder).map_err(|error| format!("无法创建版本配置备份目录：{error}"))?;
    let target = safe_join(&folder, &format!("{id}-{token}.json"))?;
    std::fs::copy(source, &target).map_err(|error| format!("无法备份版本配置：{error}"))?;
    Ok(target)
}

pub(crate) fn profile_backup_token<'a>(file: &'a str, profile: &str) -> Option<&'a str> {
    let (base, token) = file.rsplit_once(".json.backup-")?;
    (base == profile && token.len() == 36 && uuid::Uuid::parse_str(token).is_ok()).then_some(token)
}

/// Older versions wrote `<name>.json.backup-<uuid>` beside the live profile
/// whenever a loader install replaced it. Such a copy can be the only one left
/// of a PCL/HMCL profile, so the guarded startup sweep moves it into the data
/// folder's profile backups instead of deleting it; no version folder keeps a
/// stray backup.
pub(crate) fn cleanup_stale_profile_backups(state: &LauncherState) {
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
            if !metadata.is_dir() || validate_id(&version.file_name().to_string_lossy()).is_err() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(version.path()) else {
                continue;
            };
            let profile = version.file_name().to_string_lossy().into_owned();
            for file in files.flatten() {
                let name = file.file_name().to_string_lossy().into_owned();
                let Some(token) = profile_backup_token(&name, &profile) else {
                    continue;
                };
                if std::fs::symlink_metadata(file.path()).is_ok_and(|metadata| metadata.is_file())
                    && keep_profile_backup(&state.data_dir, &profile, token, &file.path()).is_ok()
                {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
    }
}

/// A user-supplied display name: visible characters only, at most 80. The
/// folder name is sanitized separately by `unique_version_folder_name`.
pub(crate) fn clean_display_name(desired: &str) -> String {
    desired.trim().chars().filter(|character| !character.is_control()).take(80).collect()
}

pub(crate) fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("实例名称须为 1 至 80 个可见字符".into());
    }
    Ok(())
}

pub(crate) fn resolve_instance_game_version(
    state: &LauncherState,
    current: &Instance,
) -> Result<String, String> {
    let config = state.snapshot()?.config;
    // An unrelated profile in the active folder can have the same name.
    crate::instance_profiles::require_active_loader_folder(&config, current)
        .map_err(|_| format!("{}{}", crate::errors::RETRY_OTHER_FOLDER_PREFIX, current.game_folder))?;
    if let Ok(root) = crate::storage::configured_game_root(Path::new(&config.game_directory)) {
        if let Ok((game_version, _)) = crate::version_context::context_for_version_for(state, &root, &current.version_id) {
            validate_id(&game_version)?;
            return Ok(game_version);
        }
    }
    let current_loader = current.loader.trim().to_ascii_lowercase();
    if current_loader.is_empty() || current_loader == "vanilla" {
        validate_id(&current.version_id)?;
        return Ok(current.version_id.clone());
    }
    Err(BASE_VERSION_UNKNOWN.into())
}
