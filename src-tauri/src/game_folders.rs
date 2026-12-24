//! Whether a game folder can be reached, and which record names which folder in it.

use crate::{
    errors::adopt::{SOURCE_LINKS, SOURCE_UNAVAILABLE_PREFIX},
    storage::{retry_transient_io, validate_absolute_syntax},
};
use serde_json::Value;
use std::{fs, io::Read, path::{Path, PathBuf}, time::{Duration, Instant}};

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

#[cfg(test)]
thread_local! {
    pub(crate) static FOLDER_PROBE: std::cell::Cell<Option<Box<dyn FnOnce(&Path) -> std::io::Result<()> + Send>>> =
        const { std::cell::Cell::new(None) };
}

/// The folder itself must be there: an instance in it is about to start.
pub(crate) fn probe_present_folder(path: &Path) -> std::io::Result<()> {
    let root = path.canonicalize()?;
    if crate::game_folders::is_scannable_local_path(&root) {
        fs::read_dir(root)?;
    }
    Ok(())
}

/// A folder that does not exist yet on a drive that is there is an empty
/// folder, such as `.minecraft` before the first game. Only a missing drive,
/// or a folder link whose target is gone, is disconnected.
pub(crate) fn probe_game_root(path: &Path) -> std::io::Result<()> {
    probe_present_folder(path).or_else(|error| {
        if folder_is_missing(&error) && crate::storage::canonical_existing_ancestor(path).is_ok() {
            Ok(())
        } else {
            Err(error)
        }
    })
}

pub(crate) fn folder_is_missing(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(3 | 15 | 21)))
}

/// Which folders are confirmed missing. All of them share one short wait, and
/// a folder that is slow to answer counts as connected.
pub(crate) fn disconnected_folders(
    folders: &[String],
    probe: impl Fn(&Path) -> std::io::Result<()> + Send + Sync + 'static,
) -> Vec<bool> {
    let probe = std::sync::Arc::new(probe);
    let (send, receive) = std::sync::mpsc::channel();
    for (index, folder) in folders.iter().enumerate() {
        let path = PathBuf::from(folder);
        let (send, probe) = (send.clone(), probe.clone());
        let _ = std::thread::Builder::new().spawn(move || {
            let missing = crate::game_folders::is_scannable_local_path(&path)
                && validate_absolute_syntax(&path).is_ok()
                && probe(&path).is_err_and(|error| folder_is_missing(&error));
            let _ = send.send((index, missing));
        });
    }
    drop(send);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    let mut missing = vec![false; folders.len()];
    while let Ok((index, gone)) =
        receive.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
    {
        missing[index] = gone;
    }
    missing
}

pub(crate) fn probe_folders(folders: &[String], probe: fn(&Path) -> std::io::Result<()>) -> Vec<bool> {
    #[cfg(test)]
    if let Some(hook) = FOLDER_PROBE.take() {
        let hook = std::sync::Mutex::new(Some(hook));
        return disconnected_folders(folders, move |path| {
            let hook = hook.lock().unwrap().take();
            hook.map_or_else(|| probe(path), |hook| hook(path))
        });
    }
    disconnected_folders(folders, probe)
}

/// Only a confirmed missing local drive hides instances.
pub(crate) fn game_folders_disconnected(folders: &[String]) -> Vec<bool> {
    probe_folders(folders, probe_game_root)
}

/// Inspect/import classification is bounded too; every file it reads is small.
pub(crate) const INSPECT_TIME_LIMIT: Duration = Duration::from_secs(2);
pub(crate) const MAX_SCAN_ENTRIES: usize = 500;

/// The launcher manifests are small, except for CurseForge's
/// `minecraftinstance.json` and legacy Modrinth `profile.json`, which embed a
/// record for every installed project. Only the top-level fields are
/// deserialized, but the file itself is still bounded so a corrupt file cannot
/// grow the read without limit.
pub(crate) const MAX_PROFILE_BYTES: u64 = 1 * MIB;

pub(crate) fn is_link_like(metadata: &fs::Metadata) -> bool {
    let mut link = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        link |= metadata.file_attributes() & 0x400 != 0;
    }
    link
}

pub(crate) fn read_json_if_small(path: &Path, limit: u64) -> Option<Value> {
    read_limited(path, limit)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// A version folder holds a profile when its own JSON is there, or when any
/// small JSON object inside it carries an id. Reads are bounded.
pub(crate) fn version_folder_has_profile(folder: &Path) -> bool {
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

pub(crate) fn count_version_folders(root: &Path, deadline: Instant) -> usize {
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

/// Current Modrinth App (0.8+) keeps profile metadata in SQLite. A direct child
/// of its `profiles` folder is a profile even without `profile.json`; it must be
/// imported as a copy with a manual version/loader prompt, never used in place.
/// The `profiles` name is required: an unrelated `app.db` two levels above an
/// ordinary game folder does not make that folder a Modrinth profile.
pub(crate) fn modrinth_profile_location(root: &Path) -> bool {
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

pub(crate) fn instance_container(root: &Path) -> Option<&Path> {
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

pub(crate) const MIB: u64 = 1024 * 1024;

pub(crate) fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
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

pub(crate) fn unavailable(detail: impl std::fmt::Display) -> String {
    source_error(SOURCE_UNAVAILABLE_PREFIX, detail)
}

/// Open a source file with reparse points kept in the handle. A local process
/// cannot swap the opened file for a link between the check and the read: the
/// handle itself is checked, and every later read uses that same handle.
pub(crate) fn open_regular(path: &Path) -> Result<fs::File, String> {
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

pub(crate) fn source_error(code: &str, detail: impl std::fmt::Display) -> String {
    format!("{code}{detail}")
}

pub(crate) fn unavailable_at(path: &Path, error: impl std::fmt::Display) -> String {
    unavailable(format!("{}：{error}", path.display()))
}

/// The opened handle, not just the path, must be an ordinary file. On Windows
/// the handle keeps reparse points (`OPEN_REPARSE_POINT`), so this is what
/// catches a junction swapped in after the path precheck.
pub(crate) fn opened_handle_is_regular(metadata: &fs::Metadata) -> Result<(), String> {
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
pub(crate) fn opened_handle_metadata(file: &fs::File) -> Result<fs::Metadata, String> {
    #[cfg(test)]
    if let Some(path) = OPENED_HANDLE_PATH.with(|slot| slot.borrow_mut().take()) {
        return fs::symlink_metadata(path).map_err(unavailable);
    }
    file.metadata().map_err(unavailable)
}

#[cfg(test)]
thread_local! {
    pub(crate) static OPENED_HANDLE_PATH: std::cell::RefCell<Option<PathBuf>> = std::cell::RefCell::new(None);
}
