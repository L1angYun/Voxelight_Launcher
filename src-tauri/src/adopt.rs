//! Bringing instances over from other launchers.
//!
//! Two shapes are supported:
//! - a normal `.minecraft` folder is used in place (the game-folder list);
//! - an instance kept in another launcher's own layout is copied into a new
//!   `versions/<name>/` folder of the active game folder.
//!
//! Everything here reads the source launcher's tree only. Scanning is bounded
//! to known locations and a deadline, and a copy never follows a link out of
//! the source instance and refuses a source inside the launcher's data folder.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use crate::{
    errors::{AppError, AppResult},
    instances::{self, checked_absolute, StagingDirectory},
    models::{Config, Instance},
    path_grants::{PathGrants, PathUse},
    storage::{retry_transient_io, safe_join},
};

const MIB: u64 = 1024 * 1024;
/// A scan may not spend longer than this on any one request.
pub(crate) const SCAN_TIME_LIMIT: Duration = Duration::from_secs(3);
/// Inspect/import classification is bounded too; every file it reads is small.
const INSPECT_TIME_LIMIT: Duration = Duration::from_secs(2);
const MAX_SCAN_ENTRIES: usize = 500;
const MAX_SUGGESTIONS: usize = 80;
const MAX_CONFIG_BYTES: u64 = 2 * MIB;
/// The launcher manifests are small, except for CurseForge's
/// `minecraftinstance.json` and legacy Modrinth `profile.json`, which embed a
/// record for every installed project. Only the top-level fields are
/// deserialized, but the file itself is still bounded so a corrupt file cannot
/// grow the read without limit.
const MAX_PROFILE_BYTES: u64 = 1 * MIB;
const MAX_MANIFEST_BYTES: u64 = 64 * MIB;
const MAX_INSTANCE_CFG_BYTES: u64 = 64 * 1024;
const MAX_HMCL_DIRECTORIES: usize = 32;
const MAX_IMPORT_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_IMPORT_FILES: usize = 100_000;
const MAX_IMPORT_DEPTH: usize = 64;
/// Left free on the game folder's drive, so an import never fills it.
const IMPORT_SPACE_RESERVE: u64 = 64 * MIB;
/// Files copied from another launcher's instance. Anything else (logs,
/// screenshots, launcher configuration) stays in the source launcher.
const COPY_DIRECTORIES: [&str; 5] = ["mods", "config", "resourcepacks", "shaderpacks", "saves"];
const COPY_FILES: [&str; 2] = ["options.txt", "servers.dat"];

/// The launcher-specific state of suggestions the user dismissed. It lives in
/// Voxelight's own data folder, never in the source launcher's tree.
pub(crate) const SOURCE_STATE_FILE: &str = "launcher-sources.json";
const MAX_DISMISSED: usize = 1000;
static DISMISS_LOCK: Mutex<()> = Mutex::new(());

/// Coded failures. `errors.rs` turns each one into a translated message.
pub(crate) const SOURCE_NOT_FOUND: &str = "launcherSource.notFound";
pub(crate) const SOURCE_UNSUPPORTED: &str = "launcherSource.unsupported";
pub(crate) const SOURCE_INSIDE_DATA: &str = "launcherSource.insideData";
pub(crate) const SOURCE_OVERLAPS_GAME_FOLDER: &str = "launcherSource.overlapsGameFolder";
pub(crate) const SOURCE_REQUIRES_VERSION: &str = "launcherSource.requiresVersion";
pub(crate) const SOURCE_REQUIRES_LOADER_VERSION: &str = "launcherSource.requiresLoader";
pub(crate) const SOURCE_CHANGED: &str = "launcherSource.changed";
pub(crate) const SOURCE_LINKS: &str = "launcherSource.links";
pub(crate) const SOURCE_NOT_INSTANCE: &str = "launcherSource.notAnInstance";
pub(crate) const SOURCE_TOO_MANY: &str = "launcherSource.tooMany";
pub(crate) const SOURCE_NO_SPACE_PREFIX: &str = "launcherSource.noSpace:";
pub(crate) const SOURCE_TOO_LARGE_PREFIX: &str = "launcherSource.tooLarge:";
pub(crate) const SOURCE_INVALID_PROFILE_PREFIX: &str = "launcherSource.invalidProfile:";
pub(crate) const SOURCE_UNAVAILABLE_PREFIX: &str = "launcherSource.unavailable:";
pub(crate) const SOURCE_DISMISS_FAILED_PREFIX: &str = "launcherSource.dismissFailed:";
pub(crate) const SOURCE_KEPT_STAGE_PREFIX: &str = "无法提交导入的实例，完整暂存目录保留在";
pub(crate) const SOURCE_KEPT_FILES_PREFIX: &str = "实例文件已完整保留在";
pub(crate) const SOURCE_KEPT_SEPARATOR: &str = "：";

/// Known places on this PC. The command layer reads the environment once;
/// tests always pass a fixture, so no test depends on the real `%APPDATA%`.
#[derive(Clone, Debug, Default)]
pub(crate) struct KnownLocations {
    pub(crate) appdata: Option<PathBuf>,
    pub(crate) userprofile: Option<PathBuf>,
}

impl KnownLocations {
    pub(crate) fn from_environment() -> Self {
        Self {
            appdata: std::env::var_os("APPDATA").map(PathBuf::from),
            userprofile: std::env::var_os("USERPROFILE").map(PathBuf::from),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LauncherSourceKind {
    /// A normal `.minecraft` folder, used in place.
    GameFolder,
    Prism,
    MultiMc,
    Modrinth,
    Curseforge,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherSource {
    /// The selected game, instance or instance data folder, used again on import.
    pub path: String,
    pub kind: LauncherSourceKind,
    pub label: String,
    /// Where the game data lives inside the instance (`mods`, `config`, ...).
    pub game_data_path: String,
    pub game_version: Option<String>,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    /// Version folders with a JSON profile for a game folder; 0 otherwise.
    pub version_count: usize,
    /// True only for a game folder with no entries at all. Lets the dialog tell
    /// an empty new folder apart from an instance data folder that was picked
    /// by mistake.
    pub empty: bool,
    /// The dialog must ask for the Minecraft version/loader (Modrinth App keeps
    /// it in SQLite, which this launcher deliberately does not open).
    pub requires_version: bool,
    pub importable: bool,
    /// Stable warning codes, translated by the interface.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherSuggestion {
    pub source: LauncherSource,
    /// Stable origin code: official, tlauncher, hmcl, hmclConfig, prism,
    /// modrinth, curseforge.
    pub origin: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherImportResult {
    pub instance: Instance,
    pub copied_files: usize,
    pub copied_bytes: u64,
    pub warnings: Vec<String>,
}

fn source_error(code: &str, detail: impl std::fmt::Display) -> String {
    format!("{code}{detail}")
}

fn invalid_profile(detail: impl std::fmt::Display) -> String {
    source_error(SOURCE_INVALID_PROFILE_PREFIX, detail)
}

fn unavailable(detail: impl std::fmt::Display) -> String {
    source_error(SOURCE_UNAVAILABLE_PREFIX, detail)
}

fn unavailable_at(path: &Path, error: impl std::fmt::Display) -> String {
    unavailable(format!("{}：{error}", path.display()))
}

fn source_metadata(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match retry_transient_io(|| fs::symlink_metadata(path)) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(unavailable_at(path, error)),
    }
}

/// `checked_absolute` also refuses junctions in ancestors. A source the user
/// explicitly picked may live behind one, so resolve the root first exactly as
/// configured game folders are resolved, then only inspect its children.
fn resolve_root(path: &Path) -> Result<PathBuf, String> {
    let root = crate::processes::configured_game_root(path).map_err(|_| SOURCE_NOT_FOUND.to_owned())?;
    if !root.is_dir() {
        return Err(SOURCE_NOT_FOUND.into());
    }
    Ok(root)
}

fn is_link_like(metadata: &fs::Metadata) -> bool {
    let mut link = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        link |= metadata.file_attributes() & 0x400 != 0;
    }
    link
}

/// The opened handle, not just the path, must be an ordinary file. On Windows
/// the handle keeps reparse points (`OPEN_REPARSE_POINT`), so this is what
/// catches a junction swapped in after the path precheck.
fn opened_handle_is_regular(metadata: &fs::Metadata) -> Result<(), String> {
    if is_link_like(metadata) {
        return Err(SOURCE_LINKS.into());
    }
    if !metadata.is_file() {
        return Err(unavailable("not a file"));
    }
    Ok(())
}

/// The metadata of the opened handle. The test-only override lets a test feed
/// link metadata through the handle check on Unix, where the path precheck
/// would otherwise reject the fixture before a handle exists.
fn opened_handle_metadata(file: &fs::File) -> Result<fs::Metadata, String> {
    #[cfg(test)]
    if let Some(path) = OPENED_HANDLE_PATH.with(|slot| slot.borrow_mut().take()) {
        return fs::symlink_metadata(path).map_err(unavailable);
    }
    file.metadata().map_err(unavailable)
}

#[cfg(test)]
thread_local! {
    static OPENED_HANDLE_PATH: std::cell::RefCell<Option<PathBuf>> = std::cell::RefCell::new(None);
}

/// Open a source file with reparse points kept in the handle. A local process
/// cannot swap the opened file for a link between the check and the read: the
/// handle itself is checked, and every later read uses that same handle.
fn open_regular(path: &Path) -> Result<fs::File, String> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // OPEN_REPARSE_POINT opens the link itself. BACKUP_SEMANTICS also
        // lets us inspect the handle when the link is a directory junction.
        options.custom_flags(0x0020_0000 | 0x0200_0000);
    }
    #[cfg(not(windows))]
    if is_link_like(&fs::symlink_metadata(path).map_err(unavailable)?) {
        return Err(SOURCE_LINKS.into());
    }
    let file = retry_transient_io(|| options.open(path)).map_err(|error| unavailable_at(path, error))?;
    opened_handle_is_regular(&opened_handle_metadata(&file)?)?;
    Ok(file)
}

fn sha256_reader(reader: &mut impl Read) -> Result<String, String> {
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 128 * 1024];
    loop {
        let count = reader.read(&mut buffer).map_err(unavailable)?;
        if count == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buffer[..count]);
    }
}

fn path_parts(path: &Path) -> Vec<String> {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect()
}

/// Lexical containment over already resolved absolute paths; Windows compares
/// path components without case.
fn path_within(child: &Path, parent: &Path) -> bool {
    let (child, parent) = (path_parts(child), path_parts(parent));
    !parent.is_empty() && child.len() >= parent.len() && child[..parent.len()] == parent[..]
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let metadata = fs::symlink_metadata(path).map_err(unavailable)?;
    if is_link_like(&metadata) {
        return Err(SOURCE_LINKS.into());
    }
    if !metadata.is_file() {
        return Err(unavailable("not a file"));
    }
    if metadata.len() > limit {
        return Err(unavailable("file too large"));
    }
    let mut bytes = Vec::new();
    open_regular(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(unavailable)?;
    Ok(bytes)
}

fn read_json(path: &Path, limit: u64) -> Result<Value, String> {
    serde_json::from_slice(&read_limited(path, limit)?).map_err(invalid_profile)
}

/// Read only the declared top-level fields. Unknown members (CurseForge's
/// `installedAddons`, Modrinth's embedded project records) are streamed past
/// instead of being kept in memory, so a many-hundred-mod instance stays small.
fn read_json_selected<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<T, String> {
    let metadata = fs::symlink_metadata(path).map_err(unavailable)?;
    if is_link_like(&metadata) {
        return Err(SOURCE_LINKS.into());
    }
    if !metadata.is_file() {
        return Err(unavailable("not a file"));
    }
    if metadata.len() > limit {
        return Err(unavailable("file too large"));
    }
    let file = open_regular(path)?;
    serde_json::from_reader(BufReader::new(file.take(limit + 1))).map_err(invalid_profile)
}

fn read_json_if_small(path: &Path, limit: u64) -> Option<Value> {
    read_limited(path, limit)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

fn folder_label(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| root.display().to_string())
}

/// A version folder holds a profile when its own JSON is there, or when any
/// small JSON object inside it carries an id. Reads are bounded.
fn version_folder_has_profile(folder: &Path) -> bool {
    let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if folder.join(format!("{name}.json")).is_file() {
        return read_json_if_small(&folder.join(format!("{name}.json")), MAX_PROFILE_BYTES)
            .is_some_and(|value| value.is_object());
    }
    let Ok(entries) = fs::read_dir(folder) else {
        return false;
    };
    let mut inspected = 0;
    for entry in entries.flatten().take(16) {
        inspected += 1;
        if inspected > 8 {
            break;
        }
        let path = entry.path();
        if !path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        if let Some(value) = read_json_if_small(&path, MAX_PROFILE_BYTES) {
            if value
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| !id.trim().is_empty())
            {
                return true;
            }
        }
    }
    false
}

fn count_version_folders(root: &Path, deadline: Instant) -> usize {
    let versions = root.join("versions");
    if Instant::now() > deadline
        || !fs::symlink_metadata(&versions).is_ok_and(|meta| meta.is_dir() && !is_link_like(&meta))
    {
        return 0;
    }
    let Ok(entries) = fs::read_dir(&versions) else {
        return 0;
    };
    let mut count = 0;
    for entry in entries.flatten().take(MAX_SCAN_ENTRIES) {
        if Instant::now() > deadline {
            break;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if is_link_like(&metadata) || !metadata.is_dir() {
            continue;
        }
        if version_folder_has_profile(&entry.path()) {
            count += 1;
        }
    }
    count
}

fn suggestion_key(path: &Path) -> String {
    crate::storage::display_profile_path(path)
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn child_directories(parent: &Path, deadline: Instant) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for entry in entries.flatten().take(MAX_SCAN_ENTRIES) {
        if Instant::now() > deadline {
            break;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if is_link_like(&metadata) || !metadata.is_dir() {
            continue;
        }
        children.push(entry.path());
    }
    children
}

/// A path the automatic scan may touch. UNC shares, device names and mapped
/// network drives are refused: probing an offline share at startup can block
/// the whole scan and would authenticate against whatever host the config
/// names. A network folder can still be chosen through the native picker.
pub(crate) fn is_scannable_local_path(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let drive = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return false,
        };
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root_path: *const u16) -> u32;
        }
        const DRIVE_REMOTE: u32 = 4;
        let root = [drive as u16, ':' as u16, '\\' as u16, 0];
        // Keep local fixed/removable drives; only a network mapping is refused.
        return unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_REMOTE;
    }
    #[cfg(not(windows))]
    {
        true
    }
}

fn absolute_string(value: &str) -> Option<PathBuf> {
    let path = PathBuf::from(value.trim());
    (path.is_absolute() && is_scannable_local_path(&path)).then_some(path)
}

fn collect_hmcl_directories(value: &Value, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 || out.len() >= MAX_HMCL_DIRECTORIES * 4 {
        return;
    }
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if out.len() >= MAX_HMCL_DIRECTORIES * 4 {
                    return;
                }
                match key.to_ascii_lowercase().as_str() {
                    "gamedir" | "gamedirectory" => {
                        if let Some(path) = child.as_str().and_then(absolute_string) {
                            out.push(path);
                        }
                    }
                    "gamedirectories" | "directories" => {
                        let Some(items) = child.as_array() else { continue };
                        for item in items {
                            if let Some(path) = item.as_str().and_then(absolute_string) {
                                out.push(path);
                                continue;
                            }
                            if let Value::Object(entry) = item {
                                for name in ["path", "gameDir", "gameDirectory", "directory"] {
                                    if let Some(path) = entry.get(name).and_then(Value::as_str).and_then(absolute_string) {
                                        out.push(path);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    _ => collect_hmcl_directories(child, out, depth + 1),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_hmcl_directories(item, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// Game folders named by HMCL's own configuration, read only.
fn hmcl_config_game_dirs(appdata: &Path, deadline: Instant) -> Vec<PathBuf> {
    const FILES: [&str; 7] = [
        ".hmcl/hmcl.json",
        ".hmcl/.hmcl.json",
        ".hmcl/config.json",
        ".hmcl/settings.json",
        ".hmcl/config/game-directories.json",
        ".hmcl/config/user-game-directories.json",
        "hmcl.json",
    ];
    let mut out = Vec::new();
    for relative in FILES {
        if Instant::now() > deadline {
            break;
        }
        let Some(value) = read_json_if_small(&appdata.join(relative), MAX_CONFIG_BYTES) else {
            continue;
        };
        collect_hmcl_directories(&value, &mut out, 0);
        if out.len() >= MAX_HMCL_DIRECTORIES * 4 {
            break;
        }
    }
    let mut seen = HashSet::new();
    out.retain(|path| seen.insert(suggestion_key(path)));
    out.truncate(MAX_HMCL_DIRECTORIES);
    out
}

/// A PCL or HMCL installation folder: the user picked the folder holding the
/// executable, and `.minecraft` sits next to it.
fn launcher_installation_marker(root: &Path) -> bool {
    if root.join(".hmcl").is_dir() || root.join("hmcl.json").is_file() {
        return true;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return false;
    };
    for entry in entries.flatten().take(MAX_SCAN_ENTRIES) {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let executable = name.ends_with(".exe") || name.ends_with(".jar");
        if !executable {
            continue;
        }
        if name.starts_with("hmcl")
            || name.starts_with("pcl")
            || name.starts_with("plain craft launcher")
        {
            return true;
        }
    }
    false
}

fn suggestion(
    source: LauncherSource,
    origin: &str,
) -> LauncherSuggestion {
    LauncherSuggestion { source, origin: origin.into() }
}

/// Read-only, bounded scan of the known places. `deadline` is checked between
/// every candidate and inside directory listings; tests pass an expired one to
/// prove the bound. Nothing is written and no drive outside these paths is
/// walked.
pub(crate) fn scan_launcher_sources(
    config: &Config,
    known: &KnownLocations,
    dismissed: &BTreeSet<String>,
    deadline: Instant,
) -> Vec<LauncherSuggestion> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let configured = config.game_folder_roots();
    let resolved_configured: Vec<PathBuf> = configured
        .iter()
        .take_while(|_| Instant::now() <= deadline)
        .filter(|root| is_scannable_local_path(Path::new(root)))
        .filter_map(|root| crate::processes::configured_game_root(Path::new(root)).ok())
        .collect();
    let already_listed = |path: &Path| {
        let display = crate::storage::display_profile_path(path);
        configured
            .iter()
            .any(|root| crate::models::same_game_folder_path(root, &display))
    };
    let mut game_candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    let mut instance_candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    if let Some(appdata) = &known.appdata {
        game_candidates.push((appdata.join(".minecraft"), "official"));
        game_candidates.push((appdata.join(".tlauncher/legacy/Minecraft/game"), "tlauncher"));
        game_candidates.push((appdata.join(".tlauncher"), "tlauncher"));
        game_candidates.push((appdata.join(".hmcl/.minecraft"), "hmcl"));
        game_candidates.push((appdata.join(".hmcl"), "hmcl"));
        for path in hmcl_config_game_dirs(appdata, deadline) {
            game_candidates.push((path, "hmclConfig"));
        }
        for child in child_directories(&appdata.join("PrismLauncher/instances"), deadline) {
            instance_candidates.push((child, "prism"));
        }
        for child in child_directories(&appdata.join("ModrinthApp/profiles"), deadline) {
            instance_candidates.push((child, "modrinth"));
        }
        for child in child_directories(&appdata.join("com.modrinth.theseus/profiles"), deadline) {
            instance_candidates.push((child, "modrinth"));
        }
    }
    if let Some(profile) = &known.userprofile {
        for child in child_directories(&profile.join("curseforge/minecraft/Instances"), deadline) {
            instance_candidates.push((child, "curseforge"));
        }
    }

    for (candidate, origin) in game_candidates {
        if Instant::now() > deadline || out.len() >= MAX_SUGGESTIONS {
            break;
        }
        let Ok(root) = crate::processes::configured_game_root(&candidate) else {
            continue;
        };
        if already_listed(&root) || is_foreign_instance_tree(&root) {
            continue;
        }
        let key = suggestion_key(&root);
        if dismissed.contains(&key) {
            continue;
        }
        let version_count = count_version_folders(&root, deadline);
        if version_count == 0 {
            continue;
        }
        if !seen.insert(key) {
            continue;
        }
        let display = crate::storage::display_profile_path(&root);
        out.push(suggestion(
            LauncherSource {
                path: display.clone(),
                kind: LauncherSourceKind::GameFolder,
                label: folder_label(&root),
                game_data_path: display,
                game_version: None,
                loader: None,
                loader_version: None,
                version_count,
                empty: false,
                requires_version: false,
                importable: false,
                warnings: Vec::new(),
            },
            origin,
        ));
    }

    for (candidate, origin) in instance_candidates {
        if Instant::now() > deadline || out.len() >= MAX_SUGGESTIONS {
            break;
        }
        let Ok(root) = crate::processes::configured_game_root(&candidate) else {
            continue;
        };
        if resolved_configured.iter().any(|configured| {
            path_within(&root, configured) || path_within(configured, &root)
        }) {
            continue;
        }
        let key = suggestion_key(&root);
        if dismissed.contains(&key) {
            continue;
        }
        let Ok(source) = classify_resolved(&root, deadline) else {
            // One unreadable or unsupported instance must not hide the rest.
            continue;
        };
        if source.kind == LauncherSourceKind::GameFolder || !source.importable {
            continue;
        }
        if !seen.insert(key) {
            continue;
        }
        out.push(suggestion(source, origin));
    }
    out
}

fn prism_data_root(root: &Path) -> Result<PathBuf, String> {
    for name in [".minecraft", "minecraft"] {
        let candidate = root.join(name);
        let Some(metadata) = source_metadata(&candidate)? else {
            continue;
        };
        if is_link_like(&metadata) {
            return Err(SOURCE_LINKS.into());
        }
        if metadata.is_dir() {
            return crate::processes::configured_game_root(&candidate)
                .map_err(|error| unavailable_at(&candidate, error));
        }
    }
    Ok(root.to_owned())
}

fn instance_cfg_name(root: &Path) -> Option<String> {
    let bytes = read_limited(&root.join("instance.cfg"), MAX_INSTANCE_CFG_BYTES).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    text.lines().find_map(|line| {
        let value = line.trim().strip_prefix("name=")?.trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

fn multimc_instance(picked: &Path) -> Option<&Path> {
    picked.ancestors().take(2).find(|dir| {
        dir.join("instance.cfg").is_file() && dir.join("mmc-pack.json").is_file()
    })
}

fn multimc_source(root: &Path, picked: &Path) -> Result<LauncherSource, String> {
    let pack = read_json(&root.join("mmc-pack.json"), MAX_PROFILE_BYTES)?;
    let pack: crate::modpacks::MultiMcPack = serde_json::from_value(pack)
        .map_err(|error| invalid_profile(error))?;
    let (deps, ignored) = crate::modpacks::multimc_dependencies(&pack).map_err(|error| {
        match error.as_str() {
            crate::modpacks::UNSUPPORTED_MMC_FORMAT
            | crate::modpacks::MISSING_GAME_VERSION
            | crate::modpacks::CONFLICTING_LOADERS => error,
            _ => invalid_profile(error),
        }
    })?;
    let (game_version, loader) =
        crate::modpacks::dependencies(&deps).map_err(|error| invalid_profile(error))?;
    let data = if picked == root { prism_data_root(root)? } else { picked.to_owned() };
    let label = instance_cfg_name(root).unwrap_or_else(|| folder_label(root));
    let warnings = if ignored.is_empty() {
        Vec::new()
    } else {
        vec!["unsupportedComponents".to_owned()]
    };
    let (loader, loader_version) = match loader {
        Some((kind, version)) => (kind, Some(version)),
        None => ("vanilla".into(), None),
    };
    Ok(LauncherSource {
        path: crate::storage::display_profile_path(picked),
        kind: multimc_kind(root),
        label,
        game_data_path: crate::storage::display_profile_path(&data),
        game_version: Some(game_version),
        loader: Some(loader),
        loader_version,
        version_count: 0,
        empty: false,
        requires_version: false,
        importable: true,
        warnings,
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CurseForgeManifest {
    name: Option<String>,
    #[serde(alias = "game_version")]
    game_version: Option<String>,
    base_mod_loader: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ModrinthManifest {
    name: Option<String>,
    metadata: Option<ModrinthMetadata>,
    #[serde(alias = "game_version")]
    game_version: Option<String>,
    #[serde(alias = "modLoader", alias = "mod_loader")]
    loader: Option<String>,
    #[serde(alias = "loader_version")]
    loader_version: Option<LoaderVersionField>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ModrinthMetadata {
    name: Option<String>,
    #[serde(alias = "game_version")]
    game_version: Option<String>,
    #[serde(alias = "modLoader", alias = "mod_loader")]
    loader: Option<String>,
    #[serde(alias = "loader_version")]
    loader_version: Option<LoaderVersionField>,
}

/// Legacy Modrinth (theseus) stores the whole loader record here:
/// `{"id": "0.14.21", "url": "...", "stable": true}`. Current files may use a
/// plain string, and both forms are accepted.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum LoaderVersionField {
    Id { id: String },
    Text(String),
}

impl LoaderVersionField {
    fn value(self) -> Option<String> {
        match self {
            Self::Id { id } => Some(id),
            Self::Text(text) => Some(text),
        }
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    }
}

fn loader_type_number(value: &Value) -> Option<&'static str> {
    let code = value.as_u64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))?;
    match code {
        1 => Some("forge"),
        4 => Some("fabric"),
        5 => Some("quilt"),
        6 => Some("neoforge"),
        _ => None,
    }
}

fn loader_type_name(value: &Value) -> Option<&'static str> {
    if let Some(kind) = loader_type_number(value) {
        return Some(kind);
    }
    let name = value.as_str()?.trim().to_ascii_lowercase();
    match name.as_str() {
        "forge" => Some("forge"),
        "fabric" | "fabric-loader" => Some("fabric"),
        "quilt" | "quilt-loader" => Some("quilt"),
        "neoforge" => Some("neoforge"),
        "vanilla" => Some("vanilla"),
        _ => None,
    }
}

fn is_minecraft_version(value: &str) -> bool {
    let mut parts = value.split('.');
    if parts.next() != Some("1") {
        return false;
    }
    let rest: Vec<&str> = parts.collect();
    (1..=2).contains(&rest.len()) && rest.iter().all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

fn looks_like_loader_version(value: &str) -> bool {
    value.contains('.') && value.split('.').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
}

/// CurseForge writes per-game loader keys such as `fabric-0.15.11-1.20.1` and
/// `neoforge-1.20.1-47.1.106`. Strip the Minecraft part from the name so the
/// loader metadata API receives a version that exists.
fn strip_game_version(value: &str, game_version: Option<&str>) -> String {
    let mut value = value.trim();
    if let Some(game_version) = game_version.map(str::trim).filter(|version| !version.is_empty()) {
        if let Some(rest) = value.strip_suffix(&format!("-{game_version}")) {
            value = rest.trim();
        } else if let Some(rest) = value.strip_prefix(&format!("{game_version}-")) {
            value = rest.trim();
        }
    }
    // Without a known game version, recognise the same two shapes from the
    // shape of the segments. This is still bounded to the loader name.
    if let Some((head, rest)) = value.split_once('-') {
        if is_minecraft_version(head) && looks_like_loader_version(rest) {
            return rest.trim().to_owned();
        }
    }
    if let Some((head, tail)) = value.rsplit_once('-') {
        if is_minecraft_version(tail) && looks_like_loader_version(head) {
            return head.trim().to_owned();
        }
    }
    value.to_owned()
}

fn curseforge_loader_name(name: &str, game_version: Option<&str>) -> Option<(String, Option<String>)> {
    let lower = name.to_ascii_lowercase();
    for (prefix, kind) in [
        ("neoforge-", "neoforge"),
        ("forge-", "forge"),
        ("fabric-", "fabric"),
        ("quilt-", "quilt"),
    ] {
        if lower.starts_with(prefix) {
            let raw = name[prefix.len()..].trim();
            if raw.is_empty() {
                return Some((kind.into(), None));
            }
            let version = strip_game_version(raw, game_version);
            return Some((kind.into(), (!version.is_empty()).then_some(version)));
        }
    }
    (lower == "vanilla").then(|| ("vanilla".to_owned(), None))
}

fn curseforge_loader(base: &Value, game_version: Option<&str>) -> Option<(String, Option<String>)> {
    if base.is_null() {
        return Some(("vanilla".into(), None));
    }
    let mut name = None;
    let mut declared_version = None;
    let mut loader_type = None;
    match base {
        Value::String(value) => name = Some(value.trim().to_owned()),
        Value::Object(map) => {
            for (key, child) in map {
                match key.to_ascii_lowercase().as_str() {
                    "name" => name = child.as_str().map(|value| value.trim().to_owned()),
                    // `forgeVersion` is the plain loader version in the real
                    // file; `version` is kept for older fixtures.
                    "forgeversion" | "version" => {
                        declared_version = child.as_str().map(|value| value.trim().to_owned())
                    }
                    "type" | "modloadertype" | "loader" => loader_type = loader_type_name(child),
                    _ => {}
                }
            }
        }
        _ => return None,
    }
    let from_name = name
        .as_deref()
        .filter(|name| !name.is_empty())
        .and_then(|name| curseforge_loader_name(name, game_version));
    let kind = from_name
        .as_ref()
        .map(|(kind, _)| kind.clone())
        .or_else(|| loader_type.map(str::to_owned))?;
    let version = declared_version
        .map(|version| strip_game_version(&version, game_version))
        .filter(|version| !version.is_empty())
        .or_else(|| from_name.and_then(|(_, version)| version));
    Some((kind, version))
}

fn manual_source(root: &Path, kind: LauncherSourceKind) -> LauncherSource {
    let display = crate::storage::display_profile_path(root);
    LauncherSource {
        path: display.clone(),
        kind,
        label: folder_label(root),
        game_data_path: display,
        game_version: None,
        loader: None,
        loader_version: None,
        version_count: 0,
        empty: false,
        requires_version: true,
        importable: true,
        warnings: Vec::new(),
    }
}

fn curseforge_source(root: &Path) -> Result<LauncherSource, String> {
    let manifest: CurseForgeManifest = read_json_selected(&root.join("minecraftinstance.json"), MAX_MANIFEST_BYTES)?;
    let label = manifest
        .name
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| folder_label(root));
    let game_version = manifest
        .game_version
        .map(|version| version.trim().to_owned())
        .filter(|version| !version.is_empty());
    let base = manifest.base_mod_loader.unwrap_or(Value::Null);
    let has_loader = !base.is_null();
    let parsed = curseforge_loader(&base, game_version.as_deref());
    let (loader, loader_version) = match parsed {
        Some((kind, version)) => (Some(kind), version),
        None => (None, None),
    };
    let needs_loader_version = loader.as_deref().is_some_and(|loader| loader != "vanilla")
        && loader_version.is_none();
    let requires_version = game_version.is_none() || (has_loader && loader.is_none()) || needs_loader_version;
    Ok(LauncherSource {
        path: crate::storage::display_profile_path(root),
        kind: LauncherSourceKind::Curseforge,
        label,
        game_data_path: crate::storage::display_profile_path(root),
        game_version,
        loader,
        loader_version,
        version_count: 0,
        empty: false,
        requires_version,
        importable: true,
        warnings: Vec::new(),
    })
}

fn modrinth_source(root: &Path) -> Result<LauncherSource, String> {
    let manifest: ModrinthManifest = read_json_selected(&root.join("profile.json"), MAX_MANIFEST_BYTES)?;
    let metadata = manifest.metadata.unwrap_or_default();
    let label = manifest
        .name
        .or(metadata.name)
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| folder_label(root));
    let game_version = metadata
        .game_version
        .or(manifest.game_version)
        .map(|version| version.trim().to_owned())
        .filter(|version| !version.is_empty());
    let loader = metadata
        .loader
        .or(manifest.loader)
        .map(|loader| loader.trim().to_ascii_lowercase())
        .filter(|loader| matches!(loader.as_str(), "vanilla" | "fabric" | "quilt" | "forge" | "neoforge"));
    let loader_version = metadata
        .loader_version
        .or(manifest.loader_version)
        .and_then(LoaderVersionField::value)
        .map(|version| strip_game_version(&version, game_version.as_deref()))
        .filter(|version| !version.is_empty());
    let needs_loader_version = loader.as_deref().is_some_and(|loader| loader != "vanilla")
        && loader_version.is_none();
    let requires_version = game_version.is_none() || loader.is_none() || needs_loader_version;
    Ok(LauncherSource {
        path: crate::storage::display_profile_path(root),
        kind: LauncherSourceKind::Modrinth,
        label,
        game_data_path: crate::storage::display_profile_path(root),
        game_version,
        loader,
        loader_version,
        version_count: 0,
        empty: false,
        requires_version,
        importable: true,
        warnings: Vec::new(),
    })
}

fn multimc_kind(root: &Path) -> LauncherSourceKind {
    let display = crate::storage::display_profile_path(root).to_ascii_lowercase();
    // Prism and MultiMC share the instance layout; only the product name shown
    // in the dialog differs.
    let prism = display.contains("prismlauncher")
        || display.split(['/', '\\']).any(|part| part == "prism");
    if prism {
        LauncherSourceKind::Prism
    } else {
        LauncherSourceKind::MultiMc
    }
}

/// Current Modrinth App (0.8+) keeps profile metadata in SQLite. A direct child
/// of its `profiles` folder is a profile even without `profile.json`; it must be
/// imported as a copy with a manual version/loader prompt, never used in place.
/// The `profiles` name is required: an unrelated `app.db` two levels above an
/// ordinary game folder does not make that folder a Modrinth profile.
fn modrinth_profile_location(root: &Path) -> bool {
    let Some(profiles) = root.parent() else {
        return false;
    };
    if !profiles
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("profiles"))
    {
        return false;
    }
    let app = profiles.parent();
    if app.is_some_and(|app| app.join("app.db").is_file()) {
        return true;
    }
    app.and_then(Path::file_name).is_some_and(|name| {
        name.eq_ignore_ascii_case("ModrinthApp") || name.eq_ignore_ascii_case("com.modrinth.theseus")
    })
}

fn folder_is_empty(root: &Path) -> bool {
    fs::read_dir(root)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false)
}

fn instance_container(root: &Path) -> Option<&Path> {
    let parent = root.parent()?;
    let named_instances = |path: &&Path| {
        path.file_name().is_some_and(|name| name.eq_ignore_ascii_case("instances"))
    };
    if named_instances(&parent) {
        return Some(parent);
    }
    if root.file_name().is_some_and(|name| {
        name.eq_ignore_ascii_case("minecraft") || name.eq_ignore_ascii_case(".minecraft")
    }) {
        return parent.parent().filter(named_instances);
    }
    None
}

pub(crate) fn is_unversioned_instance_layout(root: &Path) -> bool {
    instance_container(root).is_some()
        && count_version_folders(root, Instant::now() + INSPECT_TIME_LIMIT) == 0
}

/// Known instance and launcher markers must not grant in-place access, even
/// if a previous run has written a `versions` directory into that tree.
pub(crate) fn is_foreign_instance_tree(root: &Path) -> bool {
    let instance_marker = |path: &Path| {
        ["instance.cfg", "instance.json", "minecraftinstance.json"]
            .iter()
            .any(|marker| path.join(marker).is_file())
            || modrinth_profile_location(path)
    };
    // A legacy Modrinth profile is recognized by inspection even when it was
    // moved away from a `profiles` folder. The same marker keeps it out of the
    // writable game-folder list. Like inspection, look for it on the root only:
    // `profile.json` is a generic name, and a parent folder may hold one that
    // belongs to another tool.
    root.join("profile.json").is_file()
        || instance_marker(root)
        || root.parent().is_some_and(instance_marker)
        || instance_container(root)
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|name| {
                [".ftba", "ATLauncher", "GDLauncher", "gdlauncher_carbon", "MultiMC", "PrismLauncher"]
                    .iter()
                    .any(|launcher| name.eq_ignore_ascii_case(launcher))
            })
        || ["prismlauncher.cfg", "multimc.cfg"]
            .iter()
            .any(|marker| root.join(marker).is_file())
}

fn curseforge_source_or_manual(root: &Path) -> Result<LauncherSource, String> {
    match curseforge_source(root) {
        Ok(source) => Ok(source),
        // A link inside the manifest is a safety refusal, not a parse failure:
        // never fall back to importing it as an opaque manual instance.
        Err(error) if error == SOURCE_LINKS => Err(error),
        Err(_) => Ok(manual_source(root, LauncherSourceKind::Curseforge)),
    }
}

fn modrinth_source_or_manual(root: &Path) -> Result<LauncherSource, String> {
    match modrinth_source(root) {
        Ok(source) => Ok(source),
        Err(error) if error == SOURCE_LINKS => Err(error),
        Err(_) => Ok(manual_source(root, LauncherSourceKind::Modrinth)),
    }
}

/// Recognize one resolved folder. Never writes and never follows a link out of
/// it: a manager's game-data folder that is itself a link is refused.
fn classify_resolved(root: &Path, deadline: Instant) -> Result<LauncherSource, String> {
    let root = checked_absolute(root).map_err(|_| SOURCE_LINKS.to_owned())?;
    if !root.is_dir() {
        return Err(SOURCE_NOT_FOUND.into());
    }
    if let Some(instance) = multimc_instance(&root) {
        return multimc_source(instance, &root);
    }
    if root.join("minecraftinstance.json").is_file() {
        return curseforge_source_or_manual(&root);
    }
    if root.join("profile.json").is_file() {
        return modrinth_source_or_manual(&root);
    }
    if modrinth_profile_location(&root) {
        return Ok(manual_source(&root, LauncherSourceKind::Modrinth));
    }
    if is_foreign_instance_tree(&root) {
        return Err(SOURCE_UNSUPPORTED.into());
    }
    let version_count = count_version_folders(&root, deadline);
    if version_count > 0 {
        let display = crate::storage::display_profile_path(&root);
        return Ok(LauncherSource {
            path: display.clone(),
            kind: LauncherSourceKind::GameFolder,
            label: folder_label(&root),
            game_data_path: display,
            game_version: None,
            loader: None,
            loader_version: None,
            version_count,
            empty: false,
            requires_version: false,
            importable: false,
            warnings: Vec::new(),
        });
    }
    // "Add folder…" still accepts a new or empty game folder. Suggestions use
    // the stricter version-count rule; a user's explicit pick may be an empty
    // folder the launcher will install into later.
    if folder_is_empty(&root) {
        let display = crate::storage::display_profile_path(&root);
        return Ok(LauncherSource {
            path: display.clone(),
            kind: LauncherSourceKind::GameFolder,
            label: folder_label(&root),
            game_data_path: display,
            game_version: None,
            loader: None,
            loader_version: None,
            version_count: 0,
            empty: true,
            requires_version: false,
            importable: false,
            warnings: Vec::new(),
        });
    }
    if launcher_installation_marker(&root) {
        // The user picked the PCL or HMCL installation folder, not the game
        // folder next to its executable.
        for name in [".minecraft", "minecraft"] {
            let nested = root.join(name);
            if count_version_folders(&nested, deadline) == 0 {
                continue;
            }
            if let Ok(nested) = crate::processes::configured_game_root(&nested) {
                let display = crate::storage::display_profile_path(&nested);
                return Ok(LauncherSource {
                    path: display.clone(),
                    kind: LauncherSourceKind::GameFolder,
                    label: folder_label(&nested),
                    game_data_path: display,
                    game_version: None,
                    loader: None,
                    loader_version: None,
                    version_count: count_version_folders(&nested, deadline),
                    empty: false,
                    requires_version: false,
                    importable: false,
                    warnings: Vec::new(),
                });
            }
        }
    }
    // A game root whose versions were removed still has the files only a game
    // root keeps (shared libraries and assets, the official launcher profile, an
    // HMCL marker). Game data alone (mods, saves) stays unsupported: it cannot
    // tell a game root from an instance. Launcher installs and anything the save
    // step refuses stay unsupported too.
    let root_marker = ["libraries", "assets", "launcher_profiles.json", "hmclversion.cfg"]
        .iter()
        .any(|name| root.join(name).exists());
    if root_marker
        && !launcher_installation_marker(&root)
        && crate::path_grants::validate_game_folder_candidate(&root).is_ok()
    {
        let display = crate::storage::display_profile_path(&root);
        return Ok(LauncherSource {
            path: display.clone(),
            kind: LauncherSourceKind::GameFolder,
            label: folder_label(&root),
            game_data_path: display,
            game_version: None,
            loader: None,
            loader_version: None,
            version_count: 0,
            empty: false,
            requires_version: false,
            importable: false,
            warnings: Vec::new(),
        });
    }
    Err(SOURCE_UNSUPPORTED.into())
}

pub(crate) fn classify_source(path: &Path, data_dir: Option<&Path>) -> Result<LauncherSource, String> {
    let root = resolve_root(path)?;
    if let Some(data_dir) = data_dir {
        let data_dir = crate::processes::configured_game_root(data_dir).unwrap_or_else(|_| data_dir.to_owned());
        if path_within(&root, &data_dir) || path_within(&data_dir, &root) {
            return Err(SOURCE_INSIDE_DATA.into());
        }
    }
    classify_resolved(&root, Instant::now() + INSPECT_TIME_LIMIT)
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct DismissedSources {
    dismissed: Vec<String>,
}

pub(crate) fn load_dismissed(data_dir: &Path) -> BTreeSet<String> {
    let Ok(path) = safe_join(data_dir, SOURCE_STATE_FILE) else {
        return BTreeSet::new();
    };
    let Some(value) = read_json_if_small(&path, MAX_CONFIG_BYTES) else {
        return BTreeSet::new();
    };
    let Ok(stored) = serde_json::from_value::<DismissedSources>(value) else {
        return BTreeSet::new();
    };
    stored
        .dismissed
        .into_iter()
        .filter(|key| !key.trim().is_empty())
        .take(MAX_DISMISSED)
        .collect()
}

fn save_dismissed(data_dir: &Path, dismissed: &BTreeSet<String>) -> Result<(), String> {
    let path = safe_join(data_dir, SOURCE_STATE_FILE)?;
    let temporary = safe_join(
        data_dir,
        &format!("{SOURCE_STATE_FILE}.{}.tmp", uuid::Uuid::new_v4()),
    )?;
    let value = DismissedSources {
        dismissed: dismissed.iter().cloned().collect(),
    };
    let bytes = serde_json::to_vec_pretty(&value).map_err(|error| error.to_string())?;
    let result = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, &path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error| error.to_string())
}

pub(crate) fn dismiss_suggestion(data_dir: &Path, path: &str) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(SOURCE_NOT_FOUND.into());
    }
    let key = trimmed
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    let _lock = DISMISS_LOCK
        .lock()
        .map_err(|error| source_error(SOURCE_DISMISS_FAILED_PREFIX, error))?;
    let mut dismissed = load_dismissed(data_dir);
    if dismissed.len() >= MAX_DISMISSED && !dismissed.contains(&key) {
        return Err(SOURCE_TOO_MANY.into());
    }
    dismissed.insert(key);
    save_dismissed(data_dir, &dismissed)
        .map_err(|error| format!("{SOURCE_DISMISS_FAILED_PREFIX}{error}"))
}

struct ImportProgress {
    app: Option<AppHandle>,
    label: String,
}

impl ImportProgress {
    fn new(app: Option<&AppHandle>, label: &str) -> Self {
        Self { app: app.cloned(), label: label.into() }
    }

    fn emit(
        &self,
        state: &crate::storage::LauncherState,
        stage: &str,
        completed: usize,
        total: usize,
        bytes_completed: u64,
        bytes_total: u64,
        message: &str,
    ) {
        let event = crate::models::ProgressEvent {
            task_id: String::new(),
            operation: String::new(),
            version_id: self.label.clone(),
            stage: stage.into(),
            completed,
            total,
            bytes_completed,
            bytes_total,
            message: message.into(),
        };
        if let (Some(event), Some(app)) = (state.control.record_progress(event), &self.app) {
            let _ = app.emit("launcher://progress", event);
        }
    }

    fn stage(&self, state: &crate::storage::LauncherState, stage: &str, message: &str) {
        self.emit(state, stage, 0, 0, 0, 0, message);
    }
}

struct SourceInventory {
    files: Vec<instances::FileRecord>,
    bytes: u64,
    warnings: Vec<String>,
}

fn too_large(bytes: u64) -> String {
    format!("{SOURCE_TOO_LARGE_PREFIX}{bytes}")
}

fn inventory_source(
    root: &Path,
    state: Option<&crate::storage::LauncherState>,
) -> Result<SourceInventory, String> {
    checked_absolute(root).map_err(|_| SOURCE_LINKS.to_owned())?;
    if source_metadata(root)?.is_none_or(|metadata| !metadata.is_dir()) {
        return Err(SOURCE_NOT_FOUND.into());
    }
    let mut files = Vec::new();
    let mut total = 0u64;
    #[derive(Default)]
    struct SkippedEntries {
        links: bool,
        unsupported_names: bool,
    }
    let mut skipped = SkippedEntries::default();
    let mut record = |path: &Path, relative: &str, _size: u64, files: &mut Vec<instances::FileRecord>| {
        if files.len() >= MAX_IMPORT_FILES {
            return Err(SOURCE_TOO_MANY.to_owned());
        }
        // Open once and hash the opened handle. A link swapped in after the
        // directory walk cannot redirect this read outside the source.
        let mut file = open_regular(path)?;
        let size = file.metadata().map_err(unavailable)?.len();
        total = total.checked_add(size).ok_or_else(|| too_large(MAX_IMPORT_BYTES))?;
        if total > MAX_IMPORT_BYTES {
            return Err(too_large(total));
        }
        let hash = sha256_reader(&mut file)?;
        files.push(instances::FileRecord {
            relative: relative.into(),
            size,
            sha256: hash,
        });
        Ok(())
    };
    fn visit(
        root: &Path,
        directory: &Path,
        depth: usize,
        files: &mut Vec<instances::FileRecord>,
        skipped: &mut SkippedEntries,
        state: Option<&crate::storage::LauncherState>,
        record: &mut dyn FnMut(&Path, &str, u64, &mut Vec<instances::FileRecord>) -> Result<(), String>,
    ) -> Result<(), String> {
        if depth > MAX_IMPORT_DEPTH {
            return Err(SOURCE_TOO_MANY.into());
        }
        let entries = retry_transient_io(|| fs::read_dir(directory))
            .map_err(|error| unavailable_at(directory, error))?;
        for entry in entries {
            if let Some(state) = state {
                instances::sync_checkpoint(state)?;
            }
            let entry = entry.map_err(|error| unavailable_at(directory, error))?;
            let path = entry.path();
            let metadata = retry_transient_io(|| fs::symlink_metadata(&path))
                .map_err(|error| unavailable_at(&path, error))?;
            if is_link_like(&metadata) {
                // Never follow a link out of the source instance.
                skipped.links = true;
                continue;
            }
            let name = entry.file_name();
            if name.to_str().is_none_or(|name| crate::storage::validate_id(name).is_err()) {
                skipped.unsupported_names = true;
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| SOURCE_UNSUPPORTED.to_owned())?
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            safe_join(root, &relative).map_err(|error| invalid_profile(error))?;
            if metadata.is_dir() {
                visit(root, &path, depth + 1, files, skipped, state, &mut *record)?;
            } else if metadata.is_file() {
                record(&path, &relative, metadata.len(), files)?;
            } else {
                skipped.links = true;
            }
        }
        Ok(())
    }
    for name in COPY_DIRECTORIES {
        let path = root.join(name);
        let Some(metadata) = source_metadata(&path)? else {
            continue;
        };
        if is_link_like(&metadata) {
            skipped.links = true;
            continue;
        }
        if metadata.is_dir() {
            visit(root, &path, 0, &mut files, &mut skipped, state, &mut record)?;
        }
    }
    for name in COPY_FILES {
        let path = root.join(name);
        let Some(metadata) = source_metadata(&path)? else {
            continue;
        };
        if is_link_like(&metadata) || !metadata.is_file() {
            skipped.links = true;
            continue;
        }
        record(&path, name, metadata.len(), &mut files)?;
    }
    files.sort_by(|left, right| left.relative.cmp(&right.relative));
    let mut warnings = Vec::new();
    if skipped.links {
        warnings.push("linksSkipped".to_owned());
    }
    if skipped.unsupported_names {
        warnings.push("unsupportedNamesSkipped".to_owned());
    }
    Ok(SourceInventory {
        files,
        bytes: total,
        warnings,
    })
}

/// `available` is what the destination drive reports. A shortfall is refused
/// before anything is copied, and keeps a reserve free as the backup path does.
pub(crate) fn require_import_space(needed: u64, available: Option<u64>) -> Result<(), String> {
    let Some(available) = available else {
        return Ok(());
    };
    let needed = needed.saturating_add(IMPORT_SPACE_RESERVE);
    if needed > available {
        return Err(format!("{SOURCE_NO_SPACE_PREFIX}{needed}\t{available}"));
    }
    Ok(())
}

fn copy_source_files(
    state: &crate::storage::LauncherState,
    root: &Path,
    stage: &Path,
    files: &[instances::FileRecord],
    total_bytes: u64,
    progress: &ImportProgress,
) -> Result<u64, String> {
    let mut completed_bytes = 0u64;
    for (index, record) in files.iter().enumerate() {
        instances::sync_checkpoint(state)?;
        let from = safe_join(root, &record.relative).map_err(|error| {
            if error == crate::instances::LINKS_REFUSED || error.contains("符号链接或目录联接") {
                SOURCE_LINKS.to_owned()
            } else {
                invalid_profile(error)
            }
        })?;
        let to = safe_join(stage, &record.relative).map_err(invalid_profile)?;
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(unavailable)?;
        }
        // Stream from the same handle that was checked. `fs::copy` would follow
        // a symlink swapped in between the check and the copy.
        let mut source = open_regular(&from)?;
        let mut target = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&to)
            .map_err(unavailable)?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut buffer = [0_u8; 128 * 1024];
        loop {
            let count = source.read(&mut buffer).map_err(unavailable)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
            target.write_all(&buffer[..count]).map_err(unavailable)?;
            size = size.saturating_add(count as u64);
        }
        target.flush().map_err(unavailable)?;
        if size != record.size || format!("{:x}", hash.finalize()) != record.sha256 {
            return Err(SOURCE_CHANGED.into());
        }
        completed_bytes = completed_bytes.saturating_add(record.size);
        progress.emit(
            state,
            "launcher-copy",
            index + 1,
            files.len(),
            completed_bytes,
            total_bytes,
            "复制实例文件",
        );
    }
    Ok(completed_bytes)
}

fn import_staging_directory(root: &Path) -> Result<StagingDirectory, String> {
    let parent = safe_join(root, crate::modpacks::PACK_STAGING_DIRECTORY)?;
    fs::create_dir_all(&parent).map_err(|error| unavailable(error))?;
    // The startup sweep removes `.copy-*` staging folders left by a crash.
    StagingDirectory::create_locked(safe_join(
        &parent,
        &format!(".copy-adopt-{}", uuid::Uuid::new_v4()),
    )?)
}

fn dependency_map(
    source: &LauncherSource,
    version: Option<String>,
    loader: Option<String>,
    loader_version: Option<String>,
) -> Result<BTreeMap<String, String>, String> {
    let minecraft = version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| source.game_version.clone())
        .ok_or_else(|| SOURCE_REQUIRES_VERSION.to_owned())?;
    let requested_loader = loader
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
        .or_else(|| source.loader.clone())
        .unwrap_or_else(|| "vanilla".into());
    let mut deps = BTreeMap::from([("minecraft".to_owned(), minecraft)]);
    if requested_loader == "vanilla" {
        return Ok(deps);
    }
    let key = match requested_loader.as_str() {
        "fabric" => "fabric-loader",
        "quilt" => "quilt-loader",
        "forge" => "forge",
        "neoforge" => "neoforge",
        _ => return Err(crate::errors::INSTANCE_CREATE_UNSUPPORTED_LOADER.into()),
    };
    let version = loader_version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| source.loader_version.clone().filter(|value| !value.is_empty()))
        .ok_or_else(|| SOURCE_REQUIRES_LOADER_VERSION.to_owned())?;
    deps.insert(key.into(), version);
    crate::modpacks::dependencies(&deps).map_err(|error| invalid_profile(error))?;
    Ok(deps)
}

fn display_instance_name(source: &LauncherSource) -> String {
    let name: String = source.label.trim().chars().take(80).collect();
    if name.trim().is_empty() {
        folder_label(Path::new(&source.path))
    } else {
        name
    }
}

/// A user-supplied display name: visible characters only, at most 80. The
/// folder name is sanitized separately by `unique_version_folder_name`.
pub(crate) fn clean_display_name(desired: &str) -> String {
    desired.trim().chars().filter(|character| !character.is_control()).take(80).collect()
}

fn clipped_display_name(desired: &str, fallback: &LauncherSource) -> String {
    let name = clean_display_name(desired);
    if name.trim().is_empty() {
        display_instance_name(fallback)
    } else {
        name
    }
}

/// The copy import. The caller holds the operation lock and owns the
/// downloads-queue task; this function only stages, verifies and publishes.
pub(crate) async fn import_launcher_source_inner(
    app: Option<&AppHandle>,
    state: &Arc<crate::storage::LauncherState>,
    source_path: &Path,
    requested_name: Option<String>,
    version: Option<String>,
    loader: Option<String>,
    loader_version: Option<String>,
) -> Result<LauncherImportResult, String> {
    let source = classify_source(source_path, Some(&state.data_dir))?;
    if source.kind == LauncherSourceKind::GameFolder || !source.importable {
        return Err(SOURCE_NOT_INSTANCE.into());
    }
    let deps = dependency_map(&source, version, loader, loader_version)?;
    // Validate the pair once more exactly as the installer will.
    let (game_version, _) =
        crate::modpacks::dependencies(&deps).map_err(|error| invalid_profile(error))?;
    let config = state.snapshot()?.config;
    let root = crate::minecraft::require_install_root_stopped(state, &config)?;
    let picked = resolve_root(Path::new(&source.path))?;
    // A sibling of the selected data folder is still inside the source instance.
    let source_root = match source.kind {
        LauncherSourceKind::Prism | LauncherSourceKind::MultiMc =>
            multimc_instance(&picked).ok_or(SOURCE_CHANGED)?.to_owned(),
        _ => picked,
    };
    // Refuse before `create_dir_all` or any install writes anything. The final
    // destination check below is only a backstop: by then the Minecraft client
    // and loader are already in the source tree.
    if path_within(&root, &source_root) || path_within(&source_root, &root) {
        return Err(SOURCE_OVERLAPS_GAME_FOLDER.into());
    }
    let versions = safe_join(&root, "versions")?;
    let data_root = checked_absolute(Path::new(&source.game_data_path))
        .map_err(|_| SOURCE_LINKS.to_owned())?;
    tokio::fs::create_dir_all(&versions)
        .await
        .map_err(|error| unavailable(error))?;
    let progress = ImportProgress::new(app, &source.label);
    progress.stage(state, "metadata", "检查要复制的实例文件");
    let inventory_state = state.clone();
    let inventory_root = data_root.clone();
    let inventory = tokio::task::spawn_blocking(move || {
        inventory_source(&inventory_root, Some(&inventory_state))
    })
    .await
    .map_err(|error| unavailable(error))??;
    let available = instances::available_space(&root);
    require_import_space(inventory.bytes, available)?;
    state.control.checkpoint().await?;

    // The loader folder this install creates is hidden behind the named
    // instance, exactly as other imports do.
    let parents = crate::commands::LoaderParents::before_install(
        state,
        &root,
        &config.game_directory,
    );
    progress.stage(state, "install", "安装 Minecraft 及加载器");
    let (installed_id, detected_loader, detected_loader_version) =
        crate::modpacks::install_dependencies(state, app, &deps).await?;
    state.control.checkpoint().await?;
    // The install above wrote the client, libraries, assets and loader to the
    // same drive. Measure again before the copy so the reserve is still real.
    require_import_space(inventory.bytes, instances::available_space(&root))?;
    let base = crate::resources::version_context(&root, &installed_id)
        .map(|(base, _)| base)
        .unwrap_or_else(|_| installed_id.clone());
    let desired = requested_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| display_instance_name(&source));
    // A source instance may be named exactly like a vanilla version. Give the
    // imported folder a different, still unique name instead of refusing.
    let folder_base = if crate::commands::official_version_name(state, &config, &desired) {
        format!("{desired} Import")
    } else {
        desired.clone()
    };
    let folder = crate::commands::unique_version_folder_name(&root, &folder_base, &game_version);
    crate::commands::require_non_official_folder_name(state, &config, &folder)?;
    crate::instances::require_version_available(state, &root, &folder)?;
    let final_dir = safe_join(&versions, &folder)?;
    if final_dir.exists() {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    // A destination inside the source would copy the copy into itself.
    if path_within(&final_dir, &source_root) || path_within(&source_root, &final_dir) {
        return Err(SOURCE_OVERLAPS_GAME_FOLDER.into());
    }
    let mut owned_stage = import_staging_directory(&root)?;
    let inventory_state = state.clone();
    let copy_root = data_root.clone();
    let stage_path = owned_stage.path().to_owned();
    let files = inventory.files.clone();
    let total_bytes = inventory.bytes;
    let progress_for_copy = ImportProgress::new(app, &source.label);
    tokio::task::spawn_blocking(move || {
        copy_source_files(
            &inventory_state,
            &copy_root,
            &stage_path,
            &files,
            total_bytes,
            &progress_for_copy,
        )
    })
    .await
    .map_err(|error| unavailable(error))??;
    // A running game or another program changing the source makes the copy
    // unreliable; the source launcher is never modified, so refusing is safe.
    let verify_state = state.clone();
    let verify_root = data_root.clone();
    let expected = inventory.files.clone();
    let unchanged = tokio::task::spawn_blocking(move || {
        let after = inventory_source(&verify_root, Some(&verify_state))?;
        Ok::<_, String>(after.files == expected)
    })
    .await
    .map_err(|error| unavailable(error))??;
    if !unchanged {
        return Err(SOURCE_CHANGED.into());
    }
    progress.stage(state, "verify", "校验复制结果");
    crate::commands::write_instance_profile_at(
        state,
        &root,
        owned_stage.path(),
        &folder,
        &base,
        &installed_id,
        &detected_loader,
    )?;
    let profile_relative = format!("{folder}.json");
    let profile = fs::read(safe_join(owned_stage.path(), &profile_relative)?)
        .map_err(|error| unavailable(error.to_string()))?;
    let mut expected = inventory.files.clone();
    expected.push(instances::FileRecord {
        relative: profile_relative,
        size: profile.len() as u64,
        sha256: instances::sha256_bytes(&profile),
    });
    instances::verify_staged_files(owned_stage.path(), &expected)?;
    instances::require_staged_file(owned_stage.path(), &format!("{folder}.json"))?;
    crate::commands::prepare_isolated_folders(owned_stage.path())?;
    state.control.checkpoint().await?;
    instances::require_directory_available(state, &final_dir)?;
    if let Err((kept, error)) = publish_import_stage(&mut owned_stage, &final_dir) {
        return Err(format!(
            "{SOURCE_KEPT_STAGE_PREFIX} {}{SOURCE_KEPT_SEPARATOR}{error}",
            kept.display()
        ));
    }
    let display_name: String = clipped_display_name(&desired, &source);
    let mut instance = instances::build_version_instance(
        &display_name,
        &folder,
        &final_dir,
        &config.game_directory,
        &detected_loader,
        &detected_loader_version,
    )?;
    instance.derived_from = parents.derived_from(&installed_id, &folder);
    let instance = instances::register_version_instance(state, instance).map_err(|error| {
        format!(
            "{SOURCE_KEPT_FILES_PREFIX} {}{SOURCE_KEPT_SEPARATOR}{error}",
            final_dir.display()
        )
    })?;
    progress.stage(state, "complete", "导入完成");
    // Warnings about components the loader cannot carry over are part of the
    // result the dialog shows, not only of the pre-import source description.
    let mut warnings = source.warnings.clone();
    for warning in inventory.warnings {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    Ok(LauncherImportResult {
        instance,
        copied_files: inventory.files.len(),
        copied_bytes: inventory.bytes,
        warnings,
    })
}

fn publish_import_stage(
    stage: &mut StagingDirectory,
    target: &Path,
) -> Result<(), (PathBuf, String)> {
    stage
        .publish(target)
        .map_err(|error| (crate::modpacks::keep_unpublished_stage(stage.path()), error.to_string()))
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Suggestions found on this PC. The returned paths are granted for the exact
/// action the user sees next (adding a game folder or importing a copy), so a
/// suggested folder needs no second native picker.
#[tauri::command]
pub async fn list_launcher_sources(
    window: WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<crate::storage::LauncherState>>,
) -> AppResult<Vec<LauncherSuggestion>> {
    let config = state.snapshot()?.config;
    let data_dir = state.data_dir.clone();
    let known = KnownLocations::from_environment();
    let suggestions = tokio::task::spawn_blocking(move || {
        let dismissed = load_dismissed(&data_dir);
        scan_launcher_sources(
            &config,
            &known,
            &dismissed,
            Instant::now() + SCAN_TIME_LIMIT,
        )
    })
    .await
    .map_err(|error| AppError::internal(error.to_string()))?;
    grant_launcher_suggestions(&grants, &suggestions, window.label())?;
    Ok(suggestions)
}

fn grant_launcher_suggestions(
    grants: &PathGrants,
    suggestions: &[LauncherSuggestion],
    window: &str,
) -> AppResult<()> {
    let paths: Vec<_> = suggestions
        .iter()
        .filter(|entry| entry.source.importable)
        .map(|entry| PathBuf::from(&entry.source.path))
        .collect();
    grants.grant_launcher_sources(&paths, window)
}

/// What a picked folder is, before anything is added or copied.
#[tauri::command]
pub async fn inspect_launcher_source(
    window: WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<crate::storage::LauncherState>>,
    path: String,
) -> AppResult<LauncherSource> {
    let resolved = grants
        .peek(PathUse::LauncherSource, &path, &window)
        .or_else(|_| grants.peek(PathUse::GameDirectory, &path, &window))?;
    let data_dir = state.data_dir.clone();
    let source = tokio::task::spawn_blocking(move || classify_source(&resolved, Some(&data_dir)))
        .await
        .map_err(|error| AppError::internal(error.to_string()))?
        .map_err(crate::errors::expected)?;
    if source.importable {
        grants.grant_launcher_sources(&[PathBuf::from(&source.path)], window.label())?;
    }
    Ok(source)
}

/// A source suggestion grants `LauncherSource`; a folder the user picked
/// through the game-folder picker grants `GameDirectory`. Either authorizes the
/// same copy action.
fn take_import_grant(
    grants: &PathGrants,
    path: &str,
    window: &str,
) -> AppResult<(PathUse, PathBuf)> {
    match grants.consume_labeled(PathUse::LauncherSource, path, window) {
        Ok(resolved) => Ok((PathUse::LauncherSource, resolved)),
        Err(_) => Ok((
            PathUse::GameDirectory,
            grants.consume_labeled(PathUse::GameDirectory, path, window)?,
        )),
    }
}

fn restore_import_grant(grants: &PathGrants, purpose: PathUse, path: PathBuf, window: &str) {
    grants.restore_labeled(purpose, path, window);
}

async fn authorize_import_path(
    grants: &PathGrants,
    path: &str,
    window: &str,
    confirm_source: impl std::future::Future<Output = AppResult<PathBuf>>,
) -> AppResult<(PathUse, PathBuf)> {
    match take_import_grant(grants, path, window) {
        Ok(grant) => Ok(grant),
        Err(_) => Ok((PathUse::LauncherSource, confirm_source.await?)),
    }
}

/// Copy one instance of another launcher into a new version folder of the
/// active game folder. The source tree is only read; it is never renamed,
/// deleted or written.
#[tauri::command]
pub async fn import_launcher_instance(
    app: AppHandle,
    window: WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<crate::storage::LauncherState>>,
    path: String,
    name: Option<String>,
    game_version: Option<String>,
    loader: Option<String>,
    loader_version: Option<String>,
    request_id: Option<String>,
) -> AppResult<LauncherImportResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let (purpose, resolved) = authorize_import_path(
                &grants,
                &path,
                window.label(),
                grants.choose_or_confirm(PathUse::LauncherSource, &path, &window, true),
            )
            .await?;
            let _operation = state.operation.lock().await;
            let target = crate::storage::display_profile_path(&resolved);
            let task = match state
                .control
                .begin("launcher-import", &target, "从其他启动器导入实例")
            {
                Ok(task) => task,
                Err(error) => {
                    // The user can fix the cause and retry the same source.
                    restore_import_grant(&grants, purpose, resolved.clone(), window.label());
                    return Err(crate::errors::expected(error));
                }
            };
            let result = import_launcher_source_inner(
                Some(&app),
                state.inner(),
                &resolved,
                name,
                game_version,
                loader,
                loader_version,
            )
            .await;
            state.control.finish_with_result(&task, result.as_ref().map(|import| &import.instance));
            if result.is_err() {
                // A failed import keeps the dialog open for a retry; the consumed
                // source grant must still authorize that retry.
                restore_import_grant(&grants, purpose, resolved, window.label());
            }
            result.map_err(crate::errors::expected)
        })
        .await
}

/// Hide a suggestion. Only Voxelight's own data folder is written.
#[tauri::command]
pub async fn dismiss_launcher_suggestion(
    state: State<'_, Arc<crate::storage::LauncherState>>,
    path: String,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            dismiss_suggestion(&state.data_dir, &path).map_err(crate::errors::expected)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Persisted;
    use serde_json::json;

    fn test_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/adopt-tests")
            .join(uuid::Uuid::new_v4().to_string())
    }

    fn cleanup(root: &Path) {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/adopt-tests");
        assert!(
            root.is_absolute() && root.starts_with(parent) && root.file_name().is_some(),
            "tests only delete their own fixture: {}",
            root.display()
        );
        let _ = fs::remove_dir_all(root);
    }

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Runtime::new().unwrap().block_on(future)
    }

    fn write(path: &Path, bytes: impl AsRef<[u8]>) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, bytes).unwrap();
    }

    fn write_json(path: &Path, value: &Value) {
        write(path, serde_json::to_vec_pretty(value).unwrap());
    }

    fn shown(path: &Path) -> String {
        crate::storage::display_profile_path(
            &crate::processes::configured_game_root(path).unwrap_or_else(|_| path.to_owned()),
        )
    }

    fn version_folder(game: &Path, id: &str) {
        let folder = game.join("versions").join(id);
        fs::create_dir_all(&folder).unwrap();
        if !folder.join(format!("{id}.json")).is_file() {
            write_json(&folder.join(format!("{id}.json")), &json!({ "id": id }));
        }
    }

    fn game_state(root: &Path) -> Arc<crate::storage::LauncherState> {
        let game = root.join("game");
        fs::create_dir_all(&game).unwrap();
        game_state_with_game(root, &game)
    }

    fn game_state_with_game(root: &Path, game: &Path) -> Arc<crate::storage::LauncherState> {
        let data = root.join("data");
        fs::create_dir_all(game).unwrap();
        fs::create_dir_all(&data).unwrap();
        let mut config = Config {
            game_directory: game.to_string_lossy().into_owned(),
            ..Config::default()
        };
        config.normalize_game_folders();
        Arc::new(crate::storage::LauncherState::test_fixture(
            data,
            Persisted { config, ..Default::default() },
            crate::storage::test_client(),
        ))
    }

    fn fake_install(game: PathBuf, installed: String, loader: String, loader_version: String) -> impl FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String> {
        move |deps| {
            let minecraft = deps.get("minecraft").unwrap().clone();
            version_folder(&game, &minecraft);
            if loader != "vanilla" {
                let folder = game.join("versions").join(&installed);
                fs::create_dir_all(&folder).unwrap();
                write_json(
                    &folder.join(format!("{installed}.json")),
                    &json!({
                        "id": installed,
                        "inheritsFrom": minecraft,
                        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                        "launcherMetadata": { "loader": loader, "loaderVersion": loader_version },
                        "libraries": [{ "name": format!("net.fabricmc:fabric-loader:{loader_version}") }]
                    }),
                );
            }
            Ok((installed, loader, loader_version))
        }
    }

    fn install_vanilla(game: &Path) {
        crate::modpacks::set_import_install(fake_install(game.to_owned(), "1.21.1".into(), "vanilla".into(), String::new()));
    }

    fn install_fabric(game: &Path) -> String {
        let installed = "fabric-loader-0.16.9-1.21.1".to_owned();
        crate::modpacks::set_import_install(fake_install(game.to_owned(), installed.clone(), "fabric".into(), "0.16.9".into()));
        installed
    }

    #[derive(Debug, PartialEq, Eq)]
    struct TreeEntry {
        relative: String,
        directory: bool,
        link: bool,
        size: u64,
        hash: String,
        modified_nanos: u128,
    }

    /// Content and modification time of every entry under `root`, without
    /// following links. Comparing this before and after proves read-only access.
    fn tree_digest(root: &Path) -> Vec<TreeEntry> {
        fn stamp(metadata: &fs::Metadata) -> u128 {
            metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        }
        fn walk(root: &Path, directory: &Path, out: &mut Vec<TreeEntry>) {
            let root_metadata = fs::symlink_metadata(root).unwrap();
            out.push(TreeEntry {
                relative: ".".into(),
                directory: true,
                link: false,
                size: 0,
                hash: String::new(),
                modified_nanos: stamp(&root_metadata),
            });
            for entry in fs::read_dir(directory).unwrap().flatten() {
                let path = entry.path();
                let metadata = fs::symlink_metadata(&path).unwrap();
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                let link = is_link_like(&metadata);
                if link {
                    out.push(TreeEntry { relative, directory: false, link: true, size: 0, hash: String::new(), modified_nanos: stamp(&metadata) });
                } else if metadata.is_dir() {
                    out.push(TreeEntry { relative: relative.clone(), directory: true, link: false, size: 0, hash: String::new(), modified_nanos: stamp(&metadata) });
                    walk(root, &path, out);
                } else {
                    out.push(TreeEntry {
                        relative,
                        directory: false,
                        link: false,
                        size: metadata.len(),
                        hash: instances::sha256(&path).unwrap(),
                        modified_nanos: stamp(&metadata),
                    });
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort_by(|left, right| left.relative.cmp(&right.relative));
        out
    }

    fn prism_instance(root: &Path, with_data: bool) -> PathBuf {
        let instance = root.join("PrismLauncher/instances/Adopted Prism");
        write(&instance.join("instance.cfg"), b"InstanceType=OneSix\nname=Adopted Prism\n");
        write_json(
            &instance.join("mmc-pack.json"),
            &json!({
                "formatVersion": 1,
                "components": [
                    { "uid": "net.minecraft", "version": "1.21.1" },
                    { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" }
                ]
            }),
        );
        if with_data {
            let data = instance.join(".minecraft");
            write(&data.join("mods/sodium.jar"), b"sodium");
            write(&data.join("config/settings.toml"), b"settings");
            write(&data.join("resourcepacks/pack.zip"), b"resource pack");
            write(&data.join("shaderpacks/shader.zip"), b"shader pack");
            write(&data.join("saves/World/level.dat"), b"world");
            write(&data.join("options.txt"), b"fov:0.5");
            write(&data.join("servers.dat"), b"servers");
            // Never copied: another launcher's own files and scratch data.
            write(&data.join("logs/latest.log"), b"log");
            write(&data.join("screenshots/shot.png"), b"png");
            write(&instance.join("instance.cfg.bak"), b"backup");
        }
        instance
    }

    #[test]
    fn malformed_mmc_components_have_translatable_errors() {
        let root = test_root();
        let instance = prism_instance(&root, false);
        for (components, code) in [
            (json!([]), "modpack.missingGameVersion"),
            (json!([
                { "uid": "net.minecraft", "version": "1.21.1" },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.16" },
                { "uid": "net.minecraftforge", "version": "52" }
            ]), "modpack.conflictingLoaders"),
        ] {
            write_json(&instance.join("mmc-pack.json"), &json!({ "formatVersion": 1, "components": components }));
            let error = classify_source(&instance, None).map_err(crate::errors::expected).unwrap_err();
            assert_eq!(error.code, code);
            assert!(error.params.is_empty());
        }
        cleanup(&root);
    }

    #[test]
    fn unsupported_mmc_format_has_a_translatable_error_code() {
        let root = test_root();
        let instance = prism_instance(&root, false);
        write_json(&instance.join("mmc-pack.json"), &json!({ "formatVersion": 2 }));
        let error = classify_source(&instance, None).map_err(crate::errors::expected).unwrap_err();
        assert_eq!(error.code, "modpack.unsupportedMmcFormat");
        assert!(error.params.is_empty());
        cleanup(&root);
    }

    #[test]
    fn classify_recognizes_every_supported_layout_and_the_game_folder() {
        let root = test_root();
        let prism = prism_instance(&root, true);
        let source = classify_source(&prism, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Prism);
        assert_eq!(source.label, "Adopted Prism");
        assert_eq!(source.game_version.as_deref(), Some("1.21.1"));
        assert_eq!(source.loader.as_deref(), Some("fabric"));
        assert_eq!(source.loader_version.as_deref(), Some("0.16.9"));
        assert_eq!(source.game_data_path, shown(&prism.join(".minecraft")));
        assert!(!source.requires_version);
        assert!(source.importable);

        let multimc = root.join("MultiMC/instances/Legacy");
        write(&multimc.join("instance.cfg"), b"name=Legacy\n");
        write_json(&multimc.join("mmc-pack.json"), &json!({
            "formatVersion": 1,
            "components": [{ "uid": "net.minecraft", "version": "1.20.1" }]
        }));
        write(&multimc.join("minecraft/mods/old.jar"), b"old");
        let source = classify_source(&multimc, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::MultiMc);
        assert_eq!(source.game_version.as_deref(), Some("1.20.1"));
        assert_eq!(source.loader.as_deref(), Some("vanilla"));
        assert_eq!(source.game_data_path, shown(&multimc.join("minecraft")));

        let modrinth = root.join("ModrinthApp/profiles/Fabric World");
        write_json(&modrinth.join("profile.json"), &json!({
            "name": "Fabric World",
            "metadata": { "name": "Fabric World", "game_version": "1.20.1", "loader": "fabric", "loader_version": "0.15.11" }
        }));
        let source = classify_source(&modrinth, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Modrinth);
        assert_eq!(source.game_version.as_deref(), Some("1.20.1"));
        assert_eq!(source.loader_version.as_deref(), Some("0.15.11"));
        assert!(!source.requires_version);

        // No metadata in profile.json: the app's SQLite has it, which this
        // launcher does not open, so the dialog must ask.
        let unknown = root.join("ModrinthApp/profiles/Database Only");
        write_json(&unknown.join("profile.json"), &json!({ "name": "Database Only" }));
        let source = classify_source(&unknown, None).unwrap();
        assert!(source.requires_version);
        assert!(source.importable);
        assert!(!source.empty);

        // Current Modrinth App (0.8+) writes no profile.json at all; the
        // profile folder must still be a copy import with a manual prompt.
        let current = root.join("ModrinthApp/profiles/Fabulously Optimized");
        write(&current.join("mods/sodium.jar"), b"sodium");
        write(&current.join("options.txt"), b"fov:0.5");
        let source = classify_source(&current, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Modrinth);
        assert_eq!(source.game_data_path, shown(&current));
        assert_eq!(source.path, shown(&current));
        assert!(source.requires_version, "the version and loader must be asked for");
        assert!(source.importable);
        assert!(!source.empty);

        // Legacy theseus stores the loader version as a whole object.
        let legacy = root.join("com.modrinth.theseus/profiles/Legacy Fabric");
        write_json(&legacy.join("profile.json"), &json!({
            "name": "Legacy Fabric",
            "metadata": {
                "game_version": "1.20.1",
                "loader": "fabric",
                "loader_version": { "id": "0.14.21", "url": "https://example.invalid", "stable": true }
            }
        }));
        let source = classify_source(&legacy, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Modrinth);
        assert_eq!(source.loader_version.as_deref(), Some("0.14.21"));
        assert!(!source.requires_version);

        // The caller sends only path back for a copy import.
        let source = classify_source(&prism.join(".minecraft"), None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Prism);
        assert_eq!(source.path, shown(&prism.join(".minecraft")));
        assert_eq!(source.label, "Adopted Prism");
        assert_eq!(source.game_data_path, shown(&prism.join(".minecraft")));

        let curse = root.join("curseforge/minecraft/Instances/Forge World");
        write_json(&curse.join("minecraftinstance.json"), &json!({
            "name": "Forge World",
            "gameVersion": "1.19.2",
            "baseModLoader": { "name": "forge-43.2.0", "forgeVersion": "43.2.0", "type": 1 }
        }));
        let source = classify_source(&curse, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Curseforge);
        assert_eq!(source.game_version.as_deref(), Some("1.19.2"));
        assert_eq!(source.loader.as_deref(), Some("forge"));
        assert_eq!(source.loader_version.as_deref(), Some("43.2.0"));

        // The real CurseForge Fabric shape: unique modloader key plus the
        // plain loader version in forgeVersion and a numeric type.
        let curse_fabric = root.join("curseforge/minecraft/Instances/Fabric World");
        write_json(&curse_fabric.join("minecraftinstance.json"), &json!({
            "name": "Fabric World",
            "gameVersion": "1.20.1",
            "baseModLoader": { "name": "fabric-0.15.11-1.20.1", "forgeVersion": "0.15.11", "type": 4 }
        }));
        let source = classify_source(&curse_fabric, None).unwrap();
        assert_eq!(source.loader.as_deref(), Some("fabric"));
        assert_eq!(source.loader_version.as_deref(), Some("0.15.11"));
        assert!(!source.requires_version);

        let curse_vanilla = root.join("curseforge/minecraft/Instances/Vanilla");
        write_json(&curse_vanilla.join("minecraftinstance.json"), &json!({
            "gameVersion": "1.21.4", "baseModLoader": null
        }));
        let source = classify_source(&curse_vanilla, None).unwrap();
        assert_eq!(source.loader.as_deref(), Some("vanilla"));
        assert!(!source.requires_version);

        let game = root.join("official/.minecraft");
        version_folder(&game, "1.21.1");
        let source = classify_source(&game, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::GameFolder);
        assert_eq!(source.version_count, 1);
        assert!(!source.importable);
        assert!(!source.empty);

        // The user picked the PCL installation folder, not its `.minecraft`.
        let pcl = root.join("PCL");
        write(&pcl.join("PCL.exe"), b"exe");
        version_folder(&pcl.join(".minecraft"), "1.20.1");
        let source = classify_source(&pcl, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::GameFolder);
        assert_eq!(source.path, shown(&pcl.join(".minecraft")));

        // Game data alone cannot distinguish a game root from an instance.
        let data_only = root.join("data-only");
        write(&data_only.join("mods/sodium.jar"), b"sodium");
        assert_eq!(classify_source(&data_only, None).unwrap_err(), SOURCE_UNSUPPORTED);

        let random = root.join("random");
        fs::create_dir_all(&random).unwrap();
        write(&random.join("notes.txt"), b"notes");
        assert_eq!(classify_source(&random, None).unwrap_err(), SOURCE_UNSUPPORTED);
        // An explicitly picked empty folder is still a new game folder.
        let empty = root.join("new-game-folder");
        fs::create_dir_all(&empty).unwrap();
        let source = classify_source(&empty, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::GameFolder);
        assert_eq!(source.version_count, 0);
        assert!(source.empty);
        assert_eq!(classify_source(&root.join("missing"), None).unwrap_err(), SOURCE_NOT_FOUND);
        cleanup(&root);
    }

    #[test]
    fn classify_refuses_a_source_inside_the_launcher_data_folder() {
        let root = test_root();
        let state = game_state(&root);
        let inside = state.data_dir.join("import-me");
        write_json(&inside.join("minecraftinstance.json"), &json!({ "gameVersion": "1.21.1", "baseModLoader": null }));
        assert_eq!(
            classify_source(&inside, Some(&state.data_dir)).unwrap_err(),
            SOURCE_INSIDE_DATA
        );
        // A source that contains the data folder is refused too: copying it
        // would read the launcher's own files.
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        assert_eq!(
            classify_source(&root, Some(&state.data_dir)).unwrap_err(),
            SOURCE_INSIDE_DATA
        );
        cleanup(&root);
    }

    #[test]
    fn unrecognized_instances_and_launcher_roots_are_not_game_folders() {
        let root = test_root();
        let atlauncher = root.join("ATLauncher/instances/Example");
        write_json(&atlauncher.join("instance.json"), &json!({ "name": "Example" }));
        fs::create_dir_all(atlauncher.join("mods")).unwrap();
        fs::create_dir_all(atlauncher.join("saves")).unwrap();
        let ftb = root.join(".ftba/instances/Example");
        fs::create_dir_all(ftb.join("mods")).unwrap();
        let generic_instance_data = root.join("custom-launcher/instances/Example/.minecraft");
        fs::create_dir_all(generic_instance_data.join("saves")).unwrap();
        let prism = root.join("PrismLauncher");
        write(&prism.join("prismlauncher.cfg"), b"fixture");
        for part in ["libraries", "assets", "logs"] {
            fs::create_dir(prism.join(part)).unwrap();
        }
        for path in [&atlauncher, &ftb, &generic_instance_data, &prism] {
            assert_eq!(classify_source(path, None).unwrap_err(), SOURCE_UNSUPPORTED);
            assert!(crate::path_grants::validate_game_folder_candidate(path).is_err());
        }
        // An explicitly chosen standalone game folder can live under a
        // directory named "instances" when it has real game profiles.
        let standalone = root.join("custom-launcher/instances/Standalone");
        version_folder(&standalone, "1.21.1");
        assert!(crate::path_grants::validate_game_folder_candidate(&standalone).is_ok());
        cleanup(&root);
    }

    #[test]
    fn a_game_root_without_versions_is_accepted_by_an_explicit_pick() {
        let root = test_root();
        let pruned = root.join("Games/pruned");
        fs::create_dir_all(pruned.join("saves/World")).unwrap();
        fs::create_dir_all(pruned.join("libraries/org")).unwrap();
        write(&pruned.join("launcher_profiles.json"), b"{}");
        assert!(crate::path_grants::validate_game_folder_candidate(&pruned).is_ok());
        let source = classify_source(&pruned, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::GameFolder);
        assert_eq!(source.version_count, 0);
        assert!(!source.empty);
        assert!(!source.importable);
        // A folder the save step refuses stays unsupported.
        let photos = root.join("Pictures");
        write(&photos.join("holiday.jpg"), b"jpeg");
        assert!(crate::path_grants::validate_game_folder_candidate(&photos).is_err());
        assert_eq!(classify_source(&photos, None).unwrap_err(), SOURCE_UNSUPPORTED);
        // A launcher's own install folder is not a game folder either.
        let hmcl = root.join("HMCL");
        write(&hmcl.join("HMCL-3.6.exe"), b"exe");
        fs::create_dir_all(hmcl.join("logs")).unwrap();
        assert_eq!(classify_source(&hmcl, None).unwrap_err(), SOURCE_UNSUPPORTED);
        cleanup(&root);
    }

    #[test]
    fn an_unrelated_app_db_does_not_turn_a_game_root_into_a_modrinth_profile() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        // An unrelated SQLite file grandparenting an ordinary game root.
        write(&root.join("app.db"), b"unrelated application database");
        let standalone = root.join("unrelated/game");
        version_folder(&standalone, "1.21.1");
        write(&standalone.join("mods/sodium.jar"), b"sodium");
        assert!(!modrinth_profile_location(&standalone));
        let source = classify_source(&standalone, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::GameFolder);
        // The native approval path validates the same classification.
        assert!(crate::path_grants::validate_game_folder_candidate(&standalone).is_ok());

        // A real Modrinth app keeps `app.db` beside its `profiles` folder and
        // is still refused as a writable game folder.
        let real = root.join("ModrinthApp/profiles/Real");
        write(&root.join("ModrinthApp/app.db"), b"modrinth database");
        write(&real.join("mods/sodium.jar"), b"sodium");
        assert!(modrinth_profile_location(&real));
        let source = classify_source(&real, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Modrinth);
        assert!(source.importable);
        assert_eq!(
            crate::path_grants::validate_game_folder_candidate(&real).unwrap_err().code,
            crate::errors::GAME_FOLDER_UNSUPPORTED
        );
        cleanup(&root);
    }

    #[test]
    fn a_profile_json_beside_a_game_root_does_not_make_it_foreign() {
        let root = test_root();
        // A portable setup whose parent folder holds another tool's profile.json.
        write(&root.join("MC/profile.json"), b"{\"tool\":\"unrelated\"}");
        let game = root.join("MC/.minecraft");
        version_folder(&game, "1.21.1");
        assert!(!is_foreign_instance_tree(&game));
        assert_eq!(classify_source(&game, None).unwrap().kind, LauncherSourceKind::GameFolder);
        assert!(crate::path_grants::validate_game_folder_candidate(&game).is_ok());

        // The marker on the root itself still makes it a foreign profile.
        let legacy = root.join("Legacy Pack");
        version_folder(&legacy, "1.21.1");
        write(&legacy.join("profile.json"), b"{}");
        assert!(is_foreign_instance_tree(&legacy));
        cleanup(&root);
    }

    #[test]
    fn forge_profiles_use_the_loader_version_without_the_game_prefix() {
        let root = test_root();
        let modrinth = root.join("com.modrinth.theseus/profiles/Forge");
        let curseforge = root.join("curseforge/Forge");
        write_json(&modrinth.join("profile.json"), &json!({
            "game_version": "1.20.1",
            "loader": "forge",
            "loader_version": { "id": "1.20.1-47.2.0" }
        }));
        write_json(&curseforge.join("minecraftinstance.json"), &json!({
            "gameVersion": "1.20.1",
            "baseModLoader": { "name": "forge-47.2.0", "forgeVersion": "1.20.1-47.2.0" }
        }));
        for path in [&modrinth, &curseforge] {
            let source = classify_source(path, None).unwrap();
            assert!(!source.requires_version);
            assert_eq!(source.loader.as_deref(), Some("forge"));
            assert_eq!(source.loader_version.as_deref(), Some("47.2.0"));
        }
        cleanup(&root);
    }

    #[test]
    fn scan_finds_known_game_folders_and_instances_read_only_and_bounded() {
        let root = test_root();
        let appdata = root.join("appdata");
        let userprofile = root.join("user");
        // Official
        version_folder(&appdata.join(".minecraft"), "1.21.1");
        version_folder(&appdata.join(".minecraft"), "1.20.1");
        // TLauncher legacy and root
        version_folder(&appdata.join(".tlauncher/legacy/Minecraft/game"), "1.12.2");
        // HMCL's own folder and a `.minecraft` next to it
        version_folder(&appdata.join(".hmcl/.minecraft"), "1.16.5");
        // HMCL config names two more folders (legacy and current formats)
        let hmcl_legacy = root.join("hmcl-legacy");
        version_folder(&hmcl_legacy, "1.8.9");
        let hmcl_directories = root.join("hmcl-directories");
        version_folder(&hmcl_directories, "1.17.1");
        write_json(
            &appdata.join(".hmcl/hmcl.json"),
            &json!({ "gameDir": hmcl_legacy.to_string_lossy(), "gameDirType": 1 }),
        );
        write_json(
            &appdata.join(".hmcl/config/game-directories.json"),
            &json!({ "directories": [{ "id": "fixture", "path": hmcl_directories.to_string_lossy() }] }),
        );
        // A folder with versions but no JSON profile does not count.
        fs::create_dir_all(appdata.join(".hmcl/.minecraft/versions/broken")).unwrap();
        // Prism, Modrinth (both locations) and CurseForge instances
        let prism = prism_instance(&appdata, true);
        let modrinth = appdata.join("ModrinthApp/profiles/Modern");
        write_json(&modrinth.join("profile.json"), &json!({
            "metadata": { "name": "Modern", "game_version": "1.21.1", "loader": "fabric", "loader_version": "0.16.9" }
        }));
        let legacy_modrinth = appdata.join("com.modrinth.theseus/profiles/Ancient");
        write_json(&legacy_modrinth.join("profile.json"), &json!({ "name": "Ancient" }));
        // A current Modrinth App profile has no profile.json at all.
        let current_modrinth = appdata.join("ModrinthApp/profiles/Current");
        write(&current_modrinth.join("mods/current.jar"), b"current");
        let curse = userprofile.join("curseforge/minecraft/Instances/Curse");
        write_json(&curse.join("minecraftinstance.json"), &json!({
            "name": "Curse", "gameVersion": "1.18.2", "baseModLoader": { "name": "forge-40.1.0" }
        }));
        // Not a known location: never scanned.
        version_folder(&root.join("elsewhere/.minecraft"), "1.21.1");

        let before = tree_digest(&appdata);
        let before_user = tree_digest(&userprofile);
        let mut config = Config::default();
        config.game_directory = appdata.join(".minecraft").to_string_lossy().into_owned();
        config.normalize_game_folders();
        let known = KnownLocations { appdata: Some(appdata.clone()), userprofile: Some(userprofile.clone()) };
        let suggestions = scan_launcher_sources(&config, &known, &BTreeSet::new(), Instant::now() + SCAN_TIME_LIMIT);
        assert_eq!(before, tree_digest(&appdata), "the scan never writes to the source launchers");
        assert_eq!(before_user, tree_digest(&userprofile), "the scan never writes to the user profile");

        let paths: Vec<&str> = suggestions.iter().map(|entry| entry.source.path.as_str()).collect();
        let display = |path: &Path| shown(path);
        let official = display(&appdata.join(".minecraft"));
        let tlauncher = display(&appdata.join(".tlauncher/legacy/Minecraft/game"));
        let hmcl = display(&appdata.join(".hmcl/.minecraft"));
        let legacy = display(&hmcl_legacy);
        let directories = display(&hmcl_directories);
        let elsewhere = display(&root.join("elsewhere/.minecraft"));
        assert!(!paths.contains(&official.as_str()), "a configured folder is not suggested again");
        for wanted in [tlauncher.as_str(), hmcl.as_str(), legacy.as_str(), directories.as_str()] {
            let found = suggestions.iter().find(|entry| entry.source.path == wanted).unwrap_or_else(|| panic!("missing {wanted}: {paths:?}"));
            assert_eq!(found.source.kind, LauncherSourceKind::GameFolder);
            assert_eq!(found.source.version_count, 1, "{wanted}");
        }
        for unwanted in [elsewhere.as_str()] {
            assert!(!paths.contains(&unwanted), "only known locations are scanned");
        }
        let prism_entry = suggestions.iter().find(|entry| entry.source.path == display(&prism)).unwrap();
        assert_eq!(prism_entry.source.kind, LauncherSourceKind::Prism);
        assert_eq!(prism_entry.origin, "prism");
        assert_eq!(prism_entry.source.game_version.as_deref(), Some("1.21.1"));
        for wanted in [display(&modrinth), display(&legacy_modrinth), display(&curse)] {
            let found = suggestions.iter().find(|entry| entry.source.path == wanted).unwrap_or_else(|| panic!("missing {wanted}: {paths:?}"));
            assert!(found.source.importable);
        }
        let current_entry = suggestions
            .iter()
            .find(|entry| entry.source.path == display(&current_modrinth))
            .unwrap_or_else(|| panic!("current Modrinth profile missing: {paths:?}"));
        assert_eq!(current_entry.source.kind, LauncherSourceKind::Modrinth);
        assert!(current_entry.source.requires_version);
        assert!(current_entry.source.importable);
        // Dismissal hides one, and an expired deadline yields no suggestions.
        let mut dismissed = BTreeSet::new();
        dismissed.insert(suggestion_key(&hmcl_legacy));
        let after = scan_launcher_sources(&config, &known, &dismissed, Instant::now() + SCAN_TIME_LIMIT);
        assert!(!after.iter().any(|entry| entry.source.path == legacy));
        let expired = scan_launcher_sources(&config, &known, &BTreeSet::new(), Instant::now() - Duration::from_secs(1));
        assert!(expired.is_empty(), "the scan deadline bounds the work");
        assert_eq!(before, tree_digest(&appdata));
        cleanup(&root);
    }

    #[test]
    fn scan_omits_an_instance_that_overlaps_a_configured_game_folder() {
        let root = test_root();
        let appdata = root.join("appdata");
        let source = prism_instance(&appdata, true);
        let known = KnownLocations { appdata: Some(appdata), userprofile: None };
        for game in [source.join(".minecraft"), source.parent().unwrap().to_owned()] {
            let config = Config {
                game_directory: shown(&game),
                ..Config::default()
            };
            let suggestions = scan_launcher_sources(
                &config, &known, &BTreeSet::new(), Instant::now() + SCAN_TIME_LIMIT,
            );
            assert!(!suggestions.iter().any(|entry| entry.source.path == shown(&source)));
        }
        cleanup(&root);
    }

    #[test]
    fn discovered_folders_do_not_authorize_writes() {
        let root = test_root();
        let appdata = root.join("appdata");
        let game = appdata.join(".minecraft");
        version_folder(&game, "1.21.1");
        let instance = prism_instance(&appdata, true);
        let known = KnownLocations { appdata: Some(appdata), userprofile: None };
        let suggestions = scan_launcher_sources(
            &Config::default(), &known, &BTreeSet::new(), Instant::now() + SCAN_TIME_LIMIT,
        );
        assert!(suggestions.iter().any(|entry| entry.source.path == shown(&game)));
        let grants = PathGrants::default();
        grant_launcher_suggestions(&grants, &suggestions, "main").unwrap();
        assert!(grants.consume_labeled(PathUse::GameDirectory, &shown(&game), "main").is_err());
        assert!(grants.consume_labeled(PathUse::GameDirectory, &shown(&instance), "main").is_err());
        assert!(grants.consume_labeled(PathUse::LauncherSource, &shown(&instance), "main").is_ok());
        cleanup(&root);
    }

    #[test]
    fn dismissed_suggestions_persist_in_the_launcher_data_folder_only() {
        let root = test_root();
        let state = game_state(&root);
        let source = prism_instance(&root, false);
        let key = suggestion_key(&source);
        let before = tree_digest(&source);
        dismiss_suggestion(&state.data_dir, &crate::storage::display_profile_path(&source)).unwrap();
        assert!(load_dismissed(&state.data_dir).contains(&key));
        assert_eq!(before, tree_digest(&source), "dismissing never writes the source");
        // Reloading the state file keeps the dismissal.
        let reloaded = load_dismissed(&state.data_dir);
        assert!(reloaded.contains(&suggestion_key(&source)));
        // Corrupt state is ignored instead of failing the whole scan.
        write(&state.data_dir.join(SOURCE_STATE_FILE), b"not json");
        assert!(load_dismissed(&state.data_dir).is_empty());
        cleanup(&root);
    }

    #[test]
    fn concurrent_dismissals_are_all_saved() {
        let root = test_root();
        fs::create_dir_all(&root).unwrap();
        let barrier = std::sync::Barrier::new(16);
        std::thread::scope(|scope| {
            for index in 0..16 {
                let root = &root;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    dismiss_suggestion(root, &format!("C:/test/source-{index}")).unwrap();
                });
            }
        });
        assert_eq!(load_dismissed(&root).len(), 16);
        cleanup(&root);
    }

    #[test]
    fn failed_dismissal_removes_the_temporary_file() {
        let root = test_root();
        fs::create_dir_all(root.join(SOURCE_STATE_FILE)).unwrap();
        let failure = dismiss_suggestion(&root, "C:/test/source").unwrap_err();
        let error = crate::errors::expected(failure);
        assert_eq!(error.code, crate::errors::LAUNCHER_SOURCE_DISMISS_FAILED);
        let reason = error.params["reason"].as_str().unwrap();
        assert!(!reason.is_empty());
        assert!(!reason.contains(SOURCE_UNAVAILABLE_PREFIX), "{reason}");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        cleanup(&root);
    }

    #[test]
    fn sparse_import_is_isolated_even_without_a_registration() {
        let root = test_root();
        let state = game_state(&root);
        let game = root.join("game");
        let source = prism_instance(&root, false);
        let data = source.join(".minecraft");
        write(&game.join("saves/shared/level.dat"), b"shared");
        write(&data.join("servers.dat"), b"servers");
        fs::create_dir_all(data.join("mods")).unwrap();
        fs::create_dir_all(data.join("saves")).unwrap();
        install_fabric(&game);
        let result = block_on(import_launcher_source_inner(
            None, &state, &source, None, None, None, None,
        )).unwrap();
        let id = &result.instance.version_id;
        let (isolated, directory) = instances::decide_version_isolation(&game, id, false).unwrap();
        assert!(isolated);
        assert!(directory.join("mods").is_dir() && directory.join("saves").is_dir());
        assert_eq!(fs::read(directory.join("servers.dat")).unwrap(), b"servers");
        cleanup(&root);
    }

    #[test]
    fn failed_data_folder_probe_does_not_fall_back_to_the_instance_root() {
        let root = test_root();
        assert_eq!(prism_data_root(&root).unwrap(), root);
        let error = prism_data_root(&root.join("invalid\0path")).unwrap_err();
        assert!(error.starts_with(SOURCE_UNAVAILABLE_PREFIX) && error.contains(".minecraft"), "{error}");
    }

    #[cfg(windows)]
    #[test]
    fn locked_source_file_stops_import_with_its_path_before_install() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = test_root();
        let state = game_state(&root);
        let source = prism_instance(&root, true);
        let path = source.join(".minecraft/servers.dat");
        let locked = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        crate::modpacks::set_import_install(|_| panic!("an unreadable source reached installation"));
        let error = block_on(import_launcher_source_inner(
            None, &state, &source, None, None, None, None,
        )).unwrap_err();
        assert!(error.starts_with(SOURCE_UNAVAILABLE_PREFIX) && error.contains("servers.dat"), "{error}");
        drop(locked);
        cleanup(&root);
    }

    #[test]
    fn imported_name_keeps_semicolons_only_in_the_display_name() {
        let root = test_root();
        let state = game_state(&root);
        let source = prism_instance(&root, false);
        let game = root.join("game");
        fs::create_dir_all(game.join("versions/Pack-Old")).unwrap();
        install_fabric(&game);
        let result = block_on(import_launcher_source_inner(
            None, &state, &source, Some("Pack;Old".into()), None, None, None,
        )).unwrap();
        assert_eq!(result.instance.name, "Pack;Old");
        assert_eq!(result.instance.version_id, "Pack-Old-2");
        cleanup(&root);
    }

    #[test]
    fn repeated_import_of_a_long_name_leaves_room_for_the_profile_and_suffix() {
        let root = test_root();
        let state = game_state(&root);
        let source = prism_instance(&root, false);
        let game = root.join("game");
        let name = "材".repeat(52);
        for suffix in ["", "-2"] {
            install_fabric(&game);
            let result = block_on(import_launcher_source_inner(
                None, &state, &source, Some(name.clone()), None, None, None,
            )).unwrap();
            assert_eq!(result.instance.name, name);
            let id = result.instance.version_id;
            assert!(id.starts_with('材') && id.ends_with(suffix), "{id}");
            let profile = format!("{id}.json");
            assert!(profile.len() <= 160 && game.join("versions").join(id).join(profile).is_file());
        }
        cleanup(&root);
    }

    #[test]
    fn import_copies_the_picked_multimc_data_folder_when_both_exist() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let instance = prism_instance(&root, true);
        let picked = instance.join("minecraft");
        write(&picked.join("saves/World/level.dat"), b"picked");
        let inspected = classify_source(&picked, Some(&state.data_dir)).unwrap();
        assert_eq!(inspected.game_data_path, shown(&picked));
        install_fabric(&game);
        let result = block_on(import_launcher_source_inner(
            None, &state, Path::new(&inspected.path), None, None, None, None,
        )).unwrap();
        let folder = game.join("versions").join(result.instance.version_id);
        assert_eq!(fs::read(folder.join("saves/World/level.dat")).unwrap(), b"picked");
        assert_eq!(result.copied_files, 1);
        assert_eq!(inspected.path, shown(&picked));
        cleanup(&root);
    }

    #[test]
    fn import_copies_only_game_data_and_never_changes_the_source() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let source = prism_instance(&root, true);
        let before = tree_digest(&source);
        let installed = install_fabric(&game);
        let result = block_on(import_launcher_source_inner(
            None,
            &state,
            &source,
            None,
            None,
            None,
            None,
        ))
        .unwrap();
        assert_eq!(tree_digest(&source), before, "the source tree is untouched, including mtimes");
        assert_eq!(result.instance.version_id, "Adopted Prism");
        assert_eq!(result.instance.name, "Adopted Prism");
        assert_eq!(result.instance.loader, "fabric");
        assert_eq!(result.instance.loader_version, "0.16.9");
        assert_eq!(result.instance.game_folder, game.to_string_lossy());
        assert!(result.instance.isolated);
        assert_eq!(result.instance.derived_from.as_deref(), Some(installed.as_str()));
        assert_eq!(result.copied_files, 7);
        let folder = game.join("versions/Adopted Prism");
        for relative in [
            "mods/sodium.jar",
            "config/settings.toml",
            "resourcepacks/pack.zip",
            "shaderpacks/shader.zip",
            "saves/World/level.dat",
            "options.txt",
            "servers.dat",
        ] {
            assert!(folder.join(relative).is_file(), "{relative}");
        }
        assert!(!folder.join("logs").exists(), "logs are not part of the copy");
        assert!(!folder.join("screenshots").exists());
        assert!(!folder.join("instance.cfg").exists(), "the source launcher's files are not copied");
        assert_eq!(fs::read(folder.join("mods/sodium.jar")).unwrap(), b"sodium");
        let profile: Value = serde_json::from_slice(&fs::read(folder.join("Adopted Prism.json")).unwrap()).unwrap();
        assert_eq!(profile["id"], "Adopted Prism");
        assert_eq!(profile["inheritsFrom"], "1.21.1");
        assert!(instances::profile_is_owned(&state.snapshot().unwrap(), &folder.join("Adopted Prism.json")));
        assert_eq!(state.snapshot().unwrap().instances.len(), 1);
        // The loader folder the fake install created is visible on disk but
        // hidden behind the imported instance in the list.
        assert_eq!(instances::visible_instances(&state.snapshot().unwrap()).len(), 1);

        // Importing again gives a unique folder and leaves the first alone.
        install_vanilla(&game);
        let second = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
        assert_eq!(second.instance.version_id, "Adopted Prism-2");
        assert!(game.join("versions/Adopted Prism-2/mods/sodium.jar").is_file());
        assert_eq!(fs::read(game.join("versions/Adopted Prism/mods/sodium.jar")).unwrap(), b"sodium");
        assert_eq!(tree_digest(&source), before);
        cleanup(&root);
    }

    #[test]
    fn import_skips_unsupported_names_and_keeps_the_other_files() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let source = prism_instance(&root, true);
        let filename = format!("{}.zip", "\u{6750}".repeat(60));
        let relative = PathBuf::from("resourcepacks").join(filename);
        write(&source.join(".minecraft").join(&relative), b"long filename");
        let before = tree_digest(&source);
        install_fabric(&game);

        let result = block_on(import_launcher_source_inner(
            None, &state, &source, None, None, None, None,
        )).unwrap();
        let imported = game.join("versions").join(&result.instance.version_id);
        assert!(result.warnings.contains(&"unsupportedNamesSkipped".to_owned()));
        assert_eq!(fs::read(imported.join("resourcepacks/pack.zip")).unwrap(), b"resource pack");
        assert!(!imported.join(relative).exists());
        assert_eq!(tree_digest(&source), before);
        cleanup(&root);
    }

    #[test]
    fn import_uses_the_requested_name_and_manual_modrinth_fields() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let source = root.join("ModrinthApp/profiles/Database Only");
        write_json(&source.join("profile.json"), &json!({ "name": "Database Only" }));
        write(&source.join("mods/a.jar"), b"a");
        // Without overrides the command asks for the version; nothing is copied.
        let error = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap_err();
        assert_eq!(error, SOURCE_REQUIRES_VERSION);
        assert!(!game.join("versions").exists() || fs::read_dir(game.join("versions")).unwrap().next().is_none());

        install_vanilla(&game);
        let result = block_on(import_launcher_source_inner(
            None,
            &state,
            &source,
            Some("Manual Import".into()),
            Some("1.21.1".into()),
            Some("vanilla".into()),
            None,
        ))
        .unwrap();
        assert_eq!(result.instance.version_id, "Manual Import");
        assert_eq!(result.instance.name, "Manual Import");
        assert_eq!(state.snapshot().unwrap().config.game_directory, game.to_string_lossy());
        assert_eq!(fs::read(game.join("versions/Manual Import/mods/a.jar")).unwrap(), b"a");
        cleanup(&root);
    }

    #[test]
    fn import_never_follows_a_link_out_of_the_source() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let source = prism_instance(&root, true);
        let outside = root.join("outside");
        write(&outside.join("mods/evil.jar"), b"outside bytes");
        let link = source.join(".minecraft/mods/linked");
        let linked = make_directory_link(&link, &outside);
        if !linked {
            // Creating a junction may be unavailable in a constrained runner;
            // classification still covers the normal case.
            cleanup(&root);
            return;
        }
        let before = tree_digest(&source);
        install_vanilla(&game);
        let result = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
        assert_eq!(tree_digest(&source), before);
        assert!(!game.join("versions/Adopted Prism/mods/evil.jar").exists());
        assert!(!game.join("versions/Adopted Prism/mods/linked").exists());
        assert_eq!(fs::read(outside.join("mods/evil.jar")).unwrap(), b"outside bytes");
        assert!(result.warnings.iter().any(|warning| warning == "linksSkipped"));
        cleanup(&root);
    }

    #[test]
    fn import_reports_components_the_other_launcher_cannot_carry_over() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let source = prism_instance(&root, false);
        write_json(
            &source.join("mmc-pack.json"),
            &json!({
                "formatVersion": 1,
                "components": [
                    { "uid": "net.minecraft", "version": "1.21.1" },
                    { "uid": "optifine", "version": "HD_U_I6" }
                ]
            }),
        );
        write(&source.join(".minecraft/mods/sodium.jar"), b"sodium");
        let before = tree_digest(&source);
        install_vanilla(&game);
        let result = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
        assert_eq!(tree_digest(&source), before);
        assert!(result.warnings.iter().any(|warning| warning == "unsupportedComponents"));
        cleanup(&root);
    }

    #[test]
    fn an_install_root_on_or_inside_the_source_is_refused_before_any_write() {
        let root = test_root();
        let source = prism_instance(&root, true);
        let state = game_state_with_game(&root, &source);
        let before = tree_digest(&source);
        let error = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None))
            .unwrap_err();
        assert_eq!(error, "launcherSource.overlapsGameFolder");
        assert_eq!(tree_digest(&source), before, "the source tree was not written");
        assert!(!source.join("versions").exists(), "no client or loader was installed into the source");
        drop(state);

        // A picked Prism data folder refers to the enclosing instance. Writes
        // to a sibling folder inside that instance are also out of bounds.
        let sibling = source.join("other-game");
        let state = game_state_with_game(&root, &sibling);
        let before = tree_digest(&source);
        let error = block_on(import_launcher_source_inner(
            None, &state, &source.join(".minecraft"), None, None, None, None,
        ))
        .unwrap_err();
        assert_eq!(error, "launcherSource.overlapsGameFolder");
        assert_eq!(tree_digest(&source), before);
        cleanup(&root);
    }

    #[test]
    fn a_file_swapped_for_a_link_after_inventory_is_refused_before_copying() {
        let root = test_root();
        let state = game_state(&root);
        let source = prism_instance(&root, true);
        let data = source.join(".minecraft");
        let inventory = inventory_source(&data, None).unwrap();
        let outside = root.join("outside.jar");
        write(&outside, b"outside bytes");
        let target = data.join("mods/sodium.jar");
        fs::remove_file(&target).unwrap();
        if !make_file_link(&target, &outside) {
            // File symlinks may require Developer Mode on Windows.
            cleanup(&root);
            return;
        }
        let stage = root.join("stage");
        fs::create_dir_all(&stage).unwrap();
        let progress = ImportProgress::new(None, "test");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _runtime = runtime.enter();
        let error = copy_source_files(&state, &data, &stage, &inventory.files, inventory.bytes, &progress)
            .unwrap_err();
        assert_eq!(error, SOURCE_LINKS);
        assert!(!stage.join("mods/sodium.jar").exists(), "nothing from the link target may reach the stage");
        cleanup(&root);
    }

    #[test]
    fn opening_a_link_as_a_regular_file_refuses_it() {
        let root = test_root();
        let outside_file = root.join("outside.jar");
        write(&outside_file, b"outside bytes");
        let file_link = root.join("file-link.jar");
        if make_file_link(&file_link, &outside_file) {
            // The link metadata is refused by the handle check itself, before
            // the platform-dependent open path is involved.
            let metadata = fs::symlink_metadata(&file_link).unwrap();
            assert!(is_link_like(&metadata), "the fixture must be the link, not its target");
            assert_eq!(opened_handle_is_regular(&metadata).unwrap_err(), SOURCE_LINKS);
            assert_eq!(open_regular(&file_link).unwrap_err(), SOURCE_LINKS);
        }
        let target_dir = root.join("directory");
        fs::create_dir(&target_dir).unwrap();
        assert!(open_regular(&target_dir).unwrap_err().starts_with(SOURCE_UNAVAILABLE_PREFIX));
        let directory_link = root.join("directory-link");
        assert!(make_directory_link(&directory_link, &target_dir));
        // Windows junctions are reparse points; Unix directory symlinks are
        // links too. The handle check refuses both, which keeps the Windows
        // junction case covered when file symlinks are unavailable.
        let metadata = fs::symlink_metadata(&directory_link).unwrap();
        assert!(is_link_like(&metadata), "a directory link is a link on every platform");
        assert_eq!(opened_handle_is_regular(&metadata).unwrap_err(), SOURCE_LINKS);
        assert_eq!(open_regular(&directory_link).unwrap_err(), SOURCE_LINKS);

        // Exercise the opened-handle check on every platform. The ordinary
        // path passes the Unix precheck, then the handle metadata is swapped
        // for the link so only the handle check can refuse it.
        let ordinary = root.join("ordinary.jar");
        write(&ordinary, b"ordinary bytes");
        OPENED_HANDLE_PATH.with(|slot| *slot.borrow_mut() = Some(directory_link.clone()));
        assert_eq!(open_regular(&ordinary).unwrap_err(), SOURCE_LINKS);
        cleanup(&root);
    }

    #[test]
    fn a_consumed_source_grant_is_restored_after_a_failed_attempt() {
        let root = test_root();
        let source = prism_instance(&root, false);
        let path = shown(&source);
        let grants = PathGrants::default();
        grants.restore_labeled(PathUse::LauncherSource, PathBuf::from(&path), "main");
        let (purpose, resolved) = take_import_grant(&grants, &path, "main").unwrap();
        assert_eq!(purpose, PathUse::LauncherSource);
        // The first attempt used the grant.
        assert!(take_import_grant(&grants, &path, "main").is_err());
        // The failure path gives it back, and the retry is accepted.
        restore_import_grant(&grants, purpose, resolved, "main");
        assert_eq!(take_import_grant(&grants, &path, "main").unwrap().0, PathUse::LauncherSource);

        // A folder picked through the game-folder picker works too.
        let grants = PathGrants::default();
        grants.restore_labeled(PathUse::GameDirectory, PathBuf::from(&path), "main");
        assert_eq!(
            take_import_grant(&grants, &path, "main").unwrap().0,
            PathUse::GameDirectory
        );
        cleanup(&root);
    }

    #[test]
    fn importing_without_a_live_source_grant_uses_native_confirmation() {
        let root = test_root();
        let source = prism_instance(&root, false);
        let path = shown(&source);
        let grants = PathGrants::default();

        let approved = block_on(authorize_import_path(
            &grants, &path, "main", async { Ok(resolve_root(&source).unwrap()) },
        ))
        .unwrap();
        assert_eq!(approved, (PathUse::LauncherSource, resolve_root(&source).unwrap()));
        let denied = block_on(authorize_import_path(&grants, &path, "main", async {
            Err(AppError::new("storage.pathAuthorizationRequired"))
        }));
        assert_eq!(denied.unwrap_err().code, "storage.pathAuthorizationRequired");

        grants.grant_launcher_sources(&[resolve_root(&source).unwrap()], "main").unwrap();
        let existing = block_on(authorize_import_path(
            &grants, &path, "main", async { panic!("an existing grant needs no native confirmation") },
        ))
        .unwrap();
        assert_eq!(existing, approved);
        cleanup(&root);
    }

    #[test]
    fn automatic_scan_skips_a_linked_versions_directory() {
        let root = test_root();
        let game = root.join(".minecraft");
        let other = root.join("other");
        fs::create_dir_all(&game).unwrap();
        version_folder(&other, "1.21.1");
        if make_directory_link(&game.join("versions"), &other.join("versions")) {
            assert_eq!(count_version_folders(&other, Instant::now() + SCAN_TIME_LIMIT), 1);
            assert_eq!(count_version_folders(&game, Instant::now() + SCAN_TIME_LIMIT), 0);
        }
        cleanup(&root);
    }

    #[test]
    fn automatic_scan_drops_network_paths_and_caps_hmcl_directories() {
        let root = test_root();
        #[cfg(windows)]
        {
            assert!(absolute_string(r"\\server\share\mc").is_none(), "UNC paths are not probed");
            assert!(absolute_string(r"\\?\UNC\server\share\mc").is_none(), "verbatim UNC paths are not probed");
            assert!(absolute_string(r"\\.\pipe\minecraft").is_none(), "device paths are not probed");
        }
        let local = root.join("local-game");
        fs::create_dir_all(&local).unwrap();
        assert_eq!(absolute_string(&local.to_string_lossy()), Some(local.clone()));

        let appdata = root.join("appdata");
        let mut directories = Vec::new();
        for index in 0..40 {
            let path = root.join(format!("hmcl-{index}"));
            fs::create_dir_all(&path).unwrap();
            let entry = json!({ "path": path.to_string_lossy() });
            directories.push(entry.clone());
            directories.push(entry);
        }
        write_json(
            &appdata.join(".hmcl/hmcl.json"),
            &json!({ "gameDirectories": directories }),
        );
        let found = hmcl_config_game_dirs(&appdata, Instant::now() + SCAN_TIME_LIMIT);
        assert!(found.len() <= MAX_HMCL_DIRECTORIES, "the config cannot add unbounded work");
        let unique: BTreeSet<String> = found.iter().map(|path| suggestion_key(path)).collect();
        assert_eq!(unique.len(), found.len(), "the collected paths are deduplicated");
        cleanup(&root);
    }

    fn make_file_link(link: &Path, target: &Path) -> bool {
        #[cfg(windows)]
        {
            return std::os::windows::fs::symlink_file(target, link).is_ok();
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    #[test]
    fn import_refuses_a_game_folder_and_a_source_in_the_data_folder() {
        let root = test_root();
        let state = game_state(&root);
        let game = root.join("ordinary-game");
        version_folder(&game, "1.21.1");
        let error = block_on(import_launcher_source_inner(None, &state, &game, None, None, None, None)).unwrap_err();
        assert_eq!(error, SOURCE_NOT_INSTANCE);

        let inside = state.data_dir.join("inside");
        write_json(&inside.join("minecraftinstance.json"), &json!({ "gameVersion": "1.21.1" }));
        let error = block_on(import_launcher_source_inner(None, &state, &inside, None, None, None, None)).unwrap_err();
        assert_eq!(error, SOURCE_INSIDE_DATA);
        cleanup(&root);
    }

    #[test]
    fn free_space_shortfall_is_refused_before_a_copy() {
        let mib = 1024 * 1024;
        assert!(require_import_space(10 * mib, None).is_ok(), "unknown free space proceeds");
        assert!(require_import_space(10 * mib, Some(10 * mib + IMPORT_SPACE_RESERVE)).is_ok());
        let error = require_import_space(10 * mib, Some(10 * mib)).unwrap_err();
        let (needed, available) = error.strip_prefix(SOURCE_NO_SPACE_PREFIX).unwrap().split_once('\t').unwrap();
        assert!(needed.parse::<u64>().unwrap() > 10 * mib);
        assert_eq!(available, (10 * mib).to_string());
    }

    #[test]
    fn curseforge_and_multimc_loaders_are_parsed_without_running_their_launcher() {
        for (name, kind, version) in [
            ("forge-43.2.0", "forge", Some("43.2.0")),
            ("fabric-0.15.11-1.20.1", "fabric", Some("0.15.11")),
            ("quilt-0.26.0-1.20.1", "quilt", Some("0.26.0")),
            ("neoforge-1.20.1-47.1.106", "neoforge", Some("47.1.106")),
            ("neoforge-21.1.133", "neoforge", Some("21.1.133")),
        ] {
            assert_eq!(
                curseforge_loader(&json!({ "name": name }), Some("1.20.1")),
                Some((kind.into(), version.map(str::to_owned)))
            );
        }
        assert_eq!(
            curseforge_loader(&json!({ "name": "fabric-0.15.11-1.20.1", "forgeVersion": "0.15.11", "type": 4 }), Some("1.20.1")),
            Some(("fabric".into(), Some("0.15.11".into())))
        );
        assert_eq!(
            curseforge_loader(&json!({ "name": "Unknown", "forgeVersion": "0.15.11", "type": 4 }), None),
            Some(("fabric".into(), Some("0.15.11".into())))
        );
        assert_eq!(
            curseforge_loader(&json!({ "type": 6 }), Some("1.20.1")),
            Some(("neoforge".into(), None))
        );
        assert_eq!(
            curseforge_loader(&Value::Null, None),
            Some(("vanilla".into(), None))
        );
        assert_eq!(curseforge_loader(&json!({ "name": "unknown" }), None), None);
    }

    #[test]
    fn large_launcher_manifests_are_read_without_the_one_mib_cap() {
        let root = test_root();
        // Real CurseForge files carry an installedAddons record per mod and
        // routinely exceed 1 MiB. Unknown members must be skipped, not read.
        let mut installed = Vec::new();
        for index in 0..12_000 {
            installed.push(json!({
                "addonID": index,
                "installedFile": {
                    "fileName": format!("mod-{index}.jar"),
                    "fingerprint": index,
                    "modules": [{ "foldername": "mods", "fingerprint": index }]
                }
            }));
        }
        let curse = root.join("curseforge/minecraft/Instances/Big");
        write_json(&curse.join("minecraftinstance.json"), &json!({
            "name": "Big Pack",
            "gameVersion": "1.20.1",
            "baseModLoader": { "name": "fabric-0.15.11-1.20.1", "forgeVersion": "0.15.11", "type": 4 },
            "installedAddons": installed
        }));
        let bytes = fs::metadata(curse.join("minecraftinstance.json")).unwrap().len();
        assert!(bytes > MAX_PROFILE_BYTES, "fixture must exceed the old cap ({bytes} bytes)");
        let source = classify_source(&curse, None).unwrap();
        assert_eq!(source.label, "Big Pack");
        assert_eq!(source.loader_version.as_deref(), Some("0.15.11"));
        assert!(!source.requires_version);

        let modrinth = root.join("ModrinthApp/profiles/Big Profile");
        write_json(&modrinth.join("profile.json"), &json!({
            "name": "Big Profile",
            "metadata": { "game_version": "1.20.1", "loader": "fabric", "loader_version": "0.15.11" },
            "projects": (0..12_000).map(|index| json!({ "id": format!("project-{index}"), "slug": "x".repeat(80) })).collect::<Vec<_>>()
        }));
        let bytes = fs::metadata(modrinth.join("profile.json")).unwrap().len();
        assert!(bytes > MAX_PROFILE_BYTES, "fixture must exceed the old cap ({bytes} bytes)");
        let source = classify_source(&modrinth, None).unwrap();
        assert_eq!(source.label, "Big Profile");
        assert_eq!(source.game_version.as_deref(), Some("1.20.1"));
        cleanup(&root);
    }

    #[test]
    fn a_malformed_or_oversized_manifest_falls_back_to_a_manual_import() {
        let root = test_root();
        let curse = root.join("curseforge/minecraft/Instances/Corrupt");
        write(&curse.join("minecraftinstance.json"), b"{ not json");
        let source = classify_source(&curse, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Curseforge);
        assert!(source.requires_version);
        assert!(source.importable);

        let modrinth = root.join("ModrinthApp/profiles/Corrupt");
        write(&modrinth.join("profile.json"), b"{ not json");
        let source = classify_source(&modrinth, None).unwrap();
        assert_eq!(source.kind, LauncherSourceKind::Modrinth);
        assert!(source.requires_version);
        assert!(source.importable);
        cleanup(&root);
    }

    fn make_directory_link(link: &Path, target: &Path) -> bool {
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_dir(target, link).is_ok() {
                return true;
            }
            let status = std::process::Command::new("cmd")
                .arg("/D")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(shown(link))
                .arg(shown(target))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            return status.is_ok_and(|status| status.success());
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    #[test]
    fn a_source_reached_through_a_junction_is_resolved_before_it_is_read() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let source = prism_instance(&root, true);
        let link = root.join("junction-to-fixture");
        if !make_directory_link(&link, &root) {
            cleanup(&root);
            return;
        }
        let via_link = link.join("PrismLauncher/instances/Adopted Prism");
        let before = tree_digest(&source);
        install_vanilla(&game);
        let result = block_on(import_launcher_source_inner(None, &state, &via_link, None, None, None, None)).unwrap();
        assert_eq!(result.instance.version_id, "Adopted Prism");
        assert_eq!(tree_digest(&source), before);
        assert!(game.join("versions/Adopted Prism/mods/sodium.jar").is_file());
        cleanup(&root);
    }

    #[test]
    fn a_long_source_path_imports_without_being_truncated() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let mut deep = root.join("long");
        for index in 0..5 {
            deep = deep.join(format!("segment-{index}-{}", "x".repeat(40)));
        }
        let source = deep.join("PrismLauncher/instances/Adopted Prism");
        write(&source.join("instance.cfg"), b"name=Long\n");
        write_json(
            &source.join("mmc-pack.json"),
            &json!({
                "formatVersion": 1,
                "components": [{ "uid": "net.minecraft", "version": "1.21.1" }]
            }),
        );
        write(&source.join(".minecraft/mods/long.jar"), b"long");
        if source.to_string_lossy().chars().count() <= 260 {
            // The fixture is expected to exercise the long-path handling.
            assert!(source.to_string_lossy().chars().count() > 200);
        }
        install_vanilla(&game);
        let result = block_on(import_launcher_source_inner(None, &state, &source, None, None, None, None)).unwrap();
        assert_eq!(result.instance.version_id, "Long");
        assert!(game.join("versions/Long/mods/long.jar").is_file());
        cleanup(&root);
    }

    #[test]
    fn a_second_profile_preserves_the_active_adoption_stage() {
        let root = test_root();
        let game = root.join("game");
        let observer = game_state_with_game(&root.join("other-profile"), &game);
        let mut copy = import_staging_directory(&game).unwrap();
        let path = copy.path().to_owned();
        fs::write(path.join("options.txt"), b"staged").unwrap();
        crate::instances::make_directory_old(&path);
        crate::modpacks::cleanup_stale_pack_staging(&observer);
        assert_eq!(fs::read(path.join("options.txt")).unwrap(), b"staged");
        copy.preserve();
        drop(copy);
        crate::modpacks::cleanup_stale_pack_staging(&observer);
        assert!(!path.exists());
        drop(observer);
        cleanup(&root);
    }

    #[test]
    fn a_cancelled_import_leaves_no_instance_or_staging_folder() {
        let root = test_root();
        let state = game_state(&root);
        let game = PathBuf::from(&state.snapshot().unwrap().config.game_directory);
        let source = prism_instance(&root, true);
        let before = tree_digest(&source);
        let task = state.control.begin("launcher-import", &source.to_string_lossy(), "Import").unwrap();
        state.control.cancel(&task);
        install_vanilla(&game);
        let error = block_on(import_launcher_source_inner(
            None,
            &state,
            &source,
            None,
            None,
            None,
            None,
        ))
        .unwrap_err();
        assert_eq!(error, crate::downloads::CANCELLED);
        assert!(state.snapshot().unwrap().instances.is_empty());
        assert!(!game.join("versions/Adopted Prism").exists());
        let staging = game.join(crate::modpacks::PACK_STAGING_DIRECTORY);
        assert!(
            !staging.exists() || fs::read_dir(&staging).unwrap().next().is_none(),
            "a cancelled import leaves no staging folder"
        );
        assert_eq!(tree_digest(&source), before);
        cleanup(&root);
    }

    #[test]
    fn scan_and_import_commands_are_bounded_and_hold_the_operation_lock() {
        // Normalise line endings: a checkout may use CRLF, and the splits below look for LF.
        let source_text = include_str!("adopt.rs").replace("\r\n", "\n");
        let source = source_text.as_str();
        let (_, scan) = source.split_once("pub async fn list_launcher_sources(").unwrap();
        let (scan, _) = scan.split_once("\n}").unwrap();
        assert!(scan.contains("spawn_blocking"), "the scan runs off the UI thread");
        assert!(scan.contains("Instant::now() + SCAN_TIME_LIMIT"), "the scan is time limited");
        // Instance classification shares the scan's deadline instead of
        // starting a fresh two-second budget for every candidate.
        let scan_loop = source.split_once("pub(crate) fn scan_launcher_sources(").unwrap().1;
        assert!(scan_loop.contains("classify_resolved(&root, deadline)"));
        assert!(scan_loop.contains("if already_listed(&root)"));
        let (_, import) = source.split_once("pub async fn import_launcher_instance(").unwrap();
        let (import, _) = import.split_once("\n}").unwrap();
        let lock = import.find("state.operation.lock().await").expect("the import holds the operation lock");
        let begin = import.find(".begin(").expect("the import joins the downloads queue");
        assert!(lock < begin);
        assert!(import.contains("import_launcher_source_inner("));
        // A failed attempt gives the source grant back so the same choice can
        // be retried without closing and reopening the dialog.
        let restore = import.find("restore_import_grant(&grants, purpose, resolved").expect("a failure restores the grant");
        let finish = import.find("result.map_err(crate::errors::expected)").unwrap();
        assert!(restore < finish);

        // The overlap refusal happens before create_dir_all/install, and the
        // free-space check runs again after the install.
        let (_, body) = source.split_once("pub(crate) async fn import_launcher_source_inner(").unwrap();
        let (body, _) = body.split_once("\n}\n\nfn publish_import_stage").unwrap();
        let overlap = body.find("path_within(&root, &source_root)").expect("an early overlap refusal");
        let create = body.find("create_dir_all(&versions)").expect("the versions folder is created");
        assert!(overlap < create);
        let install = body.find("install_dependencies").expect("the loader install");
        let second_space = body.rfind("require_import_space").expect("space is measured again");
        assert!(second_space > install, "free space is measured after the install");
    }
}
