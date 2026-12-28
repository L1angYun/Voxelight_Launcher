use crate::storage::safe_join;
use std::path::Path;
use serde::{Deserialize, Serialize};

pub(crate) mod assistant;

pub const CURRENT_SCHEMA_VERSION: u32 = 2;

/// Windows' own default system accent. Voxelight has no brand accent: this is
/// the stored default and the fallback when the native system accent cannot be
/// read, so the two cannot drift apart.
pub const DEFAULT_ACCENT_COLOR: &str = "#0078d4";

/// The retired Voxelight brand green. It is only recognised by the accent
/// migration; it is never a default, a fallback, or a preset.
const LEGACY_BRAND_ACCENT_COLOR: &str = "#b4f17a";

fn legacy_memory_mode() -> String {
    "manual".into()
}

/// One game folder the launcher may read. `game_directory` mirrors the path of
/// the active entry so the rest of the code keeps one authoritative root.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct GameFolder {
    pub path: String,
    pub label: String,
    pub active: bool,
    #[serde(skip_deserializing)]
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub game_directory: String,
    /// Every game folder the user added, in display order. The active entry's
    /// path always equals `game_directory` after normalization.
    #[serde(default)]
    pub game_folders: Vec<GameFolder>,
    pub java_path: String,
    pub max_memory_mb: u32,
    #[serde(default = "legacy_memory_mode")]
    pub memory_mode: String,
    pub min_memory_mb: Option<u32>,
    pub jvm_arguments: String,
    pub version_isolation: bool,
    pub theme: String,
    pub download_concurrency: usize,
    pub microsoft_client_id: String,
    pub download_limit_kib: u64,
    pub download_source: String,
    pub proxy_mode: String,
    pub proxy_scheme: String,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub game_proxy_mode: String,
    pub screen_width: u32,
    pub screen_height: u32,
    pub language: String,
    pub accent_color: String,
    pub effects: String,
    pub world_scene: String,
    pub world_material: String,
    pub world_weather: String,
    /// The town whose weather "local" shows. None asks Windows for the position.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather_place: Option<WeatherPlace>,
    pub accent_source: String,
    pub sound_enabled: bool,
    pub notifications_enabled: bool,
    pub custom_background: Option<String>,
    pub ambient_light_enabled: bool,
    pub ambient_light_intensity: u8,
    pub background_blur: u8,
    pub background_dim: u8,
    pub background_drift: bool,
    /// Keep the 3D world running over a chosen background image.
    pub background_world: bool,
    pub java_auto_download: bool,
    pub use_patched_lwjgl: bool,
    pub patched_lwjgl_notice_shown: bool,
    /// Check for launcher updates in the background after start (HSR default: on).
    pub check_for_updates: bool,
    /// "auto" (GitHub and Gitee at once), "github" or "gitee".
    pub update_source: String,
    /// "auto" follows the running build, "stable" excludes pre-releases, "beta" includes them.
    pub update_channel: String,
    pub default_skin: String,
    /// Kept for profiles shared with launchers that only know the first-run flag.
    pub tour_completed: bool,
    /// Last tour seen, independent of patch and prerelease numbers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tour_version: Option<String>,
    #[serde(default, deserialize_with = "crate::assistant::profiles::deserialize_config", skip_serializing_if = "Option::is_none")]
    pub assistant: Option<crate::models::assistant::AssistantConfigV2>,
    /// Built-in assistant provider: "openai" (OpenAI-compatible) or "anthropic".
    pub assistant_provider: String,
    /// Optional custom API base URL (HTTPS, or loopback HTTP for local models).
    pub assistant_base_url: String,
    /// Model identifier sent to the user's configured AI provider.
    pub assistant_model: String,
    /// Permission level for assistant and MCP tools: "readOnly", "controlled", or "fullAccess".
    pub assistant_permission: String,
    /// Localhost TCP port for the opt-in MCP server (127.0.0.1 only).
    pub assistant_mcp_port: u16,
    /// Proactively wake Lumen on crashes and failures (only applies once Lumen is configured).
    pub assistant_proactive: bool,
}

/// The official launcher's folder, `%APPDATA%\.minecraft` (resolved through the known
/// folder, not the environment).
#[cfg(not(test))]
fn default_game_directory() -> String {
    dirs::config_dir()
        .unwrap_or_else(|| ".".into())
        .join(".minecraft")
        .to_string_lossy()
        .into()
}

/// Tests must never see the player's real `%APPDATA%\.minecraft`: a fixture that keeps
/// the default folder list would otherwise scan, hide or delete inside it. This folder
/// under the crate's target never exists.
#[cfg(test)]
fn default_game_directory() -> String {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("no-default-game-dir")
        .join(".minecraft")
        .to_string_lossy()
        .into()
}

impl Default for Config {
    fn default() -> Self {
        let game_directory = std::env::var("VOXELIGHT_LAUNCHER_GAME_DIR")
            .or_else(|_| std::env::var("MINECRAFT_LAUNCHER_GAME_DIR"))
            .unwrap_or_else(|_| default_game_directory());
        Self {
            game_folders: vec![GameFolder {
                path: game_directory.clone(),
                label: String::new(),
                active: true,
                ..Default::default()
            }],
            game_directory,
            java_path: String::new(),
            max_memory_mb: 4096,
            memory_mode: "auto".into(),
            min_memory_mb: None,
            jvm_arguments: "-XX:+UseG1GC".into(),
            version_isolation: true,
            theme: "system".into(),
            download_concurrency: 8,
            microsoft_client_id: String::new(),
            download_limit_kib: 0,
            download_source: "official".into(),
            proxy_mode: "system".into(),
            proxy_scheme: "http".into(),
            proxy_host: String::new(),
            proxy_port: 0,
            game_proxy_mode: "system".into(),
            screen_width: 1280,
            screen_height: 720,
            language: "system".into(),
            accent_color: DEFAULT_ACCENT_COLOR.into(),
            effects: "full".into(),
            world_scene: "horizon".into(),
            world_material: "lattice".into(),
            world_weather: "clouds".into(),
            weather_place: None,
            accent_source: "system".into(),
            sound_enabled: false,
            notifications_enabled: true,
            custom_background: None,
            ambient_light_enabled: true,
            ambient_light_intensity: 60,
            background_blur: 8,
            background_dim: 35,
            background_drift: false,
            background_world: true,
            java_auto_download: true,
            use_patched_lwjgl: true,
            patched_lwjgl_notice_shown: false,
            check_for_updates: true,
            update_source: "auto".into(),
            update_channel: "auto".into(),
            default_skin: "steve".into(),
            tour_completed: false,
            tour_version: None,
            assistant: None,
            assistant_provider: "openai".into(),
            assistant_base_url: String::new(),
            assistant_model: String::new(),
            assistant_permission: "readOnly".into(),
            assistant_mcp_port: 25590,
            assistant_proactive: true,
        }
    }
}

impl Config {
    /// Migrate accent values written by older launcher versions.
    ///
    /// A system-sourced `accent_color` is only the starting value of the custom
    /// picker, so the retired brand green becomes Windows' default accent. A
    /// user-picked custom colour is never changed. The old "voxelight" source
    /// no longer exists because the brand accent was removed; those profiles
    /// follow the system accent from now on.
    pub fn migrate_legacy_accent(&mut self) {
        if self.accent_source.eq_ignore_ascii_case("voxelight") {
            self.accent_source = "system".into();
        }
        if self.accent_source == "system"
            && self
                .accent_color
                .eq_ignore_ascii_case(LEGACY_BRAND_ACCENT_COLOR)
        {
            self.accent_color = DEFAULT_ACCENT_COLOR.into();
        }
    }

    pub(crate) fn with_folder_availability(mut self) -> Self {
        let paths: Vec<String> = self.game_folders.iter().map(|folder| folder.path.clone()).collect();
        for (folder, gone) in self.game_folders.iter_mut().zip(crate::game_folders::game_folders_disconnected(&paths)) {
            folder.available = !gone;
        }
        self
    }

    /// State and exported presets must not retain results from a particular drive scan.
    pub(crate) fn saved_config(&self) -> serde_json::Value {
        let mut saved = serde_json::json!(self);
        for folder in saved["gameFolders"].as_array_mut().into_iter().flatten() {
            if let Some(entry) = folder.as_object_mut() {
                entry.remove("available");
            }
        }
        saved
    }

    /// Older profiles can still carry the verbatim prefix canonicalize added to
    /// picked paths; keep the display spelling whenever it can be shown safely.
    pub(crate) fn normalize_profile_paths(&mut self) -> bool {
        let mut changed = clean_profile_path(&mut self.java_path);
        changed |= clean_profile_path(&mut self.game_directory);
        if let Some(path) = &mut self.custom_background {
            changed |= clean_profile_path(path);
        }
        for folder in &mut self.game_folders {
            changed |= clean_profile_path(&mut folder.path);
        }
        changed
    }

    /// Bring a loaded, hand-edited or renderer-supplied configuration to the
    /// one-entry-per-folder model. The legacy single `gameDirectory` becomes
    /// the first entry, and the active entry always mirrors `gameDirectory`.
    /// Returns whether anything changed so the caller can persist the migration.
    pub fn normalize_game_folders(&mut self) -> bool {
        let original = self.clone();
        let mut folders: Vec<GameFolder> = Vec::new();
        for folder in self.game_folders.drain(..) {
            let path = folder.path.trim().to_owned();
            let label = folder.label.trim().to_owned();
            if path.is_empty()
                || folders
                    .iter()
                    .any(|existing| same_game_folder_path(&existing.path, &path))
            {
                continue;
            }
            folders.push(GameFolder {
                path,
                label,
                active: folder.active,
                ..Default::default()
            });
        }
        let current = self.game_directory.trim().to_owned();
        let mut active = if current.is_empty() {
            folders
                .iter()
                .position(|folder| folder.active)
                .or(if folders.is_empty() { None } else { Some(0) })
        } else {
            folders
                .iter()
                .position(|folder| same_game_folder_path(&folder.path, &current))
        };
        if active.is_none() && !current.is_empty() {
            folders.push(GameFolder {
                path: current.clone(),
                label: String::new(),
                active: false,
                ..Default::default()
            });
            active = Some(folders.len() - 1);
        }
        if let Some(index) = active {
            self.game_directory = folders[index].path.clone();
            for (position, folder) in folders.iter_mut().enumerate() {
                folder.active = position == index;
            }
        } else {
            self.game_directory.clear();
        }
        self.game_folders = folders;
        self != &original
    }

    /// The configured folders, active first, then the remaining ones in saved
    /// order. The legacy `gameDirectory` is included by normalization.
    pub fn game_folder_roots(&self) -> Vec<String> {
        let mut roots = Vec::new();
        if !self.game_directory.trim().is_empty() {
            roots.push(self.game_directory.trim().to_owned());
        }
        for folder in &self.game_folders {
            if !folder.path.trim().is_empty()
                && !roots
                    .iter()
                    .any(|root| same_game_folder_path(root, &folder.path))
            {
                roots.push(folder.path.trim().to_owned());
            }
        }
        roots
    }

    /// A display label for a configured folder: the user's label, otherwise the
    /// folder's own name, never an empty string.
    #[cfg(test)]
    pub fn game_folder_label(&self, path: &str) -> String {
        if let Some(folder) = self
            .game_folders
            .iter()
            .find(|folder| same_game_folder_path(&folder.path, path))
        {
            if !folder.label.trim().is_empty() {
                return folder.label.trim().to_owned();
            }
        }
        std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| path.to_owned())
    }
}

/// One stable spelling for generated IDs and legacy list de-duplication:
/// separators and a trailing slash are normalized and ASCII case is folded.
pub(crate) fn normalized_game_folder_path(folder: &str) -> String {
    folder_spelling(folder).to_ascii_lowercase()
}

fn folder_spelling(folder: &str) -> String {
    crate::storage::display_profile_path(std::path::Path::new(folder.trim()))
        .trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

#[cfg(test)]
thread_local! {
    pub(crate) static FOLDER_PROBES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Two spellings name the same folder only when they are the same spelling or
/// resolve to the same on-disk canonical path. A case-only difference is not
/// proof: NTFS folders can be case-sensitive, and a missing path has no
/// on-disk spelling to compare.
pub(crate) fn same_game_folder_path(left: &str, right: &str) -> bool {
    let left_spelling = folder_spelling(left);
    let right_spelling = folder_spelling(right);
    if left_spelling == right_spelling {
        return true;
    }
    #[cfg(test)]
    FOLDER_PROBES.with(|count| count.set(count.get() + 1));
    let canonical = |path: &str| {
        crate::storage::canonical_existing_ancestor(std::path::Path::new(path.trim()))
            .ok()
            .map(|path| folder_spelling(&path.to_string_lossy()))
    };
    matches!(
        (canonical(left), canonical(right)),
        (Some(left), Some(right)) if left == right
    )
}

fn clean_profile_path(value: &mut String) -> bool {
    let next = crate::storage::display_profile_path(std::path::Path::new(value));
    if next == *value {
        false
    } else {
        *value = next;
        true
    }
}

fn clean_optional_profile_path(value: &mut Option<String>) -> bool {
    match value {
        Some(path) => clean_profile_path(path),
        None => false,
    }
}

fn deserialize_profile_path<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut value = String::deserialize(deserializer)?;
    clean_profile_path(&mut value);
    Ok(value)
}

fn deserialize_optional_profile_path<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut value = Option::<String>::deserialize(deserializer)?;
    clean_optional_profile_path(&mut value);
    Ok(value)
}

impl PartialEq for Config {
    fn eq(&self, other: &Self) -> bool {
        // Config carries no floats or maps of note; compare through serde so a
        // newly added preference cannot silently escape change detection.
        serde_json::to_value(self).ok() == serde_json::to_value(other).ok()
    }
}

fn serialize_config<S: serde::Serializer>(config: &Config, serializer: S) -> Result<S::Ok, S::Error> {
    config.saved_config().serialize(serializer)
}

fn deserialize_config<'de, D>(deserializer: D) -> Result<Config, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut config = Config::deserialize(deserializer)?;
    // The first launcher with setup was 0.7. Reading a profile never consumes an update.
    if config.tour_completed && config.tour_version.is_none() {
        config.tour_version = Some("0.7".into());
    }
    config.migrate_legacy_accent();
    config.normalize_profile_paths();
    config.normalize_game_folders();
    Ok(config)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub id: String,
    pub username: String,
    pub uuid: String,
    #[serde(rename = "type")]
    pub account_type: String,
    pub is_selected: bool,
    pub expires_at: Option<i64>,
    pub skin_url: Option<String>,
    pub skin_model: Option<String>,
    pub authlib_server: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub version_id: String,
    #[serde(default, deserialize_with = "deserialize_profile_path")]
    pub game_directory: String,
    pub created_at: String,
    pub last_played: Option<String>,
    /// The build used by the last start, including when the launcher has since updated.
    #[serde(default, deserialize_with = "crate::launch_files::PatchedLwjgl::deserialize_optional", skip_serializing_if = "Option::is_none")]
    pub last_patched_lwjgl: Option<crate::launch_files::PatchedLwjgl>,
    /// Only this build is blocked. A replacement can be tried automatically.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_patched_lwjgl_sha256: Option<String>,
    pub category: String,
    #[serde(default, deserialize_with = "deserialize_optional_profile_path")]
    pub icon_path: Option<String>,
    pub notes: String,
    pub max_memory_mb: Option<u32>,
    pub memory_mode: Option<String>,
    pub min_memory_mb: Option<u32>,
    #[serde(default, deserialize_with = "deserialize_optional_profile_path")]
    pub java_path: Option<String>,
    pub jvm_arguments: Option<String>,
    pub game_proxy_mode: Option<String>,
    pub screen_width: Option<u32>,
    pub screen_height: Option<u32>,
    pub total_play_time: u64,
    /// Seconds played per local calendar date (`YYYY-MM-DD`). The launcher keeps
    /// at most the newest 56 dates; a session crossing local midnight is split
    /// between the two dates. Records written before the ledger existed decode
    /// to an empty map, so the rings stay silent instead of inventing history.
    #[serde(default)]
    pub play_days: std::collections::BTreeMap<String, u64>,
    pub loader: String,
    pub loader_version: String,
    /// "managed" for a launcher-owned folder, "version" for a folder under
    /// `<game folder>/versions/<name>/`. Empty on records written before the
    /// version-folder model; treated as a managed instance.
    pub kind: String,
    /// The configured game folder a version-folder instance belongs to.
    #[serde(default, deserialize_with = "deserialize_profile_path")]
    pub game_folder: String,
    /// The instance has its own game directory instead of sharing the game
    /// folder root. Decided once when the record is created.
    pub isolated: bool,
    /// Removed from the visible list without touching any file.
    pub hidden: bool,
    /// The version folder (or its whole game folder) was missing at the last
    /// scan. Kept for 30 days so it reappears with its settings.
    pub folder_missing_since: Option<String>,
    /// Why the folder exists but cannot be launched right now, as a stable
    /// reason code ("baseMissing", "invalidMainClass", "loaderDamaged",
    /// "metadataInvalid"). A missing profile is `folder_missing_since`, not
    /// this: folders with worlds are never purged just because launching fails.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    /// The installed loader profile an instance was published from. Its folder
    /// stays on disk but is hidden from the library unless the user restores it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub derived_from: Option<String>,
}

impl Instance {
    /// A record created by scanning `<game folder>/versions/<name>/`.
    pub fn is_version_folder(&self) -> bool {
        self.kind == "version"
    }
}

/// A version folder's name and ID can both be reused. Match the pinned task,
/// the registration that was actually saved, and the launcher-written profile.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResourceCreation {
    pub(crate) task_id: String,
    pub(crate) instance_id: String,
    pub(crate) identity: String,
}

/// Identity of a managed directory the user confirmed for deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManagedDeletion {
    pub(crate) game_directory: String,
    pub(crate) created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Persisted {
    pub schema_version: u32,
    /// A saved "stable" is now an explicit choice, even on a pre-release build.
    pub update_channel_migrated: bool,
    /// The untouched pre-automatic memory default has been moved to automatic.
    pub memory_mode_migrated: bool,
    #[serde(serialize_with = "serialize_config", deserialize_with = "deserialize_config")]
    pub config: Config,
    pub accounts: Vec<Account>,
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub pending_credential_removals: std::collections::BTreeSet<String>,
    /// Folders of saved keys that a committed factory reset still has to delete.
    #[serde(skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub discarded_secret_folders: std::collections::BTreeSet<String>,
    pub instances: Vec<Instance>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) pending_managed_deletions: std::collections::BTreeMap<String, ManagedDeletion>,
    /// Retained registration ID to the staged profile hash, until publication is registered.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) pending_named_isolations: std::collections::BTreeMap<String, String>,
    /// Resource creation is serialized by the operation lock. Only the current
    /// registration can be ahead of its download journal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pending_resource_creation: Option<ResourceCreation>,
    /// Disabling the patch invalidates outstanding failure reports from earlier launches.
    pub patched_lwjgl_generation: u64,
    /// First subsequent start in the same directory, by instance ID.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shared_session_ends: std::collections::BTreeMap<String, chrono::DateTime<chrono::Utc>>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) session_files: std::collections::BTreeMap<String, crate::launch_files::SessionFiles>,
    /// Seconds already included in play time while a running record can be replayed.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub credited_game_seconds: std::collections::BTreeMap<String, u64>,
    /// SHA-256 of version profiles Voxelight wrote itself, keyed by the
    /// canonical path of the profile file. A matching hash means the launch
    /// path may trust the file as launcher-owned metadata.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub owned_profiles: std::collections::BTreeMap<String, String>,
    /// Profile replacements that have not yet committed their registration.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) pending_loader_switches: std::collections::BTreeMap<String, LoaderSwitchIntent>,
    /// The highest stable launcher version any update source has reported, so a
    /// source frozen on an older release is noticed (never offered).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_highest_seen: Option<String>,
    /// The highest launcher version seen on the beta update channel, tracked
    /// separately so switching back to stable never flags a stable release as stale.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_highest_seen_beta: Option<String>,
}

impl Default for Persisted {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            update_channel_migrated: true,
            memory_mode_migrated: true,
            config: Config::default(),
            accounts: Vec::new(),
            pending_credential_removals: Default::default(),
            discarded_secret_folders: Default::default(),
            instances: Vec::new(),
            patched_lwjgl_generation: 0,
            shared_session_ends: Default::default(),
            session_files: Default::default(),
            credited_game_seconds: Default::default(),
            pending_managed_deletions: Default::default(),
            pending_named_isolations: Default::default(),
            pending_resource_creation: None,
            pending_loader_switches: Default::default(),
            owned_profiles: Default::default(),
            update_highest_seen: None,
            update_highest_seen_beta: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledVersion {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub installed: bool,
    pub launchable: bool,
    pub reason: Option<String>,
    /// A stable code for `reason`, so the interface can translate it and can
    /// keep showing a folder that exists but cannot launch.
    pub reason_code: Option<String>,
    pub java_major: Option<u32>,
    #[serde(skip)]
    pub(crate) loader: String,
    #[serde(skip)]
    pub(crate) loader_version: String,
    #[serde(skip)]
    pub(crate) effective_loader: Option<(String, String, bool)>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JavaRuntime {
    pub path: String,
    pub version: String,
    pub major: u32,
    #[serde(rename = "is64bit")]
    pub is_64bit: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceProject {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub author: String,
    pub project_type: String,
    pub versions: Vec<String>,
    pub external_url: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceVersion {
    pub id: String,
    pub name: String,
    pub version_number: String,
    pub date_published: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub compatible: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceDependency {
    pub project_id: String,
    pub kind: String,
    pub name: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceProjectDetails {
    pub project: ResourceProject,
    pub versions: Vec<ResourceVersion>,
    pub dependencies: Vec<ResourceDependency>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_id: Option<String>,
    pub level: String,
    pub message: String,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressEvent {
    pub task_id: String,
    pub operation: String,
    pub stage: String,
    pub completed: usize,
    pub total: usize,
    pub bytes_completed: u64,
    pub bytes_total: u64,
    pub message: String,
    pub version_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResult {
    pub version_id: String,
    pub downloaded: usize,
    pub reused: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    pub game_id: String,
    pub pid: u32,
    pub version_id: String,
    pub game_directory: String,
}

/// A town the player chose. Without one, Windows says where this computer is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherPlace {
    pub name: String,
    pub latitude: f64,
    pub longitude: f64,
}

impl WeatherPlace {
    pub(crate) fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.chars().count() <= 80
            && on_earth(self.latitude, self.longitude)
    }
}

pub(crate) fn on_earth(latitude: f64, longitude: f64) -> bool {
    (-90. ..=90.).contains(&latitude) && (-180. ..=180.).contains(&longitude)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoaderSwitchIntent {
    pub(crate) profile: String,
    pub(crate) original: String,
    pub(crate) replacement: String,
    pub(crate) loader: String,
    pub(crate) loader_version: String,
    pub(crate) derived_from: Option<String>,
}

pub(crate) fn matches_version_folder(record: &Instance, folder: &str, version: &str) -> bool {
    record.is_version_folder()
        && crate::models::same_game_folder_path(&record.game_folder, folder)
        && same_version_folder(Path::new(folder), &record.version_id, version)
}

/// An old spelling is valid only if both names still resolve to one directory.
pub(crate) fn same_version_folder(root: &Path, id: &str, version: &str) -> bool {
    if id == version {
        return true;
    }
    if !cfg!(windows) {
        return false;
    }
    let same_name = if id.is_ascii() && version.is_ascii() {
        id.eq_ignore_ascii_case(version)
    } else {
        id.chars().flat_map(char::to_uppercase).eq(version.chars().flat_map(char::to_uppercase))
    };
    if !same_name {
        return false;
    }
    // Case-sensitive directories can contain both spellings.
    let identity = |name: &str| {
        safe_join(root, &format!("versions/{name}"))
            .ok()?
            .canonicalize()
            .ok()
    };
    identity(version).is_some_and(|path| identity(id) == Some(path))
}

#[cfg(test)]
mod tests;
