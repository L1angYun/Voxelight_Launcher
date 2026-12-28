//! The profile of this launcher: one state.json, held by one process, read and
//! changed through LauncherState.

use tauri::State;
use crate::{
    models::{CURRENT_SCHEMA_VERSION, Config, GameFolder, Persisted, normalized_game_folder_path, same_game_folder_path},
    network::for_config_builder,
    sources::{trusted_client_redirect, validate_mirror_file_redirect},
    storage::{configured_game_root, data_directory, display_profile_path, explicit_data_directory, json_body, safe_join, to_process_path},
};
use serde_json::Value;
use std::{fs, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Duration};

pub(crate) fn select_game_directory(dedicated: Option<String>, legacy: Option<String>) -> Option<String> {
    dedicated
        .filter(|path| !path.trim().is_empty())
        .or_else(|| legacy.filter(|path| !path.trim().is_empty()))
}

pub(crate) fn select_fallback_data_directory(local: Option<PathBuf>) -> Result<PathBuf, String> {
    local
        .map(|path| path.join("dev.voxelight.launcher-fallback"))
        .ok_or_else(|| "无法定位用户数据回退目录".into())
}

pub(crate) fn fallback_data_directory() -> Result<PathBuf, String> {
    select_fallback_data_directory(dirs::data_local_dir())
}

/// `<root>/instances/<id>` → `<root>`. Only a launcher-managed layout yields a
/// root; an arbitrary directory must not turn its parent into a game folder.
pub(crate) fn legacy_managed_root(directory: &str) -> Option<String> {
    let directory = Path::new(directory);
    let instances = directory.parent()?;
    if !instances
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("instances"))
    {
        return None;
    }
    instances.parent().map(|root| root.to_string_lossy().into_owned())
}

/// Ids of managed records that the migration assigns a game folder to: they
/// were written by a single-folder launcher and carry no folder of their own.
pub(crate) fn unassigned_managed_records(raw: &Value) -> Vec<String> {
    raw.get("instances")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|instance| {
            instance.get("kind").and_then(Value::as_str) != Some("version")
                && instance
                    .get("gameFolder")
                    .and_then(Value::as_str)
                    .is_none_or(|folder| folder.trim().is_empty())
        })
        .filter_map(|instance| instance.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// The second half of the managed-record migration, which needs the file
/// system. The old launcher stored managed directories under the canonical
/// root, while the library compares a record's folder with the configured
/// spelling. A record whose root is the same directory as a configured folder
/// (a junction, symlink or alternate spelling) takes that folder's spelling;
/// a record in a folder that is no longer configured (the user changed the
/// game directory) brings that folder back into the list, inactive. Either
/// way no migrated instance disappears from the library.
pub(crate) fn adopt_migrated_managed_folders(data: &mut Persisted, ids: &[String]) -> bool {
    let identity = |folder: &str| {
        configured_game_root(Path::new(folder))
            .ok()
            .map(|root| normalized_game_folder_path(&root.to_string_lossy()))
    };
    let mut changed = false;
    for instance in data
        .instances
        .iter_mut()
        .filter(|instance| !instance.is_version_folder() && ids.contains(&instance.id))
    {
        let folder = instance.game_folder.trim().to_owned();
        if folder.is_empty() {
            continue;
        }
        let roots = data.config.game_folder_roots();
        let configured = roots
            .iter()
            .find(|root| same_game_folder_path(root, &folder))
            .or_else(|| {
                let own = identity(&folder)?;
                roots.iter().find(|root| identity(root).as_deref() == Some(own.as_str()))
            })
            .cloned();
        match configured {
            Some(configured) => {
                if instance.game_folder != configured {
                    instance.game_folder = configured;
                    changed = true;
                }
            }
            None => {
                data.config.game_folders.push(GameFolder {
                    path: folder,
                    label: String::new(),
                    active: false,
                    ..Default::default()
                });
                changed = true;
            }
        }
    }
    if changed {
        data.config.normalize_game_folders();
    }
    changed
}

pub(crate) fn migrate_state_json(mut value: Value) -> Result<Value, String> {
    let version = value
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if version > CURRENT_SCHEMA_VERSION as u64 {
        return Err("配置来自更新版本的 Voxelight，请先升级启动器".into());
    }
    let root = value
        .as_object_mut()
        .ok_or_else(|| "配置根节点必须是对象".to_string())?;
    // Only the old default is ambiguous. Mark every profile before a later explicit Stable choice.
    let migrated = root.insert("updateChannelMigrated".into(), Value::Bool(true));
    // Before automatic memory, a config had no mode and was read as manual with
    // the old 4096 MB default. Move that untouched default to automatic once.
    let memory_migrated = root.insert("memoryModeMigrated".into(), Value::Bool(true));
    let legacy_folder = {
        let config = root
            .entry("config")
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .ok_or_else(|| "config 必须是对象".to_string())?;
        if migrated != Some(Value::Bool(true)) && config.get("updateChannel").and_then(Value::as_str) == Some("stable") {
            config.insert("updateChannel".into(), Value::String("auto".into()));
        }
        if memory_migrated != Some(Value::Bool(true))
            && config.get("memoryMode").and_then(Value::as_str).unwrap_or("manual") == "manual"
            && config.get("maxMemoryMb").and_then(Value::as_u64).unwrap_or(4096) == 4096
            && config.get("minMemoryMb").is_none_or(Value::is_null)
        {
            config.insert("memoryMode".into(), Value::String("auto".into()));
        }
        config
            .entry("effects")
            .or_insert_with(|| Value::String("full".into()));
        config
            .entry("worldScene")
            .or_insert_with(|| Value::String("horizon".into()));
        config
            .entry("worldMaterial")
            .or_insert_with(|| Value::String("lattice".into()));
        if !config.contains_key("accentSource") {
            let branded = config
                .get("accentColor")
                .and_then(Value::as_str)
                .is_some_and(|color| color.eq_ignore_ascii_case("#b4f17a"));
            config.insert(
                "accentSource".into(),
                Value::String(if branded { "system" } else { "custom" }.into()),
            );
        }
        config
            .entry("language")
            .or_insert_with(|| Value::String("system".into()));
        config
            .entry("soundEnabled")
            .or_insert_with(|| Value::Bool(false));
        config.entry("notificationsEnabled").or_insert(Value::Bool(true));
        if config.get("defaultSkin").and_then(Value::as_str) == Some("lumen") {
            config.insert("defaultSkin".into(), Value::String("steve".into()));
        }
        // The single game directory becomes the first entry of the folder
        // list. Its spelling and every other preference stay untouched.
        let legacy_folder = config
            .get("gameDirectory")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_owned);
        let folder_list_missing = !matches!(
            config.get("gameFolders"),
            Some(Value::Array(folders)) if !folders.is_empty()
        );
        if folder_list_missing {
            if let Some(path) = &legacy_folder {
                config.insert(
                    "gameFolders".into(),
                    serde_json::json!([{ "path": path, "label": "", "active": true }]),
                );
            }
        }
        legacy_folder
    };
    if let Some(instances) = root.get_mut("instances").and_then(Value::as_array_mut) {
        for instance in instances {
            let Some(instance) = instance.as_object_mut() else {
                continue;
            };
            let kind = instance
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            if kind.is_empty() {
                instance.insert("kind".into(), Value::String("managed".into()));
            }
            // A managed instance belongs to the game folder that held its
            // record, never to whichever folder is active at the next start.
            // Version records always carry their own folder.
            if kind != "version"
                && instance
                    .get("gameFolder")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            {
                // A managed record belongs to the folder that contains its own
                // gameDirectory's `instances/` directory. The active folder is
                // only a fallback for records that no longer name a directory.
                let own_root = instance
                    .get("gameDirectory")
                    .and_then(Value::as_str)
                    .and_then(legacy_managed_root);
                if let Some(folder) = own_root.or_else(|| legacy_folder.clone()) {
                    instance.insert("gameFolder".into(), Value::String(folder));
                }
            }
        }
    }
    if let Some(config) = root.get_mut("config").and_then(Value::as_object_mut) {
        for key in ["javaPath", "customBackground", "gameDirectory"] {
            if let Some(value) = config.get_mut(key) {
                clean_json_path(value);
            }
        }
        if let Some(folders) = config.get_mut("gameFolders").and_then(Value::as_array_mut) {
            for folder in folders {
                if let Some(path) = folder.get_mut("path") {
                    clean_json_path(path);
                }
            }
        }
    }
    if let Some(instances) = root.get_mut("instances").and_then(Value::as_array_mut) {
        for instance in instances {
            let Some(instance) = instance.as_object_mut() else {
                continue;
            };
            for key in ["javaPath", "iconPath", "gameDirectory", "gameFolder"] {
                if let Some(value) = instance.get_mut(key) {
                    clean_json_path(value);
                }
            }
        }
    }
    root.insert(
        "schemaVersion".into(),
        Value::from(CURRENT_SCHEMA_VERSION as u64),
    );
    Ok(value)
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StorageRecoveryReason {
    Unavailable,
    Corrupt,
    NewerSchema,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageRecovery {
    reason: StorageRecoveryReason,
    primary_directory: Option<String>,
    primary_state_path: Option<String>,
    primary_state_retained: bool,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StorageStatus {
    active_directory: String,
    recovery: Option<StorageRecovery>,
}

#[derive(Debug)]
pub(crate) enum ProfileLoadError {
    InUse(PathBuf),
    Unavailable(String),
    Corrupt(String),
    NewerSchema(u64),
    Changed,
    FallbackUnavailable {
        primary: Box<Self>,
        directory: PathBuf,
        fallback: Box<Self>,
    },
}

impl ProfileLoadError {
    fn recovery_reason(&self) -> StorageRecoveryReason {
        match self {
            Self::Corrupt(_) => StorageRecoveryReason::Corrupt,
            Self::NewerSchema(_) => StorageRecoveryReason::NewerSchema,
            _ => StorageRecoveryReason::Unavailable,
        }
    }

    pub(crate) fn in_use_detail(&self) -> Option<(&Path, Option<String>)> {
        match self {
            Self::InUse(directory) => Some((directory, None)),
            Self::FallbackUnavailable {
                primary, fallback, ..
            } => fallback
                .in_use_detail()
                .map(|(directory, _)| (directory, Some(primary.to_string()))),
            _ => None,
        }
    }
}

impl std::fmt::Display for ProfileLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InUse(directory) => {
                write!(f, "Profile in use: {}", display_profile_path(directory))
            }
            Self::Unavailable(detail) => f.write_str(detail),
            Self::Corrupt(detail) => write!(f, "配置损坏或不能迁移：{detail}"),
            Self::NewerSchema(version) => write!(
                f,
                "配置来自更新版本的 Voxelight，请先升级启动器（schemaVersion: {version}）"
            ),
            Self::Changed => f.write_str(crate::errors::STORAGE_STATE_CHANGED),
            Self::FallbackUnavailable {
                primary,
                directory,
                fallback,
            } => write!(
                f,
                "启动器数据目录不可用。primary: {primary}; fallback {}: {fallback}",
                directory.display()
            ),
        }
    }
}

impl std::error::Error for ProfileLoadError {}

pub(crate) fn clean_json_path(value: &mut Value) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    let cleaned = display_profile_path(Path::new(text));
    if cleaned == text {
        return false;
    }
    *value = Value::String(cleaned);
    true
}

pub(crate) fn unavailable(error: impl ToString) -> ProfileLoadError {
    ProfileLoadError::Unavailable(error.to_string())
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct StateStamp {
    generation: u64,
    hash: [u8; 32],
}

#[derive(Default)]
pub(crate) struct RetainedFields {
    root: serde_json::Map<String, Value>,
    config: serde_json::Map<String, Value>,
}

impl RetainedFields {
    fn from_state(raw: &Value, decoded: &Persisted) -> serde_json::Result<Self> {
        let known = serde_json::to_value(decoded)?;
        let extras = |source: &Value, known: &Value| {
            source
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, _)| key.as_str() != "writeGeneration" && known.get(*key).is_none())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        };
        Ok(Self {
            root: extras(raw, &known),
            config: extras(&raw["config"], &known["config"]),
        })
    }

    // Preserve only additive top-level and configuration fields known at load.
    // Account and instance arrays always follow the successfully edited model.
    fn apply_to(&self, raw: &mut Value) {
        if let Some(root) = raw.as_object_mut() {
            for (key, value) in &self.root {
                root.entry(key.clone()).or_insert_with(|| value.clone());
            }
            if let Some(config) = root.get_mut("config").and_then(Value::as_object_mut) {
                for (key, value) in &self.config {
                    config.entry(key.clone()).or_insert_with(|| value.clone());
                }
            }
        }
    }
}

pub(crate) struct ActiveState {
    data: Persisted,
    revision: Option<StateStamp>,
    retained_fields: RetainedFields,
}

pub(crate) const STATE_FILE: &str = "state.json";
pub(crate) const PROFILE_LOCK: &str = "launcher-profile.lock";

pub(crate) fn open_profile_lock(directory: &Path) -> Result<fs::File, ProfileLoadError> {
    fs::create_dir_all(directory).map_err(unavailable)?;
    let path = safe_join(directory, PROFILE_LOCK).map_err(unavailable)?;
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // A second launcher can open it to ask for the lock, but cannot replace the name
        // under a live handle. Do not delete the sidecar when closing the launcher.
        options.share_mode(0x1 | 0x2);
    }
    let file = options.open(path).map_err(unavailable)?;
    if !file.metadata().map_err(unavailable)?.is_file() {
        return Err(unavailable("启动器数据目录的锁不是普通文件"));
    }
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(ProfileLoadError::InUse(directory.to_owned())),
        Err(fs::TryLockError::Error(error)) => Err(unavailable(error)),
    }
}

pub(crate) fn state_stamp(raw: &Value, bytes: &[u8]) -> Result<StateStamp, ProfileLoadError> {
    let generation = match raw.get("writeGeneration") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| ProfileLoadError::Corrupt("writeGeneration 必须是无符号整数".into()))?,
        None => 0, // pre-round-4 JSON
    };
    Ok(StateStamp {
        generation,
        hash: <sha2::Sha256 as sha2::Digest>::digest(bytes).into(),
    })
}

pub(crate) fn state_contents(directory: &Path) -> Result<Option<(Value, StateStamp)>, ProfileLoadError> {
    let path = safe_join(directory, STATE_FILE).map_err(unavailable)?;
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(unavailable("启动器配置不是普通文件")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unavailable(error)),
    }
    match fs::read(path) {
        Ok(bytes) => {
            let raw = serde_json::from_slice(json_body(&bytes))
                .map_err(|error| ProfileLoadError::Corrupt(error.to_string()))?;
            let stamp = state_stamp(&raw, &bytes)?;
            Ok(Some((raw, stamp)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unavailable(error)),
    }
}

/// Runs under the state's lock, so it must not call back into the state.
type AssistantWatcher = Box<dyn Fn(Option<&crate::models::assistant::AssistantConfigV2>) + Send + Sync>;

#[derive(Default)]
struct FileWrites {
    count: Mutex<usize>,
    drained: std::sync::Condvar,
}

pub(crate) struct FileWrite(Arc<FileWrites>);

impl Drop for FileWrite {
    fn drop(&mut self) {
        let mut count = self.0.count.lock().unwrap_or_else(|e| e.into_inner());
        *count -= 1;
        if *count == 0 {
            self.0.drained.notify_all();
        }
    }
}

// Downloads share a single active task and its cancellation signal. A private
// stage can lend the operation lock only to short, non-download commands on a
// separate game. Keep those commands serialized with each other as well.
pub(crate) struct PrivateGameWork {
    game: Option<PathBuf>,
    operation: Arc<tokio::sync::OwnedMutexGuard<()>>,
    local: Arc<tokio::sync::Mutex<()>>,
}

pub(crate) struct LocalGameOperation {
    _operation: Arc<tokio::sync::OwnedMutexGuard<()>>,
    _local: Option<tokio::sync::OwnedMutexGuard<()>>,
}

pub struct LauncherState {
    file_writes: Arc<FileWrites>,
    active: Mutex<ActiveState>,
    closing: std::sync::atomic::AtomicBool,
    pub data_dir: PathBuf,
    client: Result<reqwest::Client, String>,
    mirror_client: Result<reqwest::Client, String>,
    pub operation: Arc<tokio::sync::Mutex<()>>,
    private_work: Mutex<std::sync::Weak<PrivateGameWork>>,
    assistant_watcher: std::sync::OnceLock<AssistantWatcher>,
    pub control: crate::downloads::DownloadControl,
    /// Replayed IPC commands share the first run by request id.
    pub(crate) request_ledger: crate::request_ledger::RequestLedger,
    pub games: Arc<crate::running_games::GameRegistry>,
    /// Per-session reachability verdict for the "auto" download source. A leaf
    /// lock: never taken while holding `active`, never persisted.
    pub(crate) source_verdict: tokio::sync::Mutex<Option<crate::sources::Verdict>>,
    /// Invalidate even a probe in flight without taking its lock under the configuration lock.
    pub(crate) source_settings_changed: std::sync::atomic::AtomicBool,
    /// The startup only sweep runs once per launcher process and only while it
    /// holds the operation lock. Bootstrap is called by every reload, so a
    /// later reload must never delete a stage an import is still writing.
    pub(crate) startup_sweep_attempted: std::sync::atomic::AtomicBool,
    recovery: Option<StorageRecovery>,
    _profile_lock: fs::File,
}

impl LauncherState {
    pub(crate) fn private_game_work(
        &self, operation: tokio::sync::OwnedMutexGuard<()>, game: &Path,
    ) -> Arc<PrivateGameWork> {
        let work = Arc::new(PrivateGameWork {
            game: crate::storage::canonical_game_directory(game).ok(),
            operation: Arc::new(operation),
            local: Default::default(),
        });
        *self.private_work.lock().unwrap_or_else(|error| error.into_inner()) = Arc::downgrade(&work);
        work
    }

    /// The owner alone admits new work. A command already admitted keeps
    /// the operation lock until it finishes, even if the owner is cancelled.
    pub(crate) async fn local_game_operation(
        &self, resolve: impl FnOnce() -> Result<PathBuf, String>,
    ) -> LocalGameOperation {
        use crate::storage::{canonical_game_directory, directory_tail};
        let window = self.private_work.lock().unwrap_or_else(|error| error.into_inner()).clone();
        if let Some(local) = window.upgrade().map(|work| work.local.clone()) {
            let guard = local.lock_owned().await;
            if let Some(work) = window.upgrade() {
                if let (Some(active), Ok(other)) = (&work.game, resolve().and_then(|game| canonical_game_directory(&game))) {
                    if directory_tail(&other, active).is_none() && directory_tail(active, &other).is_none() {
                        return LocalGameOperation { _operation: work.operation.clone(), _local: Some(guard) };
                    }
                }
            }
        }
        // Never hold the local lock while queueing for the active game.
        let operation = self.operation.clone().lock_owned().await;
        LocalGameOperation { _operation: Arc::new(operation), _local: None }
    }

    pub fn load() -> Result<Self, ProfileLoadError> {
        Self::load_selected(
            explicit_data_directory(
                std::env::var_os("VOXELIGHT_LAUNCHER_DATA_DIR").map(PathBuf::from),
                std::env::var_os("MINECRAFT_LAUNCHER_DATA_DIR").map(PathBuf::from),
            ),
            data_directory(),
            fallback_data_directory,
        )
    }

    fn load_selected<F>(
        explicit: Option<PathBuf>,
        primary: Result<PathBuf, String>,
        fallback: F,
    ) -> Result<Self, ProfileLoadError>
    where
        F: FnOnce() -> Result<PathBuf, String>,
    {
        match explicit {
            Some(directory) => Self::load_from(directory),
            None => Self::load_with_fallback(primary, fallback),
        }
    }

    pub(crate) fn load_with_fallback<F>(
        primary_directory: Result<PathBuf, String>,
        fallback_directory: F,
    ) -> Result<Self, ProfileLoadError>
    where
        F: FnOnce() -> Result<PathBuf, String>,
    {
        let (primary, failure) = match primary_directory {
            Ok(directory) => {
                eprintln!(
                    "[voxelight/storage] loading primary state from {}",
                    directory.display()
                );
                match Self::load_from(directory.clone()) {
                    Ok(state) => return Ok(state),
                    Err(error @ (ProfileLoadError::InUse(_) | ProfileLoadError::Changed)) => {
                        return Err(error);
                    }
                    Err(error) => (Some(directory), error),
                }
            }
            Err(error) => (None, unavailable(error)),
        };

        let directory = fallback_directory()
            .map_err(|error| unavailable(format!("primary: {failure}; fallback: {error}")))?;
        if primary.as_ref().is_some_and(|path| path == &directory) {
            return Err(failure);
        }
        let primary_state_path = primary.as_ref().map(|path| path.join(STATE_FILE));
        let retained = primary_state_path.as_ref().is_some_and(|path| {
            fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
        });
        let recovery = StorageRecovery {
            reason: failure.recovery_reason(),
            primary_directory: primary.as_deref().map(display_profile_path),
            primary_state_path: primary_state_path.as_deref().map(display_profile_path),
            primary_state_retained: retained,
        };
        eprintln!(
            "[voxelight/storage] primary failed: {failure}; falling back to {}",
            directory.display()
        );
        let mut state = Self::load_from(directory.clone()).map_err(|error| {
            ProfileLoadError::FallbackUnavailable {
                primary: Box::new(failure),
                directory,
                fallback: Box::new(error),
            }
        })?;
        state.recovery = Some(recovery);
        Ok(state)
    }

    pub(crate) fn load_from(data_dir: PathBuf) -> Result<Self, ProfileLoadError> {
        fs::create_dir_all(&data_dir).map_err(unavailable)?;
        // Alternate spellings must acquire the same lock. Paths derived from
        // this directory are also passed to Java, so keep ordinary spelling.
        let identity = std::fs::canonicalize(data_dir).map_err(unavailable)?;
        let data_dir = to_process_path(&identity).map_err(unavailable)?;
        let profile_lock = open_profile_lock(&identity)?;
        let stored = state_contents(&data_dir)?;
        let mut migrated_managed = Vec::new();
        let (mut data, revision, retained_fields, mut needs_write) = match stored {
            Some((raw, stamp)) => {
                migrated_managed = unassigned_managed_records(&raw);
                let version = raw
                    .get("schemaVersion")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if version > u64::from(CURRENT_SCHEMA_VERSION) {
                    return Err(ProfileLoadError::NewerSchema(version));
                }
                let migrated =
                    migrate_state_json(raw.clone()).map_err(ProfileLoadError::Corrupt)?;
                let needs_write = raw != migrated || raw.get("writeGeneration").is_none();
                let data: Persisted = serde_json::from_value(migrated.clone())
                    .map_err(|error| ProfileLoadError::Corrupt(error.to_string()))?;
                let retained_fields =
                    RetainedFields::from_state(&migrated, &data).map_err(unavailable)?;
                (data, Some(stamp), retained_fields, needs_write)
            }
            None => (Persisted::default(), None, RetainedFields::default(), true),
        };
        if let Some(directory) = select_game_directory(
            std::env::var("VOXELIGHT_LAUNCHER_GAME_DIR").ok(),
            std::env::var("MINECRAFT_LAUNCHER_GAME_DIR").ok(),
        ) {
            let directory = directory.trim().to_owned();
            if data.config.game_directory != directory {
                data.config.game_directory = directory;
                needs_write = true;
            }
            // The explicit directory joins the list and becomes the active
            // folder, keeping the user's other folders.
            needs_write |= data.config.normalize_game_folders();
        }
        needs_write |= data.config.normalize_game_folders();
        needs_write |= data.config.normalize_profile_paths();
        needs_write |= crate::loader_switch::recover_loader_switches(&mut data);
        needs_write |= adopt_migrated_managed_folders(&mut data, &migrated_managed);
        // A hand-edited or copied profile can carry user:password@ in the proxy
        // host. Drop that before any config snapshot reaches the webview.
        needs_write |= crate::network::strip_host_userinfo(&mut data.config);
        // Both clients read saved proxy credentials during construction.
        let gone = crate::secrets::recover(&data_dir, &data.discarded_secret_folders);
        let builder = reqwest::Client::builder()
            .user_agent(concat!("VoxelightLauncher/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(20))
            .timeout(std::time::Duration::from_secs(180))
            .redirect(crate::request_pacing::redirect_policy(
                |next, first| trusted_client_redirect(next, first).is_ok(),
                "too many redirects",
                "untrusted download redirect",
            ));
        let client = crate::network::for_config_builder(&data_dir, &data.config, builder)
            .and_then(|builder| builder.build().map_err(|_| "proxy.connection".into()));
        let mirror_client = mirror_download_client(&data_dir, &data.config);
        let control = crate::downloads::DownloadControl::load(
            data_dir.clone(),
            data.config.download_limit_kib,
            &data,
        )
        .map_err(unavailable)?;
        // DownloadControl::load has durably replaced the reconciled journal.
        needs_write |= data.pending_resource_creation.take().is_some();
        control.set_concurrency(data.config.download_concurrency);
        let mut state = Self::new(data_dir, data, revision, client, mirror_client, control, profile_lock);
        state.active.get_mut().map_err(unavailable)?.retained_fields = retained_fields;
        if needs_write {
            state.save().map_err(|error| {
                if error == crate::errors::STORAGE_STATE_CHANGED {
                    ProfileLoadError::Changed
                } else {
                    unavailable(error)
                }
            })?;
        }
        if !gone.is_empty() {
            let cleared = state.update(|data| {
                data.discarded_secret_folders.retain(|name| !gone.contains(name));
                Ok(())
            });
            if let Err(error) = cleared {
                eprintln!("[voxelight/reset] deferred key cleanup: {error}");
            }
        }
        Ok(state)
    }

    fn new(
        data_dir: PathBuf,
        data: Persisted,
        revision: Option<StateStamp>,
        client: Result<reqwest::Client, String>,
        mirror_client: Result<reqwest::Client, String>,
        control: crate::downloads::DownloadControl,
        profile_lock: fs::File,
    ) -> Self {
        control.set_retry_folder(&data.config.game_directory);
        Self {
            file_writes: Default::default(),
            closing: Default::default(),
            active: Mutex::new(ActiveState {
                data,
                revision,
                retained_fields: RetainedFields::default(),
            }),
            data_dir,
            client,
            mirror_client,
            operation: Default::default(),
            private_work: Default::default(),
            assistant_watcher: Default::default(),
            control,
            request_ledger: Default::default(),
            games: Default::default(),
            source_verdict: tokio::sync::Mutex::new(None),
            source_settings_changed: std::sync::atomic::AtomicBool::new(false),
            startup_sweep_attempted: std::sync::atomic::AtomicBool::new(false),
            recovery: None,
            _profile_lock: profile_lock,
        }
    }

    #[cfg(test)]
    pub(crate) fn test_fixture(
        data_dir: PathBuf,
        data: Persisted,
        client: reqwest::Client,
    ) -> Self {
        let profile_lock = open_profile_lock(&data_dir).unwrap();
        let revision = state_contents(&data_dir).unwrap().map(|(_, stamp)| stamp);
        let mirror_client = mirror_download_client(&data_dir, &data.config);
        Self::new(
            data_dir,
            data,
            revision,
            Ok(client),
            mirror_client,
            Default::default(),
            profile_lock,
        )
    }

    /// As at startup when the proxy settings could not build a client.
    #[cfg(test)]
    pub(crate) fn fail_client(&mut self, error: &str) {
        self.client = Err(error.to_owned());
    }

    pub(crate) fn client(&self) -> Result<&reqwest::Client, String> {
        self.client.as_ref().map_err(Clone::clone)
    }

    pub(crate) fn mirror_client(&self) -> Result<&reqwest::Client, String> {
        self.mirror_client.as_ref().map_err(Clone::clone)
    }

    pub(crate) fn storage_status(&self) -> StorageStatus {
        StorageStatus {
            active_directory: display_profile_path(&self.data_dir),
            recovery: self.recovery.as_ref().map(|status| StorageRecovery {
                reason: status.reason,
                primary_directory: status.primary_directory.clone(),
                primary_state_path: status.primary_state_path.clone(),
                primary_state_retained: status.primary_state_retained,
            }),
        }
    }

    /// Copy just one record and release the state lock before reading icon files.
    pub(crate) fn instance_record(&self, id: &str) -> Option<crate::models::Instance> {
        let state = self.active.lock().ok()?;
        state.data.instances.iter().find(|row| row.id == id).cloned()
    }

    pub fn snapshot(&self) -> Result<Persisted, String> {
        self.active
            .lock()
            .map(|state| state.data.clone())
            .map_err(|_| "配置锁异常".into())
    }

    /// The close coordinator owns this gate. A late worker can finish
    /// draining the mutex, but cannot freeze a window after cancellation.
    pub(crate) fn begin_close(&self) -> bool {
        !self.closing.swap(true, std::sync::atomic::Ordering::AcqRel)
    }

    pub(crate) fn set_closing(&self, closing: bool) {
        self.closing.store(closing, std::sync::atomic::Ordering::Release);
    }

    /// Reserve before waiting on the operation lock. Move the reservation into
    /// blocking workers so cancellation of the caller cannot release it early.
    pub(crate) fn admit_file_write(&self) -> Result<FileWrite, String> {
        let mut count = self.file_writes.count.lock().map_err(|_| "File write lock failed")?;
        if self.closing.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Launcher is closing".into());
        }
        *count += 1;
        Ok(FileWrite(self.file_writes.clone()))
    }

    pub(crate) fn wait_for_save(&self) -> bool {
        let writes = &self.file_writes;
        let Ok(count) = writes.count.lock() else { return false };
        let drained = writes.drained.wait_timeout_while(count, std::time::Duration::from_secs(5), |n| *n != 0);
        if !drained.is_ok_and(|(count, _)| *count == 0) {
            return false;
        }
        // Profile writers hold this mutex through the final file replacement.
        self.active.lock().is_ok()
    }

    fn writer(&self) -> Result<std::sync::MutexGuard<'_, ActiveState>, String> {
        let state = self.active.lock().map_err(|_| "配置锁异常")?;
        if self.closing.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Launcher is closing".into());
        }
        Ok(state)
    }

    pub fn save(&self) -> Result<(), String> {
        let mut state = self.writer()?;
        state.revision =
            Some(self.write(&state.data, state.revision.as_ref(), &state.retained_fields)?);
        Ok(())
    }

    pub fn update<T>(
        &self,
        action: impl FnOnce(&mut Persisted) -> Result<T, String>,
    ) -> Result<T, String> {
        self.update_locked(self.writer()?, action)
    }

    /// Closing waits for this reservation. Only its owning profile may use it.
    pub(crate) fn update_admitted<T>(
        &self,
        admission: &FileWrite,
        action: impl FnOnce(&mut Persisted) -> Result<T, String>,
    ) -> Result<T, String> {
        if !Arc::ptr_eq(&self.file_writes, &admission.0) {
            return Err("File write belongs to another profile".into());
        }
        self.update_locked(self.active.lock().map_err(|_| "配置锁异常")?, action)
    }

    fn update_locked<T>(
        &self,
        mut state: std::sync::MutexGuard<'_, ActiveState>,
        action: impl FnOnce(&mut Persisted) -> Result<T, String>,
    ) -> Result<T, String> {
        self.check_current(state.revision.as_ref())?;
        let mut next = state.data.clone();
        let result = action(&mut next)?;
        // Scans and bootstrap call update on every start. Writing the same
        // profile again would bump writeGeneration and wake other launchers that
        // watch state.json, so only a real change reaches the disk.
        let changed = serde_json::to_value(&next).map_err(|error| error.to_string())?
            != serde_json::to_value(&state.data).map_err(|error| error.to_string())?;
        if changed {
            state.revision =
                Some(self.write(&next, state.revision.as_ref(), &state.retained_fields)?);
        }
        let previous = &state.data.config;
        if next.config.download_source != previous.download_source
            || next.config.proxy_mode != previous.proxy_mode
            || next.config.proxy_scheme != previous.proxy_scheme
            || next.config.proxy_host != previous.proxy_host
            || next.config.proxy_port != previous.proxy_port
        {
            self.source_settings_changed.store(true, std::sync::atomic::Ordering::Release);
        }
        if next.config.game_directory != state.data.config.game_directory {
            self.control.set_retry_folder(&next.config.game_directory);
        }
        if state.data.config.assistant != next.config.assistant {
            if let Some(changed) = self.assistant_watcher.get() {
                changed(next.config.assistant.as_ref());
            }
        }
        state.data = next;
        Ok(result)
    }

    /// The one listener for changed assistant settings, set once at startup.
    pub(crate) fn watch_assistant(&self, changed: impl Fn(Option<&crate::models::assistant::AssistantConfigV2>) + Send + Sync + 'static) {
        let _ = self.assistant_watcher.set(Box::new(changed));
    }

    fn check_current(&self, revision: Option<&StateStamp>) -> Result<(), String> {
        let current = match state_contents(&self.data_dir) {
            Ok(current) => current,
            Err(ProfileLoadError::Corrupt(_) | ProfileLoadError::NewerSchema(_)) => {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
            Err(error) => return Err(error.to_string()),
        };
        if current.as_ref().map(|(_, stamp)| stamp) != revision {
            return Err(crate::errors::STORAGE_STATE_CHANGED.into());
        }
        Ok(())
    }

    fn write(
        &self,
        data: &Persisted,
        revision: Option<&StateStamp>,
        retained: &RetainedFields,
    ) -> Result<StateStamp, String> {
        self.check_current(revision)?;
        let generation = revision
            .map_or(0, |stamp| stamp.generation)
            .checked_add(1)
            .ok_or("启动器数据代次已达上限，未保存")?;
        let mut raw = serde_json::to_value(data).map_err(|error| error.to_string())?;
        retained.apply_to(&mut raw);
        raw["writeGeneration"] = Value::from(generation);
        let bytes = serde_json::to_vec_pretty(&raw).map_err(|error| error.to_string())?;
        let stamp = state_stamp(&raw, &bytes).map_err(|error| error.to_string())?;
        let temp = safe_join(
            &self.data_dir,
            &format!("state-{}.tmp", uuid::Uuid::new_v4()),
        )?;
        let file = safe_join(&self.data_dir, STATE_FILE)?;
        let mut pending = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|error| error.to_string())?;
        use std::io::Write;
        let written = pending.write_all(&bytes).and_then(|_| pending.sync_all());
        drop(pending);
        let result = written
            .map_err(|error| error.to_string())
            .and_then(|_| self.check_current(revision))
            .and_then(|_| {
                fs::rename(&temp, file).map_err(|error| format!("保存配置失败：{error}"))
            });
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result.map(|_| stamp)
    }
}

#[cfg(test)]
pub(crate) struct SameRootFixture {
    pub(crate) state: LauncherState,
    pub(crate) instance: crate::models::Instance,
    pub(crate) game: PathBuf,
    // The state (and its profile lock) drops before this owned test directory.
    root: crate::staging::StagingDirectory,
}

#[cfg(test)]
impl SameRootFixture {
    pub(crate) fn new() -> Self {
        let root = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/same-root-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let profile = root.path().join("profile");
        let game_root = root.path().join("game");
        let game = game_root.join("instances/SameRoot");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir(&profile).unwrap();
        let instance = crate::models::Instance {
            id: "same-root-instance".into(),
            name: "Same-root fixture instance".into(),
            version_id: "1.21.1".into(),
            game_directory: game.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let state = LauncherState::test_fixture(
            profile,
            Persisted {
                config: crate::models::Config {
                    game_directory: game_root.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                instances: vec![instance.clone()],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        Self { state, instance, game, root }
    }

    pub(crate) fn root(&self) -> &Path {
        self.root.path()
    }

    pub(crate) fn mark_running(&self) {
        #[cfg(windows)]
        let same_directory = self.game.with_file_name("sameroot");
        #[cfg(not(windows))]
        let same_directory = self.game.join(".");
        assert_ne!(
            same_directory.display().to_string(),
            self.game.canonicalize().unwrap().display().to_string(),
            "the fixture must register a different spelling of the same directory",
        );
        self.state
            .games
            .fixture_running_directory(&same_directory, Some("unrelated-running-instance"));
    }
}

pub(crate) fn mirror_download_client(data_dir: &Path, config: &Config) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("VoxelightLauncher/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(180))
        .redirect(crate::request_pacing::redirect_policy(
            |next, _| validate_mirror_file_redirect(next).is_ok(),
            "too many redirects",
            "unsafe mirror file redirect",
        ));
    crate::network::for_config_builder(data_dir, config, builder)?
        .build()
        .map_err(|_| "proxy.connection".into())
}

pub(crate) fn for_state_builder(
    state: &crate::state::LauncherState,
    builder: reqwest::ClientBuilder,
) -> Result<reqwest::ClientBuilder, String> {
    for_config_builder(&state.data_dir, &state.snapshot()?.config, builder)
}

pub(crate) type Shared<'a> = State<'a, Arc<LauncherState>>;

#[cfg(test)]
mod tests;
