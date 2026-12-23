use serde::{Deserialize, Serialize};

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
    pub weather_place: Option<crate::weather::WeatherPlace>,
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
    pub assistant: Option<crate::assistant::profiles::AssistantConfigV2>,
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
        for (folder, gone) in self.game_folders.iter_mut().zip(crate::instances::game_folders_disconnected(&paths)) {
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
    let canonical = |path: &str| {
        crate::processes::canonical_existing_ancestor(std::path::Path::new(path.trim()))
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
    #[serde(default, deserialize_with = "crate::processes::PatchedLwjgl::deserialize_optional", skip_serializing_if = "Option::is_none")]
    pub last_patched_lwjgl: Option<crate::processes::PatchedLwjgl>,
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
    /// Disabling the patch invalidates outstanding failure reports from earlier launches.
    pub patched_lwjgl_generation: u64,
    /// First subsequent start in the same directory, by instance ID.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub shared_session_ends: std::collections::BTreeMap<String, chrono::DateTime<chrono::Utc>>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub(crate) session_files: std::collections::BTreeMap<String, crate::processes::SessionFiles>,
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
    pub(crate) pending_loader_switches: std::collections::BTreeMap<String, crate::instances::LoaderSwitchIntent>,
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
            pending_loader_switches: Default::default(),
            owned_profiles: Default::default(),
            update_highest_seen: None,
            update_highest_seen_beta: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_defaults_to_system_for_new_and_missing_preferences() {
        assert_eq!(Config::default().theme, "system");
        let missing: Config = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(missing.theme, "system");
    }

    #[test]
    fn theme_deserialization_preserves_explicit_light_and_dark_preferences() {
        for theme in ["light", "dark"] {
            let config: Config =
                serde_json::from_value(serde_json::json!({ "theme": theme })).unwrap();
            assert_eq!(config.theme, theme);
        }
    }

    #[test]
    fn default_skin_is_steve_and_old_configs_remain_compatible() {
        let config = Config::default();
        assert_eq!(config.default_skin, "steve");
        assert_eq!(
            serde_json::to_value(&config).unwrap()["defaultSkin"],
            "steve"
        );

        let mut old_config = serde_json::to_value(&config).unwrap();
        old_config.as_object_mut().unwrap().remove("defaultSkin");
        let decoded: Config = serde_json::from_value(old_config).unwrap();
        assert_eq!(decoded.default_skin, "steve");
    }

    #[test]
    fn patched_lwjgl_is_enabled_and_undisclosed_on_new_and_older_profiles() {
        let older: Persisted = serde_json::from_value(serde_json::json!({"config": {}})).unwrap();
        for profile in [Persisted::default(), older] {
            let saved = serde_json::to_value(profile).unwrap();
            assert_eq!(saved["config"]["usePatchedLwjgl"], true);
            assert_eq!(saved["config"]["patchedLwjglNoticeShown"], false);
        }
    }

    #[test]
    fn u1_the_first_run_tour_is_remembered_and_older_profiles_have_not_seen_it() {
        let mut config = Config::default();
        assert!(!config.tour_completed);
        let mut old_config = serde_json::to_value(&config).unwrap();
        old_config.as_object_mut().unwrap().remove("tourCompleted");
        assert!(!serde_json::from_value::<Config>(old_config).unwrap().tour_completed);
        config.tour_completed = true;
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["tourCompleted"], true);
        assert!(serde_json::from_value::<Config>(saved).unwrap().tour_completed);
    }

    #[test]
    fn aurora_only_migrates_completed_legacy_tours() {
        for (config, seen) in [
            (serde_json::json!({}), None),
            (serde_json::json!({ "tourCompleted": false }), None),
            (serde_json::json!({ "tourCompleted": true }), Some("0.7")),
            (serde_json::json!({ "tourCompleted": true, "tourVersion": "0.8" }), Some("0.8")),
        ] {
            let state: Persisted = serde_json::from_value(serde_json::json!({ "config": config })).unwrap();
            assert_eq!(state.config.tour_version.as_deref(), seen);
            let saved = serde_json::to_value(&state).unwrap();
            assert_eq!(saved["config"]["tourVersion"].as_str(), seen);
        }
    }

    #[test]
    fn visual_preferences_have_consistent_defaults() {
        let config = Config::default();
        assert_eq!(config.theme, "system");
        assert_eq!(config.effects, "full");
        assert_eq!(config.accent_source, "system");
        assert_eq!(config.accent_color, DEFAULT_ACCENT_COLOR);
        assert_eq!(config.accent_color, "#0078d4");
        assert_eq!(config.language, "system");
        assert_eq!(config.proxy_mode, "system");
        assert_eq!(config.game_proxy_mode, "system");
        assert!(!config.sound_enabled);
        assert!(config.notifications_enabled);
    }

    #[test]
    fn old_brand_accent_migrates_for_system_source_on_load() {
        let persisted: Persisted = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "config": {
                "accentSource": "system",
                "accentColor": "#b4f17a"
            }
        }))
        .unwrap();
        assert_eq!(persisted.config.accent_source, "system");
        assert_eq!(persisted.config.accent_color, DEFAULT_ACCENT_COLOR);

        // Older files had no source at all; the default source is system, so
        // the old brand green is still only a picker starting value.
        let legacy: Persisted = serde_json::from_value(serde_json::json!({
            "config": { "accentColor": "#B4F17A" }
        }))
        .unwrap();
        assert_eq!(legacy.config.accent_source, "system");
        assert_eq!(legacy.config.accent_color, DEFAULT_ACCENT_COLOR);
    }

    #[test]
    fn the_retired_voxelight_source_follows_the_system_accent() {        let persisted: Persisted = serde_json::from_value(serde_json::json!({
            "config": {
                "accentSource": "voxelight",
                "accentColor": "#b4f17a"
            }
        }))
        .unwrap();
        assert_eq!(persisted.config.accent_source, "system");
        assert_eq!(persisted.config.accent_color, DEFAULT_ACCENT_COLOR);
    }

    #[test]
    fn a_users_saved_custom_green_is_preserved() {
        let persisted: Persisted = serde_json::from_value(serde_json::json!({
            "config": {
                "accentSource": "custom",
                "accentColor": "#b4f17a"
            }
        }))
        .unwrap();
        assert_eq!(persisted.config.accent_source, "custom");
        assert_eq!(persisted.config.accent_color, "#b4f17a");

        let mut config = Config {
            accent_source: "custom".into(),
            accent_color: "#b4f17a".into(),
            ..Default::default()
        };
        config.migrate_legacy_accent();
        assert_eq!(config.accent_color, "#b4f17a");
    }

    #[test]
    fn a_non_brand_system_picker_start_is_not_rewritten() {
        let persisted: Persisted = serde_json::from_value(serde_json::json!({
            "config": {
                "accentSource": "system",
                "accentColor": "#123456"
            }
        }))
        .unwrap();
        assert_eq!(persisted.config.accent_color, "#123456");
    }

    #[test]
    fn ambient_and_background_preferences_default_and_round_trip_via_camelcase() {
        let config = Config::default();
        assert!(config.ambient_light_enabled);
        assert_eq!(config.ambient_light_intensity, 60);
        assert_eq!(config.background_blur, 8);
        assert_eq!(config.background_dim, 35);
        assert!(!config.background_drift);
        assert!(config.background_world);

        let empty: Config = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.ambient_light_enabled);
        assert_eq!(empty.ambient_light_intensity, 60);
        assert_eq!(empty.background_blur, 8);
        assert_eq!(empty.background_dim, 35);
        assert!(!empty.background_drift);
        assert!(empty.background_world);

        let mut old_json = serde_json::to_value(&config).unwrap();
        let obj = old_json.as_object_mut().unwrap();
        for key in [
            "ambientLightEnabled",
            "ambientLightIntensity",
            "backgroundBlur",
            "backgroundDim",
            "backgroundDrift",
            "backgroundWorld",
        ] {
            obj.remove(key);
        }
        let legacy: Config = serde_json::from_value(old_json).unwrap();
        assert!(legacy.ambient_light_enabled);
        assert_eq!(legacy.ambient_light_intensity, 60);
        assert_eq!(legacy.background_blur, 8);
        assert_eq!(legacy.background_dim, 35);
        assert!(!legacy.background_drift);
        assert!(legacy.background_world);

        let custom: Config = serde_json::from_value(serde_json::json!({
            "ambientLightEnabled": false,
            "ambientLightIntensity": 85,
            "backgroundBlur": 16,
            "backgroundDim": 50,
            "backgroundDrift": true,
            "backgroundWorld": false,
        }))
        .unwrap();
        assert!(!custom.ambient_light_enabled);
        assert_eq!(custom.ambient_light_intensity, 85);
        assert_eq!(custom.background_blur, 16);
        assert_eq!(custom.background_dim, 50);
        assert!(custom.background_drift);
        assert!(!custom.background_world);

        let serialized = serde_json::to_value(&custom).unwrap();
        assert_eq!(serialized["ambientLightEnabled"], false);
        assert_eq!(serialized["ambientLightIntensity"], 85);
        assert_eq!(serialized["backgroundBlur"], 16);
        assert_eq!(serialized["backgroundDim"], 50);
        assert_eq!(serialized["backgroundDrift"], true);
        assert_eq!(serialized["backgroundWorld"], false);
    }

    #[test]
    fn a_legacy_single_game_directory_becomes_the_active_folder() {
        let persisted: Persisted = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "config": { "gameDirectory": "D:/Legacy/.minecraft", "maxMemoryMb": 2048 }
        }))
        .unwrap();
        assert_eq!(persisted.config.game_directory, "D:/Legacy/.minecraft");
        assert_eq!(persisted.config.game_folders.len(), 1);
        assert_eq!(persisted.config.game_folders[0].path, "D:/Legacy/.minecraft");
        assert!(persisted.config.game_folders[0].active);
        assert_eq!(persisted.config.max_memory_mb, 2048, "nothing else is lost");
    }

    #[test]
    fn an_instance_written_before_the_play_ledger_decodes_with_an_empty_map() {
        let mut old = serde_json::to_value(Instance::default()).unwrap();
        old.as_object_mut().unwrap().remove("playDays");
        let decoded: Instance = serde_json::from_value(old).unwrap();
        assert!(decoded.play_days.is_empty());

        let saved = serde_json::to_value(&decoded).unwrap();
        assert_eq!(saved["playDays"], serde_json::json!({}));

        let with_history: Instance = serde_json::from_value(serde_json::json!({
            "playDays": { "2026-06-15": 3600, "2026-06-16": 1800 }
        }))
        .unwrap();
        assert_eq!(with_history.play_days.get("2026-06-15"), Some(&3600));
        assert_eq!(with_history.play_days.get("2026-06-16"), Some(&1800));
    }

    #[test]
    fn several_game_folders_keep_exactly_one_active_mirroring_game_directory() {
        let mut config = Config {
            game_directory: "C:/A".into(),
            game_folders: vec![
                GameFolder { path: "C:/A".into(), label: "Vanilla".into(), active: false, ..Default::default() },
                GameFolder { path: "D:/B".into(), label: "PCL".into(), active: true, ..Default::default() },
                GameFolder { path: "D:/B".into(), label: "duplicate".into(), active: false, ..Default::default() },
            ],
            ..Default::default()
        };
        assert!(config.normalize_game_folders());
        assert_eq!(config.game_directory, "C:/A");
        assert_eq!(config.game_folders.len(), 2);
        assert!(config.game_folders[0].active);
        assert!(!config.game_folders[1].active);
        assert_eq!(config.game_folder_roots(), vec!["C:/A", "D:/B"]);
        config.game_directory = "D:/B".into();
        assert!(config.normalize_game_folders());
        assert!(config.game_folders[1].active);
        assert_eq!(config.game_folder_label("D:/B"), "PCL");
        // An unknown path joins the list instead of replacing it.
        config.game_directory = "E:/HMCL".into();
        assert!(config.normalize_game_folders());
        assert_eq!(config.game_folders.len(), 3);
        assert_eq!(config.game_folders[2].path, "E:/HMCL");
        assert!(config.game_folders[2].active);
    }

    #[cfg(windows)]
    #[test]
    fn old_verbatim_profile_paths_are_cleaned_when_deserialized() {
        let persisted: Persisted = serde_json::from_value(serde_json::json!({
            "config": {
                "gameDirectory": r"\\?\C:\Games",
                "gameFolders": [{ "path": r"\\?\C:\Games", "label": "", "active": true }],
                "javaPath": r"\\?\C:\Program Files\Java\bin\javaw.exe",
                "customBackground": r"\\?\C:\Users\Test\background.png"
            },
            "instances": [{
                "id": "old", "name": "Old", "versionId": "1.21.1",
                "gameDirectory": r"\\?\C:\Games\versions\old",
                "gameFolder": r"\\?\C:\Games",
                "javaPath": r"\\?\C:\Program Files\Java\bin\javaw.exe",
                "iconPath": r"\\?\C:\Games\versions\old\icon.png"
            }]
        }))
        .unwrap();
        assert_eq!(persisted.config.game_directory, r"C:\Games");
        assert_eq!(persisted.config.game_folders[0].path, r"C:\Games");
        assert_eq!(persisted.config.java_path, r"C:\Program Files\Java\bin\javaw.exe");
        assert_eq!(
            persisted.config.custom_background.as_deref(),
            Some(r"C:\Users\Test\background.png")
        );
        let instance = &persisted.instances[0];
        assert_eq!(instance.game_directory, r"C:\Games\versions\old");
        assert_eq!(instance.game_folder, r"C:\Games");
        assert_eq!(instance.java_path.as_deref(), Some(r"C:\Program Files\Java\bin\javaw.exe"));
        assert_eq!(instance.icon_path.as_deref(), Some(r"C:\Games\versions\old\icon.png"));

        let kept = r"\\?\C:\Games\versions\Pack.";
        let decoded: Persisted = serde_json::from_value(serde_json::json!({
            "config": { "javaPath": kept },
            "instances": [{ "javaPath": kept }]
        }))
        .unwrap();
        assert_eq!(decoded.config.java_path, kept);
        assert_eq!(decoded.instances[0].java_path.as_deref(), Some(kept));
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_and_plain_spellings_describe_the_same_path() {
        let plain = r"C:\Program Files\Java\bin\javaw.exe";
        let verbatim = r"\\?\C:\Program Files\Java\bin\javaw.exe";
        assert!(same_game_folder_path(verbatim, plain));
        assert!(same_game_folder_path(plain, verbatim));
        assert!(!same_game_folder_path(r"\\?\C:\Java\bin\javaw.exe", r"C:\Java\bin\java.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn missing_leaf_uses_the_canonical_existing_parent() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let existing = base.join("Existing");
        std::fs::create_dir_all(&existing).unwrap();
        let left = existing.join("New").to_string_lossy().into_owned();
        let other_parent_case = base.join("eXiStInG").join("New").to_string_lossy().into_owned();
        let other_leaf = existing.join("Other").to_string_lossy().into_owned();
        let other_leaf_case = existing.join("new").to_string_lossy().into_owned();
        assert!(
            same_game_folder_path(&left, &other_parent_case),
            "an existing parent's case difference must not create a second folder"
        );
        assert!(same_game_folder_path(&other_parent_case, &left));
        assert!(!same_game_folder_path(&left, &other_leaf));
        assert!(!same_game_folder_path(&left, &other_leaf_case));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn case_different_missing_folders_are_distinct() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let left = base.join("FutureGame");
        let right = base.join("futuregame");
        let left = left.to_string_lossy().into_owned();
        let right = right.to_string_lossy().into_owned();
        assert!(!same_game_folder_path(&left, &right), "a case-only spelling does not prove one folder");
        assert!(!same_game_folder_path(&right, &left));
        assert!(same_game_folder_path(&left, &left));
        assert!(same_game_folder_path(&left, &left.replace('\\', "/")));
    }
}
