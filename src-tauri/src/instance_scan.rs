//! Finding the versions in the game folders and keeping their records in step.

use crate::{
    instance_backups::release_unused_icon,
    instance_conversion::{VERSION_DATA_DIRECTORIES, VERSION_DATA_FILES},
    instance_guards::{backup_folder, normalized_folder_identity, pending_conversions, read_intent, require_no_pending_conversion, require_no_pending_restore_for},
    instance_profiles::validate_name,
    instance_records::{set_version_directory, version_instance_id},
    loader_switch::{recover_loader_switches, release_loader_parent},
    models::{Instance, matches_version_folder, same_version_folder},
    state::LauncherState,
    storage::{safe_join, validate_id},
};
use std::{collections::HashMap, fs, path::{Path, PathBuf}};

pub(crate) fn has_version_game_data(directory: &Path) -> bool {
    VERSION_DATA_DIRECTORIES
        .iter()
        .any(|name| directory.join(name).is_dir())
        || VERSION_DATA_FILES
            .iter()
            .any(|name| directory.join(name).is_file())
}

/// The isolation decision for a version folder that does not have a stored
/// record yet. Existing records keep their stored game directory forever.
pub(crate) fn decide_version_isolation(
    root: &Path,
    version: &str,
    global_isolation: bool,
) -> Result<(bool, PathBuf), String> {
    validate_id(version)?;
    let directory = safe_join(root, &format!("versions/{version}"))?;
    let own_data = has_version_game_data(&directory);
    let shared_data = has_version_game_data(root);
    if own_data || (!shared_data && global_isolation) {
        Ok((true, directory))
    } else {
        Ok((false, root.to_path_buf()))
    }
}

/// The version scan of one game folder, returned so bootstrap can list the
/// installed versions without scanning the active folder a second time.
#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceScanReport {
    pub active_versions: Vec<crate::models::InstalledVersion>,
}

/// Bring `state.instances` in line with the version folders that exist on disk.
///
/// This is the only place that creates version-folder records. It is
/// read-only for the game folders themselves: it lists `versions/*`, reads
/// their profiles and keeps the per-instance settings in `state.json`. A folder
/// that disappeared hides its instance immediately and its settings are kept
/// for 30 days in case it comes back. A folder that exists but cannot launch
/// stays listed: only a missing `<name>.json` counts as missing.
#[cfg(test)]
pub(crate) fn sync_version_instances(state: &LauncherState) -> Result<(), String> {
    sync_version_instances_reporting(state).map(|_| ())
}

// The profile scanner returns partial results on I/O errors. Confirm omissions
// with a bounded directory listing only for roots with an unseen record.
pub(crate) fn complete_version_listing<T>(entries: impl Iterator<Item = std::io::Result<T>>) -> bool {
    entries.enumerate().all(|(index, entry)| index < 20_000 && entry.is_ok())
}

pub(crate) fn sync_version_instances_reporting(
    state: &LauncherState,
) -> Result<InstanceScanReport, String> {
    // Startup may have missed a disconnected drive or a busy operation.
    if let Ok(_operation) = state.operation.try_lock() {
        crate::resource_deletion::recover_interrupted_deletions(state);
        crate::loader_publication::recover_configured_roots(state);
    }
    let report = sync_version_instances_using(state, || ())?;
    state.control.refresh_deferred_packs(&state.snapshot()?);
    Ok(report)
}

pub(crate) fn sync_version_instances_using(
    state: &LauncherState,
    mut scanned: impl FnMut(),
) -> Result<InstanceScanReport, String> {
    for _ in 0..4 {
        if let Some(report) = scan_folders_once(state, &mut scanned, version_instance_id)? {
            return Ok(report);
        }
    }
    Err(crate::errors::STORAGE_STATE_CHANGED.into())
}

/// A switch may replace a profile or just its inherited loader. Compare
/// scan inputs in order so a replacement record also invalidates the scan.
fn scan_inputs(data: &crate::models::Persisted) -> impl Iterator<Item = [&str; 8]> {
    data.instances.iter().map(|item| [
        item.id.as_str(), &item.kind, &item.created_at, &item.game_folder,
        &item.game_directory, &item.version_id, &item.loader, &item.loader_version,
    ])
}

/// `None` means the scan raced a change. Read the folders again outside the lock.
pub(crate) fn scan_folders_once(
    state: &LauncherState,
    scanned: &mut impl FnMut(),
    make_id: impl Fn(&str, &str) -> String,
) -> Result<Option<InstanceScanReport>, String> {
    let mut snapshot = state.snapshot()?;
    if !snapshot.pending_managed_deletions.is_empty() || !snapshot.pending_loader_switches.is_empty() {
        if let Ok(_operation) = state.operation.try_lock() {
            crate::instance_removal::recover_managed_deletions(state, &snapshot)?;
            // A reconnected drive can finish a switch missed at startup. Only
            // retry between operations, before scanning with profile ownership.
            if !snapshot.pending_loader_switches.is_empty() {
                state.update(|data| Ok(recover_loader_switches(data)))?;
            }
            snapshot = state.snapshot()?;
        }
    }
    let mut config = snapshot.config.clone();
    let config_changed = config.normalize_game_folders();
    let folders = config.game_folder_roots();
    // Canonicalizing two different spellings can touch both drives. Resolve
    // each stored spelling once, before taking the state writer lock.
    let mut owners = HashMap::new();
    let mut registrations: HashMap<(usize, String), Vec<usize>> = HashMap::new();
    let mut ids = std::collections::HashSet::new();
    for (index, record) in snapshot.instances.iter().enumerate() {
        if !ids.insert(record.id.clone()) {
            return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
        }
        if !record.is_version_folder() {
            continue;
        }
        let owner = owners.entry(record.game_folder.as_str()).or_insert_with(|| {
            folders.iter().position(|folder| crate::models::same_game_folder_path(&record.game_folder, folder))
        });
        if let Some(folder) = *owner {
            registrations.entry((folder, record.version_id.to_uppercase())).or_default().push(index);
        }
    }
    struct FolderScan {
        configured: String,
        root: Option<PathBuf>,
        complete: bool,
        existing: HashMap<String, usize>,
        versions: Vec<crate::models::InstalledVersion>,
    }
    let mut scans = Vec::new();
    for (folder_index, folder) in folders.into_iter().enumerate() {
        match crate::storage::configured_game_root(Path::new(&folder)) {
            Ok(root) => {
                let versions = crate::installed_versions::scan_versions_at_root_with_owned(
                    &root,
                    &config.download_source,
                    Some(&state.data_dir),
                    Some(&snapshot.owned_profiles),
                );
                let listed: std::collections::HashSet<_> = versions.iter().map(|v| v.id.as_str()).collect();
                let unseen = snapshot.instances.iter().any(|item| {
                    item.is_version_folder()
                        && owners.get(item.game_folder.as_str()) == Some(&Some(folder_index))
                        && !listed.contains(item.version_id.as_str())
                });
                // Confirm case variants on disk even on case-sensitive volumes.
                let existing = versions.iter().filter_map(|version| {
                    let candidates = registrations.get(&(folder_index, version.id.to_uppercase()))?;
                    let index = candidates.iter().copied().find(|&index| {
                        same_version_folder(Path::new(&folder), &snapshot.instances[index].version_id, &version.id)
                    })?;
                    Some((version.id.clone(), index))
                }).collect();
                let complete = unseen && safe_join(&root, "versions")
                    .is_ok_and(|path| fs::read_dir(path).is_ok_and(complete_version_listing));
                scans.push(FolderScan {
                    configured: folder,
                    root: Some(root),
                    complete,
                    existing,
                    versions,
                });
            }
            Err(_) => scans.push(FolderScan {
                configured: folder,
                root: None,
                complete: false,
                existing: HashMap::new(),
                versions: Vec::new(),
            }),
        }
    }
    let now = chrono::Utc::now();
    let missing_grace = chrono::Duration::days(30);
    scanned();
    // The profile can be visible while game data is still split across folders.
    let pending = pending_conversions(state)?;
    for scan in &mut scans {
        if let Some(root) = &scan.root {
            scan.versions.retain(|version| !pending.iter().any(|journal| journal.reserves_version(root, &version.id)));
        }
    }
    let active_versions = scans
        .iter()
        .find(|scan| {
            crate::models::same_game_folder_path(&scan.configured, &config.game_directory)
        })
        .map(|scan| scan.versions.clone())
        .unwrap_or_default();
    let published_packs = state.control.deferred_pack_directories(&config);
    let mut scan_changed = false;
    let mut expired_icons = Vec::new();
    let reconciled = state.update(|data| {
        if data.config.game_directory != snapshot.config.game_directory
            || data.config.game_folders != snapshot.config.game_folders
            || data.owned_profiles != snapshot.owned_profiles
            || data.pending_named_isolations != snapshot.pending_named_isolations
            || !data.pending_loader_switches.keys().eq(snapshot.pending_loader_switches.keys())
            || !scan_inputs(data).eq(scan_inputs(&snapshot))
        {
            scan_changed = true;
            return Err(crate::errors::STORAGE_STATE_CHANGED.into());
        }
        if config_changed {
            data.config.normalize_game_folders();
        }
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut changed = config_changed;
        let mut replaced_loaders = Vec::new();
        for scan in &scans {
            let Some(root) = scan.root.as_deref() else {
                continue;
            };
            // Every folder with its own `<name>.json` is an instance, even when
            // its parent or client jar is missing: its worlds and settings must
            // not disappear. Only a deleted profile counts as a missing folder.
            for version in &scan.versions {
                let name = version.id.clone();
                let existing = scan.existing.get(&name).copied();
                let index = if let Some(index) = existing {
                    index
                } else {
                    let id = make_id(&scan.configured, &name);
                    // Legacy IDs fold ASCII case. Only the physical owner match
                    // above can authorize reuse, including within this scan.
                    if !ids.insert(id.clone()) {
                        return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
                    }
                    let (isolated, directory) =
                        decide_version_isolation(root, &name, data.config.version_isolation)?;
                    let loader = version.loader.clone();
                    let loader_version = version.loader_version.clone();
                    let instance = Instance {
                        id,
                        name: name.clone(),
                        version_id: name.clone(),
                        game_directory: crate::storage::display_profile_path(&directory),
                        created_at: now.to_rfc3339(),
                        last_played: None,
                        category: "normal".into(),
                        loader,
                        loader_version,
                        kind: "version".into(),
                        game_folder: scan.configured.clone(),
                        isolated,
                        hidden: false,
                        folder_missing_since: None,
                        issue: version.reason_code.clone(),
                        derived_from: None,
                        ..Default::default()
                    };
                    data.instances.push(instance);
                    changed = true;
                    data.instances.len() - 1
                };
                let record = &mut data.instances[index];
                seen.insert(record.id.clone());
                // Recovery validates the exact identity saved before the swap.
                if !matches!(backup_folder(state, &record.id).and_then(|folder| read_intent(&folder)), Ok(None)) {
                    continue;
                }
                if let Some(expected) = data.pending_named_isolations.remove(&record.id) {
                    let directory = safe_join(root, &format!("versions/{name}"))?;
                    let path = safe_join(&directory, &format!("{name}.json"))?;
                    let bytes = crate::storage::read_local_profile(&path, &name)?;
                    if crate::storage::sha256_bytes(&bytes) == expected {
                        record.created_at = now.to_rfc3339();
                        record.hidden = false;
                        record.isolated = true;
                        set_version_directory(record, &crate::storage::display_profile_path(&directory));
                    }
                    changed = true;
                }
                if record.folder_missing_since.take().is_some() {
                    changed = true;
                }
                if record.version_id != name {
                    if record.isolated {
                        let directory = safe_join(root, &format!("versions/{name}"))?;
                        set_version_directory(record, &crate::storage::display_profile_path(&directory));
                    }
                    record.version_id.clone_from(&name);
                    changed = true;
                }
                // Publication may have replaced a deleted shared version before
                // register_version_instance could switch it to the pack directory.
                if !published_packs.is_empty() {
                    let directory = root.join("versions").join(&name);
                    if published_packs.contains(&directory) {
                        replaced_loaders.push((&scan.configured, &version.id));
                        if record.hidden || !record.isolated || Path::new(&record.game_directory) != directory {
                            record.hidden = false;
                            set_version_directory(record, &crate::storage::display_profile_path(&directory));
                            record.isolated = true;
                            changed = true;
                        }
                    }
                }
                // A scan can fit entirely between profile publication and the
                // registration commit. Only the switch may commit that loader.
                if data.pending_loader_switches.contains_key(&record.id) {
                    continue;
                }
                let vanilla = record.loader == "vanilla";
                let detected_loader = version.loader.as_str();
                let detected_version = version.loader_version.as_str();
                if record.loader.is_empty() || (vanilla && detected_loader != "vanilla") {
                    if detected_loader != record.loader {
                        record.loader = detected_loader.to_owned();
                        record.loader_version = detected_version.to_owned();
                        changed = true;
                    }
                } else if !vanilla && record.loader_version.is_empty() {
                    if detected_loader == record.loader && !detected_version.is_empty() {
                        record.loader_version = detected_version.to_owned();
                        changed = true;
                    }
                } else if !vanilla && record.isolated {
                    // An installer can replace an inherited parent before the
                    // switch ever reaches the child's profile commit.
                    if let Some((kind, build, _)) = version.effective_loader.as_ref().filter(|(kind, build, embedded)| {
                        !embedded && !build.is_empty()
                            && (record.loader != *kind || record.loader_version != *build)
                    }) {
                        if require_no_pending_restore_for(state, record).is_ok() {
                            record.loader = kind.clone();
                            record.loader_version = build.clone();
                            changed = true;
                        }
                    }
                }
                if record.issue != version.reason_code {
                    record.issue = version.reason_code.clone();
                    changed = true;
                }
            }
        }
        let mut expired = Vec::new();
        let mut released = Vec::new();
        for (index, instance) in data.instances.iter_mut().enumerate() {
            if !instance.is_version_folder() || seen.contains(&instance.id) {
                continue;
            }
            if pending.iter().any(|journal| journal.instance_id != instance.id
                && journal.reserves_version(Path::new(&instance.game_folder), &instance.version_id))
            {
                instance.folder_missing_since = Some(String::new());
                continue;
            }
            let Some(Some(owner)) = owners.get(instance.game_folder.as_str()) else { continue };
            let scan = &scans[*owner];
            if !scan.complete { continue; }
            let Some(root) = scan.root.as_deref() else { continue };
            let Ok(folder) = safe_join(root, &format!("versions/{}", instance.version_id)) else { continue };
            match folder.try_exists() {
                Err(_) => continue,
                Ok(true) => {
                    let Ok(profile) = safe_join(&folder, &format!("{}.json", instance.version_id)) else { continue };
                    if matches!(profile.try_exists(), Ok(false)) {
                        // A missing profile hides the instance, but only a missing directory starts the timer.
                        instance.folder_missing_since = Some(String::new());
                        instance.issue = None;
                    }
                    continue;
                }
                Ok(false) => (),
            }
            if instance.folder_missing_since.as_deref().is_none_or(str::is_empty) {
                instance.folder_missing_since = Some(now.to_rfc3339());
                instance.issue = None;
                if let Some(parent) = &instance.derived_from {
                    released.push((parent.clone(), instance.game_folder.clone()));
                }
                changed = true;
            }
            let expired_at = instance
                .folder_missing_since
                .as_deref()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .is_some_and(|value| now.signed_duration_since(value) > missing_grace);
            // A swap can leave the live directory parked until explicit recovery.
            if expired_at && matches!(
                backup_folder(state, &instance.id).and_then(|folder| read_intent(&folder)),
                Ok(None)
            ) {
                expired.push(index);
            }
        }
        for (parent, folder) in released {
            release_loader_parent(data, &parent, &folder);
        }
        for index in expired.into_iter().rev() {
            let expired = data.instances.remove(index);
            data.pending_named_isolations.remove(&expired.id);
            if let Some(icon) = expired.icon_path {
                expired_icons.push(icon);
            }
            changed = true;
        }
        // 2. Records written before this model have no kind; they are managed
        //    instances and must keep working unchanged.
        for instance in &mut data.instances {
            if !instance.is_version_folder() && instance.kind.is_empty() {
                instance.kind = "managed".into();
                changed = true;
            }
        }
        // 3. A loader profile that only exists because a named instance was
        //    published from it is kept on disk but hidden. Restoring it clears
        //    the reference, so the user's choice survives the next scan.
        // A published pack may have reused a deleted loader's folder name.
        for child in &mut data.instances {
            let Some(parent) = child.derived_from.as_deref() else { continue };
            if replaced_loaders.iter().any(|(folder, name)| {
                crate::models::same_game_folder_path(&child.game_folder, folder)
                    && same_version_folder(Path::new(folder), parent, name)
            }) {
                child.derived_from = None;
                changed = true;
            }
        }
        let parent_keys: std::collections::HashSet<(String, String)> = data
            .instances
            .iter()
            .filter(|instance| !instance.hidden && instance.folder_missing_since.is_none())
            .filter_map(|instance| {
                instance
                    .derived_from
                    .as_ref()
                    .map(|parent| (normalized_folder_identity(&instance.game_folder), parent.clone()))
            })
            .collect();
        for instance in &mut data.instances {
            if !instance.is_version_folder()
                || instance.hidden
                || !parent_keys.contains(&(
                    normalized_folder_identity(&instance.game_folder),
                    instance.version_id.clone(),
                ))
            {
                continue;
            }
            instance.hidden = true;
            changed = true;
        }
        Ok(changed)
    });
    if scan_changed {
        return Ok(None);
    }
    reconciled?;
    for icon in expired_icons {
        release_unused_icon(state, Some(&icon));
    }
    Ok(Some(InstanceScanReport { active_versions }))
}

#[cfg(test)]
pub(crate) fn build_instance(
    name: &str,
    version_id: &str,
    directory: &Path,
    loader: &str,
    loader_version: &str,
) -> Result<Instance, String> {
    validate_name(name)?;
    validate_id(version_id)?;
    serde_json::from_value(serde_json::json!({
        "id": uuid::Uuid::new_v4().to_string(), "name": name.trim(),
        "versionId": version_id, "gameDirectory": directory.to_string_lossy(),
        "createdAt": chrono::Utc::now().to_rfc3339(), "lastPlayed": null,
        "category":"整合包", "iconPath":null, "notes":"",
        "loader":loader, "loaderVersion":loader_version, "totalPlayTime":0
    }))
    .map_err(|e| e.to_string())
}

/// A record for an imported `versions/<folder>/` instance.
pub(crate) fn build_version_instance(
    display_name: &str,
    folder: &str,
    directory: &Path,
    game_folder: &str,
    loader: &str,
    loader_version: &str,
) -> Result<Instance, String> {
    validate_name(display_name)?;
    validate_id(folder)?;
    Ok(Instance {
        id: version_instance_id(game_folder, folder),
        name: display_name.trim().to_owned(),
        version_id: folder.to_owned(),
        game_directory: crate::storage::display_profile_path(directory),
        created_at: chrono::Utc::now().to_rfc3339(),
        last_played: None,
        category: "整合包".into(),
        loader: loader.into(),
        loader_version: loader_version.into(),
        kind: "version".into(),
        game_folder: game_folder.into(),
        isolated: true,
        hidden: false,
        folder_missing_since: None,
        ..Default::default()
    })
}

pub(crate) fn require_version_owner(
    instances: &[Instance], id: &str, folder: &str, version: &str,
) -> Result<(), String> {
    if instances.iter().any(|item| item.id == id && !matches_version_folder(item, folder, version)) {
        return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
    }
    Ok(())
}

/// Register an imported version-folder instance. A hidden record for the same
/// folder (kept while its folder was missing) is revived with the new files.
pub(crate) fn register_version_instance(
    state: &LauncherState,
    value: Instance,
) -> Result<Instance, String> {
    register_version_instance_with(state, value, |_, _| {})
}

/// Commit any associated receipt in the very same state replacement as the row.
pub(crate) fn register_version_instance_with(
    state: &LauncherState,
    value: Instance,
    registered: impl FnOnce(&mut crate::models::Persisted, &Instance),
) -> Result<Instance, String> {
    require_no_pending_conversion(state, &value)?;
    state.update(|data| {
        require_version_owner(&data.instances, &value.id, &value.game_folder, &value.version_id)?;
        let instance = if let Some(existing) = data.instances.iter_mut().find(|item| {
            matches_version_folder(item, &value.game_folder, &value.version_id)
        }) {
            data.pending_named_isolations.remove(&existing.id);
            existing.hidden = false;
            existing.folder_missing_since = None;
            // Explicit registration brings new files, even when the folder ID
            // and imported creation time match the previous instance.
            existing.created_at = chrono::Utc::now().to_rfc3339();
            set_version_directory(existing, &value.game_directory);
            if value.icon_path.is_some() && existing.icon_path.as_deref().is_none_or(|path| {
                crate::instance_records::pack_icon_relative(Path::new(&existing.game_directory), Path::new(path)).is_some()
            }) {
                existing.icon_path.clone_from(&value.icon_path);
            }
            existing.version_id.clone_from(&value.version_id);
            existing.name.clone_from(&value.name);
            existing.loader.clone_from(&value.loader);
            existing.loader_version.clone_from(&value.loader_version);
            existing.kind = "version".into();
            existing.game_folder.clone_from(&value.game_folder);
            existing.isolated = true;
            existing.derived_from.clone_from(&value.derived_from);
            existing.clone()
        } else {
            if data.instances.iter().any(|item| item.game_directory == value.game_directory) {
                return Err("实例已经登记，已保留其目录".into());
            }
            data.instances.push(value.clone());
            value
        };
        registered(data, &instance);
        Ok(instance)
    })
}

pub(crate) fn register(state: &LauncherState, value: Instance) -> Result<Instance, String> {
    state.update(|data| {
        if data
            .instances
            .iter()
            .any(|item| item.id == value.id || item.game_directory == value.game_directory)
        {
            return Err("实例已经登记，已保留其目录".into());
        }
        data.instances.push(value.clone());
        Ok(value)
    })
}
