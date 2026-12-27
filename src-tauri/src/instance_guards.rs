//! What must hold before the files of an instance change: its game is stopped, and no
//! conversion or restore of it is waiting to be finished.

use crate::{
    errors::{AppError, AppResult},
    models::{Config, Instance, Persisted},
    state::LauncherState,
    storage::{checked_absolute, retry_transient_io, safe_join, validate_id},
};
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::{Path, PathBuf}};
use uuid::Uuid;

pub(crate) fn pending_restore_tokens(state: &LauncherState) -> Option<std::collections::HashSet<Uuid>> {
    let mut tokens = std::collections::HashSet::new();
    let root = checked_absolute(&state.data_dir.join("instance-backups")).ok()?;
    if directory_present(&root).ok()? {
        for entry in fs::read_dir(&root).ok()? {
            let entry = entry.ok()?;
            let path = checked_absolute(&entry.path()).ok()?;
            if entry.file_type().ok()?.is_dir() {
                if let Some(intent) = read_intent(&path).ok()? {
                    tokens.insert(intent.token);
                }
            }
        }
    }
    Some(tokens)
}

pub(crate) fn instance(data: &Persisted, id: &str) -> Result<Instance, String> {
    data.instances
        .iter()
        .find(|value| value.id == id)
        .cloned()
        .ok_or_else(|| "实例不存在，请刷新实例列表".into())
}

pub(crate) fn instance_root(state: &LauncherState) -> Result<PathBuf, String> {
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let instances = safe_join(&root, "instances")?;
    fs::create_dir_all(&instances).map_err(|e| format!("无法创建实例目录：{e}"))?;
    checked_absolute(&instances)
}

/// One game folder the launcher may read. `game_directory` mirrors the path of
/// the active entry so the rest of the code keeps one authoritative root.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ConversionJournal {
    pub(crate) instance_id: String,
    pub(crate) source: String,
    pub(crate) target: String,
    pub(crate) name: String,
    pub(crate) game_version: String,
    pub(crate) installed_id: String,
    pub(crate) loader: String,
    pub(crate) loader_version: String,
    pub(crate) phase: String,
    #[serde(default)]
    pub(crate) backup_id: String,
    /// The configured game-folder spelling that owns `target`. Recovery must
    /// keep it even when another folder became active in the meantime.
    #[serde(default)]
    pub(crate) game_folder: String,
    /// Set by conversions that checked their game folder and target before
    /// writing anything. A journal without it comes from an earlier version,
    /// which could journal a conversion and then fail that check on every
    /// start without moving anything.
    #[serde(default)]
    pub(crate) validated: bool,
    #[serde(default)]
    pub(crate) profile_sha256: Option<String>,
}

pub(crate) fn conversion_folder(state: &LauncherState) -> Result<PathBuf, String> {
    let folder = checked_absolute(&state.data_dir.join("instance-conversions"))?;
    fs::create_dir_all(&folder).map_err(|error| format!("无法创建实例转换记录目录：{error}"))?;
    checked_absolute(&folder)
}

pub(crate) fn conversion_journal_path(state: &LauncherState, instance_id: &str) -> Result<PathBuf, String> {
    validate_id(instance_id)?;
    safe_join(&conversion_folder(state)?, &format!("{instance_id}.json"))
}

pub(crate) fn read_conversion_journal(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Option<ConversionJournal>, String> {
    let path = conversion_journal_path(state, instance_id)?;
    match retry_transient_io(|| fs::read(&path)) {
        Ok(bytes) => {
            let journal = serde_json::from_slice::<ConversionJournal>(&bytes)
                .map_err(|error| format!("实例转换记录无效：{error}"))?;
            if journal.instance_id != instance_id {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
            Ok(Some(journal))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取实例转换记录：{error}")),
    }
}

/// Every conversion that has not finished. A journal nobody can read names no
/// folder: it still blocks its own instance, never the other ones.
pub(crate) fn pending_conversions(state: &LauncherState) -> Result<Vec<ConversionJournal>, String> {
    let folder = conversion_folder(state)?;
    let entries = retry_transient_io(|| fs::read_dir(&folder))
        .map_err(|error| format!("无法读取实例转换记录：{error}"))?;
    Ok(entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let id = file.to_str()?.strip_suffix(".json")?;
            read_conversion_journal(state, id).ok().flatten()
        })
        .collect())
}

impl ConversionJournal {
    pub(crate) fn reserves_version(&self, root: &Path, version: &str) -> bool {
        self.name.eq_ignore_ascii_case(version)
            && conversion_folder_matches(&self.target, &root.join("versions").join(version))
    }

    fn reserves_directory(&self, directory: &Path) -> bool {
        conversion_folder_matches(&self.source, directory) || conversion_folder_matches(&self.target, directory)
    }
}

pub(crate) fn require_version_available(state: &LauncherState, root: &Path, version: &str) -> Result<(), String> {
    require_directory_available(state, &root.join("versions").join(version))
}

pub(crate) fn require_directory_available(state: &LauncherState, directory: &Path) -> Result<(), String> {
    if pending_conversions(state)?.iter().any(|journal| journal.reserves_directory(directory)) {
        return Err(crate::errors::CONVERSION_PENDING.into());
    }
    if restore_reserves_directory(state, directory)? {
        return Err(crate::errors::RESTORE_PENDING.into());
    }
    Ok(())
}

/// An unfinished restore or pack update can have parked its live directory.
/// Another instance published at that path would make its recovery refuse.
/// An intent nobody can read reserves its registered instance's directory.
pub(crate) fn restore_reserves_directory(state: &LauncherState, directory: &Path) -> Result<bool, String> {
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    if !directory_present(&root)? {
        return Ok(false);
    }
    let data = state.snapshot()?;
    for entry in fs::read_dir(&root).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.file_type().map_err(|error| error.to_string())?.is_dir() {
            continue;
        }
        let folders = match read_intent(&entry.path()) {
            Ok(None) => continue,
            Ok(Some(intent)) => vec![intent.before.game_directory, intent.after.game_directory],
            Err(_) => data.instances.iter()
                .filter(|item| entry.file_name().to_str() == Some(item.id.as_str()))
                .map(|item| item.game_directory.clone())
                .collect(),
        };
        if folders.iter().any(|folder| conversion_folder_matches(folder, directory)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a configured game-folder spelling names `root`: the same spelling
/// under the one shared normalisation, or the same directory once links are
/// resolved. The configured folder itself may be a junction or symlink (the
/// rest of the launcher accepts that through `configured_game_root`), so the
/// spelling is never refused for being a link.
pub(crate) fn conversion_folder_matches(folder: &str, root: &Path) -> bool {
    let folder = folder.trim();
    if folder.is_empty() {
        return false;
    }
    if normalized_folder_identity(folder) == normalized_folder_identity(&root.to_string_lossy()) {
        return true;
    }
    let (Ok(configured), Ok(root)) = (
        configured_game_root(Path::new(folder)),
        configured_game_root(root),
    ) else {
        return false;
    };
    // Canonicalization preserves the spelling of a missing tail. Use the
    // filesystem's ordinal case comparison for parked Windows destinations.
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
        let left: Vec<_> = configured.as_os_str().encode_wide().collect();
        let right: Vec<_> = root.as_os_str().encode_wide().collect();
        unsafe { CompareStringOrdinal(&left, &right, true) == CSTR_EQUAL }
    }
    #[cfg(not(windows))]
    {
        normalized_folder_identity(&configured.to_string_lossy())
            == normalized_folder_identity(&root.to_string_lossy())
    }
}

/// The live profile may be missing or already replaced during a swap.
/// Include the original even if an older scan expired its registration.
pub(crate) fn pending_version_profiles(
    state: &LauncherState, data: &Persisted, root: &Path,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let backups = checked_absolute(&state.data_dir.join("instance-backups"))?;
    let mut profiles = Vec::new();
    if !directory_present(&backups)? {
        return Ok(profiles);
    }
    let in_root = |item: &Instance| item.is_version_folder()
        && conversion_folder_matches(&item.game_folder, root);
    for entry in fs::read_dir(backups).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.file_type().map_err(|error| error.to_string())?.is_dir() {
            continue;
        }
        let intent = match read_intent(&entry.path()) {
            Ok(Some(intent)) => intent,
            Ok(None) => continue,
            Err(_) => {
                if data.instances.iter().any(|item| {
                    entry.file_name().to_str() == Some(item.id.as_str()) && !in_root(item)
                }) {
                    continue;
                }
                return Err(crate::errors::RESTORE_PENDING.into());
            }
        };
        let item = &intent.before;
        if intent.original.is_none() || !in_root(item) {
            continue;
        }
        let name = &item.version_id;
        validate_id(name)?;
        let live = safe_join(root, &format!("versions/{name}"))?;
        let paths = intent_paths(&intent, item, &live)?;
        let original = if directory_present(&paths.previous)? { &paths.previous } else { &live };
        let bytes = crate::storage::read_local_profile(&safe_join(original, &format!("{name}.json"))?, name)
            .map_err(|_| crate::errors::RESTORE_PENDING)?;
        profiles.push((name.clone(), bytes));
    }
    Ok(profiles)
}

/// The path spelling used for identity. Existing records keep the id they were
/// written with; a scan matches them by (game folder, version) first.
pub(crate) fn normalized_folder_identity(folder: &str) -> String {
    crate::models::normalized_game_folder_path(folder)
}

pub(crate) fn stopped_instance_directory(state: &LauncherState, value: &Instance) -> Result<PathBuf, String> {
    let config = state.snapshot()?.config;
    let directory = crate::instance_paths::game_directory(&config, &value.version_id, Some(value))?;
    let identity = state.games.require_directory_stopped(&directory, Some(&value.id), false)?;
    crate::storage::to_process_path(&identity)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryPaths {
    current_directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) previous_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restored_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_backup_id: Option<String>,
    /// The operation the pending record belongs to (a backup restore or a
    /// modpack update), when it could be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<RestoreKind>,
}

impl RecoveryPaths {
    pub(crate) fn current(current: &Path) -> Self {
        Self {
            current_directory: current.to_string_lossy().into_owned(),
            previous_directory: None,
            restored_directory: None,
            previous_backup_id: None,
            kind: None,
        }
    }

    pub(crate) fn of(mut self, kind: RestoreKind) -> Self {
        self.kind = Some(kind);
        self
    }

    pub(crate) fn error(self, code: &str, detail: impl Into<String>) -> AppError {
        let mut error = AppError::new(code)
            .with_param("currentDirectory", self.current_directory)
            .with_detail(detail);
        if let Some(path) = self.previous_directory {
            error = error.with_param("previousDirectory", path);
        }
        if let Some(path) = self.restored_directory {
            error = error.with_param("restoredDirectory", path);
        }
        if let Some(id) = self.previous_backup_id {
            error = error.with_param("previousBackupId", id);
        }
        if let Some(kind) = self.kind {
            error = error.with_param("kind", serde_json::to_value(kind).unwrap_or_default());
        }
        error
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoreIntent {
    pub(crate) token: Uuid,
    /// Intents written before pack updates existed have no kind: a backup.
    #[serde(default)]
    pub(crate) kind: RestoreKind,
    pub(crate) before: Instance,
    pub(crate) after: Instance,
    pub(crate) original: Option<RestoreIdentity>,
    pub(crate) selected: RestoreIdentity,
}

/// What an intent's stage is: a backup being restored (`selected` is that
/// backup) or a modpack update (`selected` is the file list of the stage,
/// kept beside the intent).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RestoreKind {
    #[default]
    Backup,
    PackUpdate,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RestoreIdentity {
    pub(crate) id: Uuid,
    pub(crate) manifest_sha256: String,
}

pub(crate) const RESTORE_INTENT: &str = "restore-in-progress.json";
pub(crate) const MAX_RESTORE_INTENT_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) struct RestorePaths {
    pub(crate) live: PathBuf,
    pub(crate) stage: PathBuf,
    pub(crate) previous: PathBuf,
}

pub(crate) fn restore_stage_parent(live: &Path) -> Result<PathBuf, String> {
    checked_absolute(live)?;
    let parent = live.parent().ok_or("实例目录无效")?;
    // Other launchers list every folder in versions/ as an instance.
    if parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("versions")) {
        let root = parent.parent().ok_or("实例目录无效")?;
        safe_join(root, crate::pack_staging::PACK_STAGING_DIRECTORY)
    } else {
        Ok(parent.to_owned())
    }
}

impl RestorePaths {
    pub(crate) fn new(live: &Path, token: Uuid) -> Result<Self, String> {
        let staging_parent = restore_stage_parent(live)?;
        Ok(Self {
            live: live.to_owned(),
            stage: safe_join(&staging_parent, &format!(".restore-{token}"))?,
            previous: safe_join(&staging_parent, &format!(".before-restore-{token}"))?,
        })
    }

    /// Recover with the new staging layout, or the old sibling layout if a
    /// pre-upgrade intent left its durable copy in versions/.
    fn resolve(live: &Path, token: Uuid) -> Result<Self, String> {
        let current = Self::new(live, token)?;
        if directory_present(&current.stage)? || directory_present(&current.previous)? {
            return Ok(current);
        }
        let parent = live.parent().ok_or("实例目录无效")?;
        let legacy = Self {
            live: live.to_owned(),
            stage: safe_join(parent, &format!(".restore-{token}"))?,
            previous: safe_join(parent, &format!(".before-restore-{token}"))?,
        };
        if directory_present(&legacy.stage)? || directory_present(&legacy.previous)? {
            return Ok(legacy);
        }
        Ok(current)
    }

    pub(crate) fn locations(&self, intent: &RestoreIntent) -> RecoveryPaths {
        let mut locations = RecoveryPaths::current(&self.live);
        locations.restored_directory = self
            .stage
            .is_dir()
            .then(|| self.stage.to_string_lossy().into_owned());
        locations.previous_directory = self
            .previous
            .is_dir()
            .then(|| self.previous.to_string_lossy().into_owned());
        locations.previous_backup_id = intent.original.as_ref().map(|backup| backup.id.to_string());
        locations.of(intent.kind)
    }
}

pub(crate) fn directory_present(path: &Path) -> Result<bool, String> {
    checked_absolute(path)?;
    match fs::symlink_metadata(path) {
        Ok(stat) if stat.is_dir() => Ok(true),
        Ok(_) => Err("恢复路径不是普通目录".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("无法检查恢复路径：{error}")),
    }
}

pub(crate) fn backup_folder(state: &LauncherState, instance_id: &str) -> Result<PathBuf, String> {
    validate_id(instance_id)?;
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    safe_join(&root, instance_id)
}

pub(crate) fn intent_paths(intent: &RestoreIntent, current: &Instance, live: &Path) -> Result<RestorePaths, String> {
    validate_intent(intent, current)?;
    RestorePaths::resolve(live, intent.token)
}

pub(crate) fn validate_intent(intent: &RestoreIntent, current: &Instance) -> Result<(), String> {
    if intent.before.game_directory != current.game_directory
        || intent.after.game_directory != current.game_directory
        || intent.before.id != current.id
        || intent.after.id != current.id
        || intent
            .original
            .as_ref()
            .is_some_and(|before| before.id == intent.selected.id)
    {
        return Err("恢复记录与当前实例不一致".into());
    }
    Ok(())
}

pub(crate) fn read_intent(folder: &Path) -> Result<Option<RestoreIntent>, String> {
    let path = safe_join(folder, RESTORE_INTENT)?;
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("无法读取恢复记录：{error}")),
    };
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("恢复记录路径无效".into());
    }
    let mut bytes = vec![];
    (&mut file)
        .take(MAX_RESTORE_INTENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_RESTORE_INTENT_BYTES {
        return Err("恢复记录过大".into());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("恢复记录无效：{e}"))
}

pub(crate) fn require_no_pending_conversion(state: &LauncherState, instance: &Instance) -> Result<(), String> {
    let own = !matches!(conversion_journal_path(state, &instance.id)?.try_exists(), Ok(false));
    if own || pending_conversions(state)?.iter().any(|journal| {
        journal.reserves_directory(Path::new(&instance.game_directory))
            || journal.reserves_version(Path::new(&instance.game_folder), &instance.version_id)
    }) {
        return Err(crate::errors::CONVERSION_PENDING.into());
    }
    Ok(())
}

/// Launching or changing an instance while a restore or pack update of it is
/// unfinished would change what that recovery checks. An unreadable record
/// counts as unfinished.
pub(crate) fn require_no_pending_restore(state: &LauncherState, instance_id: &str) -> Result<(), String> {
    require_no_pending_restore_for(state, &instance(&state.snapshot()?, instance_id)?)
}

pub(crate) fn require_no_pending_restore_for(state: &LauncherState, instance: &Instance) -> Result<(), String> {
    require_no_pending_conversion(state, instance)?;
    match read_intent(&backup_folder(state, &instance.id)?) {
        Ok(None) => Ok(()),
        Ok(Some(_)) | Err(_) => Err(crate::errors::RESTORE_PENDING.into()),
    }
}

/// H06 for installs: the configured root, refused while a game launched from
/// it runs. Launch preparation calls install_with_config directly, so starting
/// another instance from the same root stays possible.
pub(crate) fn require_install_root_stopped(state: &LauncherState, config: &Config) -> Result<PathBuf, String> {
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    state.games.require_root_stopped(&root)?;
    Ok(root)
}

/// The guard of every command that writes into a game directory. Reading one
/// stays possible while a restore waits to be finished.
pub(crate) fn stopped_game_root(
    state: &LauncherState,
    root: &Path,
    instance_id: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(id) = instance_id {
        crate::instance_guards::require_no_pending_restore(state, id)?;
    }
    crate::instance_guards::require_directory_available(state, root)?;
    state.games.require_directory_stopped(root, instance_id, false)
}

pub(crate) fn target_running(
    data: &Persisted,
    version_id: &str,
    instance_id: Option<&str>,
    running: &[crate::running_games::RunningGame],
) -> bool {
    let instance = crate::instance_paths::target_instance(data, version_id, instance_id)
        .ok()
        .flatten();
    let directory = crate::instance_paths::game_directory(&data.config, version_id, instance)
        .and_then(|path| crate::storage::canonical_game_directory(&path)).ok();
    running.iter().any(|game| {
        (instance_id.is_some() && game.instance_id.as_deref() == instance_id)
            || directory
                .as_ref()
                .is_some_and(|directory| crate::storage::same_canonical_directory(directory, Path::new(&game.game_directory)))
    })
}

/// Only the running-game part of `require_resource_stopped`. Return the
/// resolved instance so both checks use the same snapshot.
pub(crate) fn require_target_stopped(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> AppResult<Option<String>> {
    let data = state.snapshot()?;
    let instance = crate::instance_paths::target_instance(&data, version_id, instance_id)
        .map_err(|error| crate::errors::expected(error))?;
    let directory = crate::instance_paths::game_directory(&data.config, version_id, instance)?;
    if instance.is_none() {
        crate::instance_guards::require_version_available(state, Path::new(&data.config.game_directory), version_id)?;
    }
    state.games.require_directory_stopped(&directory, instance_id, false)?;
    Ok(instance.map(|instance| instance.id.clone()))
}

pub(crate) fn configured_game_root(path: &Path) -> Result<PathBuf, String> {
    crate::storage::configured_game_root(path)
}
