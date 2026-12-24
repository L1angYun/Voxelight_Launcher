//! Whether a game folder can be reached, and which record names which folder in it.

use crate::storage::validate_absolute_syntax;
use std::{fs, path::{Path, PathBuf}};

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
