//! A launcher can disappear between CreateProcess and saving the child's identity.
//! Reserve first. A pending launch never gives us authority to stop any process.
use crate::{process_identity::{self, Identity, Liveness}, server_properties::StagedFile, storage};
use std::{fs, path::{Path, PathBuf}};

pub(crate) fn reserve(root: &Path, id: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let owner = process_identity::current().ok_or("Missing launcher process identity")?;
    let bytes = serde_json::to_vec(&owner).map_err(|e| e.to_string())?;
    let file = StagedFile::prepare(root, &format!("{id}.pending"), &bytes)?;
    storage::publish_archive_file(&file.temp, &file.target).map_err(|e| e.to_string())?;
    Ok(file.target.clone())
}

pub(crate) fn clear(path: &Path) {
    let _ = storage::retry_transient_io(|| fs::remove_file(path));
}

/// Without a child PID, even a different surviving child of that launcher
/// can delay recovery. Never clear on a failed query or an unreadable marker.
pub(crate) fn pending(path: &Path) -> bool {
    let bytes = match crate::process_output::scratch_owner::read_marker(path, 1024) {
        Ok(Some(bytes)) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
        _ => return true,
    };
    let Ok(owner) = serde_json::from_slice::<Identity>(&bytes) else { return true };
    if process_identity::liveness(owner) != Liveness::Stale || !no_children(owner.pid) {
        return true;
    }
    clear(path);
    false
}

fn no_children(parent: u32) -> bool {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    // PROCESSENTRY32W from tlhelp32.h. Only parent IDs are needed, including
    // children we cannot open. The snapshot is closed on every return path.
    #[repr(C)]
    struct Entry {
        size: u32, usage: u32, pid: u32, heap: usize, module: u32, threads: u32,
        parent: u32, priority: i32, flags: u32, image: [u16; 260],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut Entry) -> i32;
    }
    const TH32CS_SNAPPROCESS: u32 = 2;
    const ERROR_NO_MORE_FILES: i32 = 18;
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == -1 { return false; }
    let _handle = unsafe { OwnedHandle::from_raw_handle(snapshot as _) };
    let mut entry: Entry = unsafe { std::mem::zeroed() };
    entry.size = std::mem::size_of::<Entry>() as u32;
    if unsafe { Process32FirstW(snapshot, &mut entry) } == 0 { return false; }
    loop {
        if entry.parent == parent { return false; }
        if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
            return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_NO_MORE_FILES);
        }
    }
}
