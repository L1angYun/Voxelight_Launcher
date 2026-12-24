use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const MARKER: &str = "owner.json";
const MAX_MARKER_BYTES: u64 = 256;
const MAX_VERSION_ENTRIES: usize = 512;
const MAX_INSTANCE_RECORDS: usize = 512;
const MAX_RUN_ENTRIES_PER_ROOT: usize = 256;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    pid: u32,
    created: u64,
}

impl Owner {
    fn valid(self) -> bool {
        self.pid != 0 && self.created != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Liveness {
    Alive,
    Stale,
    Unknown,
}

fn ordinary(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !metadata.file_type().is_symlink()
}

fn ordinary_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir() && ordinary(&metadata))
}

fn checked_directory(path: &Path) -> bool {
    crate::instances::validate_absolute_syntax(path).is_ok()
        && path.ancestors().all(ordinary_directory)
}

pub(crate) fn read_marker(marker: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let metadata = fs::symlink_metadata(marker)?;
    if !metadata.is_file() || !ordinary(&metadata) || metadata.len() > limit {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: never follow a marker replaced by a link
        // after the first metadata check.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(marker)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !ordinary(&metadata) || metadata.len() > limit {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= limit).then_some(bytes))
}

fn read_owner(run: &Path) -> Option<Owner> {
    let bytes = read_marker(&run.join(MARKER), MAX_MARKER_BYTES).ok()??;
    let owner: Owner = serde_json::from_slice(&bytes).ok()?;
    owner.valid().then_some(owner)
}

fn write_owner(run: &Path, owner: Owner) -> io::Result<()> {
    if !owner.valid() || !checked_directory(run) {
        return Err(io::Error::other(
            "invalid launch scratch owner or directory",
        ));
    }
    let bytes = serde_json::to_vec(&owner).map_err(io::Error::other)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(run.join(MARKER))?;
    file.write_all(&bytes)?;
    file.sync_all()
}

#[cfg(windows)]
pub(super) fn mark_child(run: &Path, child: &tokio::process::Child, pid: u32) -> io::Result<()> {
    // Do not publish a foreign PID onto a share that can look local to its host.
    if !win32::local_fixed_drive(run) {
        return Ok(());
    }
    let created = child_creation_time(child)?;
    write_owner(run, Owner { pid, created })
}

#[cfg(windows)]
pub(crate) fn child_creation_time(child: &tokio::process::Child) -> io::Result<u64> {
    let handle = child.raw_handle()
        .ok_or_else(|| io::Error::other("Java process handle is unavailable"))?;
    // Child owns the handle for the duration of the query.
    win32::creation_time(windows::Win32::Foundation::HANDLE(handle))
}

#[cfg(windows)]
pub(crate) use win32::open_game;

fn run_name(path: &Path) -> bool {
    named_uuid(path, "run-")
}

fn named_uuid(path: &Path, prefix: &str) -> bool {
    let Some(suffix) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix(prefix))
    else {
        return false;
    };
    Uuid::parse_str(suffix).is_ok_and(|id| id.hyphenated().to_string() == suffix)
}

fn quarantine_name(path: &Path) -> bool {
    named_uuid(path, ".stale-")
}

fn root_candidates(mut entries: impl Iterator<Item = PathBuf>) -> impl Iterator<Item = PathBuf> {
    let (mut runs, mut quarantines) = (0, 0);
    std::iter::from_fn(move || {
        if runs == MAX_RUN_ENTRIES_PER_ROOT && quarantines == MAX_RUN_ENTRIES_PER_ROOT {
            return None;
        }
        entries.find(|path| {
            let count = if run_name(path) {
                &mut runs
            } else if quarantine_name(path) {
                &mut quarantines
            } else {
                return false;
            };
            if *count == MAX_RUN_ENTRIES_PER_ROOT {
                return false;
            }
            *count += 1;
            true
        })
    })
}

fn sweep_root(game: &Path, probe: impl Fn(Owner) -> Liveness) {
    let root = game.join(".launcher-temp");
    if !checked_directory(&root) {
        return;
    }
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    for candidate in root_candidates(entries.flatten().map(|entry| entry.path())) {
        if !checked_directory(&candidate) {
            continue;
        }
        if quarantine_name(&candidate) {
            retry_retired_run(&candidate, &probe);
            continue;
        }
        let Some(owner) = read_owner(&candidate) else {
            // In particular, a different profile may be between spawn and
            // recording ownership. Never infer ownership from the name or age.
            continue;
        };
        if probe(owner) == Liveness::Stale {
            retire_run(&root, &candidate, owner);
        }
    }
}

fn sole_captured_run(quarantine: &Path) -> Option<PathBuf> {
    if !checked_directory(quarantine) {
        return None;
    }
    let mut entries = fs::read_dir(quarantine).ok()?;
    let run = entries.next()?.ok()?.path();
    (entries.next().is_none() && run_name(&run) && checked_directory(&run)).then_some(run)
}

fn retry_retired_run(quarantine: &Path, probe: &impl Fn(Owner) -> Liveness) {
    let Some(run) = sole_captured_run(quarantine) else {
        return;
    };
    let Some(owner) = read_owner(&run) else {
        return;
    };
    if probe(owner) == Liveness::Stale
        && sole_captured_run(quarantine).as_deref() == Some(run.as_path())
        && read_owner(&run) == Some(owner)
    {
        remove_captured_run(&run);
        let _ = fs::remove_dir(quarantine);
    }
}

fn remove_captured_run(run: &Path) {
    // std on Windows does not follow links during recursive removal. Keep
    // the original deletion boundary: only the captured child, not its parent.
    if fs::remove_dir_all(run).is_err() {
        eprintln!("[voxelight/scratch] unable to remove retired launch scratch");
    }
}

fn retire_run(root: &Path, run: &Path, owner: Owner) {
    // Reserve a private name to capture only one candidate; multiple launchers
    // may independently sweep a common game directory.
    if !checked_directory(run) || read_owner(run) != Some(owner) {
        return;
    }
    let Some(name) = run.file_name() else {
        return;
    };
    let quarantine = root.join(format!(".stale-{}", Uuid::new_v4()));
    if fs::create_dir(&quarantine).is_err() {
        return;
    }
    let captured = quarantine.join(name);
    if !checked_directory(run)
        || !checked_directory(&quarantine)
        || read_owner(run) != Some(owner)
        || crate::instances::rename_owned_directory(run, &captured).is_err()
    {
        let _ = fs::remove_dir(&quarantine);
        return;
    }
    if checked_directory(&captured) && read_owner(&captured) == Some(owner) {
        remove_captured_run(&captured);
    } else if checked_directory(root) && checked_directory(&quarantine) {
        // A changed candidate is not ours. Preserve it even if restoring the
        // original name fails (which can happen if another process reused it).
        let _ = crate::instances::rename_owned_directory(&captured, run);
    }
    let _ = fs::remove_dir(quarantine);
}

fn sweep_candidates(data: &crate::models::Persisted, mut inspect: impl FnMut(&Path)) {
    let config = &data.config;
    let mut seen = HashSet::new();
    let mut visit = |path: PathBuf| {
        if checked_directory(&path) && seen.insert(path.clone()) {
            inspect(&path);
        }
    };
    if let Ok(root) = crate::processes::configured_game_root(Path::new(&config.game_directory)) {
        // Sweep old shared scratch even if isolation is now enabled.
        visit(root.clone());
        // Only configured isolation entitles startup to inspect version roots.
        let versions = root.join("versions");
        if config.version_isolation && checked_directory(&versions) {
            if let Ok(entries) = fs::read_dir(versions) {
                for entry in entries.take(MAX_VERSION_ENTRIES).flatten() {
                    let name = entry.file_name();
                    if name
                        .to_str()
                        .is_some_and(|name| crate::storage::validate_id(name).is_ok())
                    {
                        visit(entry.path());
                    }
                }
            }
        }
    }
    // Registered instances can be outside the currently configured root.
    // Resolve each with the same validation as the game launch path.
    for instance in data.instances.iter().take(MAX_INSTANCE_RECORDS) {
        if let Ok(path) =
            crate::minecraft::game_directory(config, &instance.version_id, Some(instance))
        {
            visit(path);
        }
    }
}

#[cfg(windows)]
pub(in crate::process_output) fn sweep_on_startup(data: &crate::models::Persisted) {
    sweep_candidates(data, |game| {
        if win32::local_fixed_drive(game) {
            sweep_root(game, win32::liveness);
        }
    });
}

#[cfg(windows)]
mod win32 {
    use super::{Liveness, Owner};
    use std::{
        io,
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        path::{Component, Path, Prefix},
    };
    use windows::{
        core::HRESULT,
        Win32::{
            Foundation::{ERROR_INVALID_PARAMETER, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::{
                GetProcessTimes, OpenProcess, WaitForSingleObject,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
            },
        },
    };

    pub(super) fn local_fixed_drive(game: &Path) -> bool {
        let Some(Component::Prefix(prefix)) = game.components().next() else {
            return false;
        };
        let drive = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return false,
        };
        const DRIVE_FIXED: u32 = 3;
        // The existing windows features do not expose this small kernel32 API.
        #[link(name = "Kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root_path: *const u16) -> u32;
        }
        let root = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
        // An UNC or mapped network game's files can belong to a process on
        // another host. A local PID table cannot prove such a process exited.
        unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
    }

    pub(super) fn creation_time(process: HANDLE) -> io::Result<u64> {
        let (mut created, mut exit, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // The handle is valid for the call and all four structures are writable.
        unsafe { GetProcessTimes(process, &mut created, &mut exit, &mut kernel, &mut user) }
            .map_err(io::Error::other)?;
        Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    fn open_live(owner: Owner, allow_stop: bool) -> io::Result<Option<OwnedHandle>> {
        if !owner.valid() {
            return Ok(None);
        }
        let query = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let open = |access| unsafe { OpenProcess(access, false, owner.pid) };
        let result = if allow_stop {
            // A read-only handle can still guard the game if termination is denied.
            open(query | PROCESS_TERMINATE).or_else(|_| open(query))
        } else {
            open(query)
        };
        let process = match result {
            Ok(handle) => handle,
            Err(error) if error.code() == HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) => {
                return Ok(None);
            }
            Err(error) => return Err(io::Error::other(error)),
        };
        // Keep this exact handle from validation until the game exits.
        let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
        let handle = HANDLE(process.as_raw_handle());
        let created = creation_time(handle)?;
        if created == 0 {
            return Err(io::Error::other("process creation time is unavailable"));
        }
        if created != owner.created {
            return Ok(None);
        }
        match unsafe { WaitForSingleObject(handle, 0) } {
            WAIT_OBJECT_0 => Ok(None),
            WAIT_TIMEOUT => Ok(Some(process)),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub(crate) fn open_game(pid: u32, created: u64) -> io::Result<Option<OwnedHandle>> {
        open_live(Owner { pid, created }, true)
    }

    pub(super) fn liveness(owner: Owner) -> Liveness {
        if !owner.valid() {
            return Liveness::Unknown;
        }
        match open_live(owner, false) {
            Ok(Some(_)) => Liveness::Alive,
            Ok(None) => Liveness::Stale,
            Err(_) => Liveness::Unknown,
        }
    }
}
#[cfg(test)]
#[path = "scratch_owner/tests.rs"]
mod tests;
