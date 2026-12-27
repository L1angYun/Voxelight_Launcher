//! The files of a folder with their sizes and hashes, and copies that are checked against them.

use crate::{
    errors::instances::{TREE_SPECIAL_FILE, TREE_TOO_DEEP, TREE_TOO_LARGE, TREE_TOO_MANY_ENTRIES, TREE_TOO_MANY_FILES},
    staging::stage_token, state::LauncherState,
    storage::{checked_absolute, retry_transient_io, safe_join, sha256},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::{self, ErrorKind, Read, Write}, path::Path};

pub(crate) const MAX_TREE_BYTES: u64 = 32 * 1024 * 1024 * 1024;
pub(crate) const MAX_TREE_FILES: usize = 100_000;
pub(crate) const MAX_TREE_DEPTH: usize = 64;
/// A copy whose source changed while it was copied, or whose copy does not
/// match what was read; the server import names these for its own users.
pub(crate) const COPY_CHANGED: &str = "复制期间实例文件发生变化，请关闭游戏后重试。原实例未改变。";
pub(crate) const COPY_MISMATCH: &str = "实例副本校验失败，原实例未改变";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct FileRecord {
    pub relative: String,
    pub size: u64,
    pub sha256: String,
}

pub(crate) fn sync_checkpoint(state: &LauncherState) -> Result<(), String> {
    state.control.blocking_checkpoint()()
}

// A single world file or server JAR can take minutes on a slow drive.
fn read_chunks(
    source: &Path,
    state: &LauncherState,
    mut consume: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let mut file = fs::File::open(source).map_err(|e| format!("无法读取实例文件：{e}"))?;
    let mut buffer = [0; 128 * 1024];
    loop {
        sync_checkpoint(state)?;
        let count = file.read(&mut buffer).map_err(|e| format!("读取实例文件失败：{e}"))?;
        if count == 0 { return Ok(()); }
        consume(&buffer[..count])?;
        crate::test_points::at(source, "file-chunk");
    }
}

pub(crate) fn copy_controlled(source: &Path, target: &Path, control: Option<&LauncherState>) -> Result<(), String> {
    let failed = |e| format!("复制实例文件失败：{e}");
    let Some(state) = control else {
        return fs::copy(source, target).map(|_| ()).map_err(failed);
    };
    let mut output = fs::File::create_new(target).map_err(failed)?;
    read_chunks(source, state, |chunk| output.write_all(chunk).map_err(failed))
}

/// A staged publish must contain exactly the files the plan or import
/// inventoried. A cleanup, a failed write or an external deletion between the
/// inventory and the rename must abort before the folder is published.
pub(crate) fn verify_staged_files(
    stage: &Path, expected: &[FileRecord], control: Option<&LauncherState>,
) -> Result<(), String> {
    verify_inventory(collect_files_controlled(stage, control)?, expected)
}

pub(crate) async fn verify_staged_files_controlled(
    state: &LauncherState,
    stage: &Path,
    expected: Vec<FileRecord>,
) -> Result<(), String> {
    let stage = stage.to_owned();
    let checkpoint = state.control.blocking_checkpoint();
    tokio::task::spawn_blocking(move || {
        let actual = collect_with_checkpoint(&stage, InventoryScope::All, &checkpoint)?;
        verify_inventory(actual, &expected)?;
        checkpoint()
    }).await.map_err(|error| error.to_string())?
}

fn verify_inventory(actual: Vec<FileRecord>, expected: &[FileRecord]) -> Result<(), String> {
    let actual: BTreeMap<String, &FileRecord> = actual
        .iter()
        .map(|record| (record.relative.to_lowercase(), record))
        .collect();
    let expected_names: std::collections::HashSet<String> = expected
        .iter()
        .map(|record| record.relative.to_lowercase())
        .collect();
    for wanted in expected {
        match actual.get(&wanted.relative.to_lowercase()) {
            Some(found) if found.size == wanted.size && found.sha256.eq_ignore_ascii_case(&wanted.sha256) => {}
            Some(_) => return Err("暂存目录中的文件已改变，未发布".into()),
            None => return Err(format!("暂存目录缺少文件 {}，未发布", wanted.relative)),
        }
    }
    for (name, record) in &actual {
        if !expected_names.contains(name) {
            return Err(format!("暂存目录包含意外文件 {}，未发布", record.relative));
        }
    }
    Ok(())
}

pub(crate) fn require_staged_file(stage: &Path, relative: &str) -> Result<(), String> {
    let path = safe_join(stage, relative)?;
    if path.is_file() {
        Ok(())
    } else {
        Err(format!("暂存目录缺少文件 {relative}，未发布"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InventoryScope {
    All,
    /// Without the launcher's scratch and without the history of finished updates.
    Instance,
    /// What `Instance` meant up to 0.8.0-beta.4: with that history.
    InstanceAndHistory,
}

/// Updates of mods, resource packs and shaders keep what undoing them needs in here.
pub(crate) const RESOURCE_HISTORY: &str = ".launcher-resource-history";
/// An update being removed from the history, or what was in use then.
pub(crate) const REMOVED_UPDATE: &str = ".removed-";

pub(crate) fn is_resource_history(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case(RESOURCE_HISTORY))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum UpdateEnd {
    /// It can still be undone.
    Undoable,
    /// It failed or was undone, so nothing depends on it.
    Closed,
}

/// Whether an update in the history ended, or is a rest of one that was removed from it.
pub(crate) fn finished_update(transaction: &Path) -> bool {
    match update_end(transaction) {
        Ok(None) => transaction.file_name().and_then(|name| name.to_str()).is_some_and(|name| stage_token(name, REMOVED_UPDATE).is_some())
            && matches!(fs::symlink_metadata(transaction.join("journal.json")), Err(error) if error.kind() == ErrorKind::NotFound),
        end => end.is_ok(),
    }
}

/// The values at the start of a journal, before both file lists.
pub(crate) fn journal_field<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().find_map(|line| line.strip_prefix("  \"")?.strip_prefix(name)?.strip_prefix("\": \"")?.strip_suffix("\","))
}

/// The start of an update's journal, empty when it has none.
pub(crate) fn journal_head(transaction: &Path) -> io::Result<String> {
    let mut head = Vec::new();
    match retry_transient_io(|| fs::File::open(transaction.join("journal.json"))) {
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        opened => {
            opened?.take(16 * 1024).read_to_end(&mut head)?;
        }
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

/// How an update ended. Its files are then only copies for undoing it, while an interrupted
/// update can hold the only mods an instance has. An error says that nobody can tell right now.
pub(crate) fn update_end(transaction: &Path) -> io::Result<Option<UpdateEnd>> {
    // A crash can leave the beta.7 launch guard just past the final journal
    // write. Back up both halves until startup can safely retire the guard.
    if let Some(root) = transaction.parent().filter(|root| root.ends_with("batches")) {
        if let (Some(history), Some(id)) = (root.parent().filter(|path| is_resource_history(path)), transaction.file_name()) {
            let guard = history.join("mods").join(id).join("before");
            checked_absolute(&guard).map_err(io::Error::other)?;
            if guard.try_exists()? {
                return Ok(None);
            }
        }
    }
    Ok(match journal_field(&journal_head(transaction)?, "status") {
        Some("failed" | "recovered" | "rolledBack") => Some(UpdateEnd::Closed),
        // Earlier versions could save this for a rollback that stopped halfway.
        Some("committed") => match fs::symlink_metadata(transaction.join("rolled-forward")) {
            Err(error) if error.kind() == ErrorKind::NotFound => Some(UpdateEnd::Undoable),
            found => found.map(|_| None)?,
        },
        _ => None,
    })
}

pub(crate) fn is_runtime_scratch(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    #[cfg(windows)]
    return name.eq_ignore_ascii_case(std::ffi::OsStr::new(".launcher-temp"));
    #[cfg(not(windows))]
    return name == ".launcher-temp";
}

// Match scratch_owner's canonical run and quarantine names, and the kept native libraries, only.
pub(crate) fn runtime_directory_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else { return false };
    ["run-", ".stale-", "natives-"].into_iter().any(|prefix| stage_token(name, prefix).is_some())
}

pub(crate) fn hash_controlled(path: &Path, control: Option<&LauncherState>) -> Result<String, String> {
    match control {
        Some(state) => crate::storage::sha256_controlled(path, &state.control.blocking_checkpoint()),
        None => sha256(path),
    }
}

/// Snapshot a fixed list before creating staging directories; never follow directory links.
pub(crate) fn collect_files(root: &Path) -> Result<Vec<FileRecord>, String> {
    collect_files_controlled(root, None)
}

pub(crate) fn collect_files_controlled(
    root: &Path,
    control: Option<&LauncherState>,
) -> Result<Vec<FileRecord>, String> {
    collect_files_in_scope(root, InventoryScope::All, control)
}

pub(crate) fn collect_instance_files_controlled(
    root: &Path,
    control: Option<&LauncherState>,
) -> Result<Vec<FileRecord>, String> {
    collect_files_in_scope(root, InventoryScope::Instance, control)
}

pub(crate) fn collect_files_in_scope(
    root: &Path,
    scope: InventoryScope,
    control: Option<&LauncherState>,
) -> Result<Vec<FileRecord>, String> {
    collect_with_checkpoint(root, scope, &|| control.map_or(Ok(()), sync_checkpoint))
}

pub(crate) fn collect_with_checkpoint(
    root: &Path,
    scope: InventoryScope,
    checkpoint: &dyn Fn() -> Result<(), String>,
) -> Result<Vec<FileRecord>, String> {
    checked_absolute(root)?;
    if !root.is_dir() {
        return Err("实例目录不存在".into());
    }
    fn visit(
        root: &Path,
        dir: &Path,
        depth: usize,
        files: &mut Vec<FileRecord>,
        total: &mut u64,
        walked: &mut usize,
        scope: InventoryScope,
        checkpoint: &dyn Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        if depth > MAX_TREE_DEPTH {
            return Err(TREE_TOO_DEEP.into());
        }
        for entry in fs::read_dir(dir).map_err(|e| format!("无法读取实例目录：{e}"))? {
            checkpoint()?;
            *walked += 1;
            if *walked > MAX_TREE_FILES * 2 {
                return Err(TREE_TOO_MANY_ENTRIES.into());
            }
            let path = entry.map_err(|e| e.to_string())?.path();
            crate::test_points::at(&path, "entry");
            checked_absolute(&path)?;
            let metadata = match fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                // Gone since the folder was listed, as an antivirus copy of a
                // changed file can be: the folder does not hold it.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            if metadata.is_dir() {
                let scratch = depth == 1 && scope != InventoryScope::All
                    && is_runtime_scratch(dir) && runtime_directory_name(&path);
                let finished = depth == 2 && scope == InventoryScope::Instance
                    && dir.parent().is_some_and(is_resource_history) && finished_update(&path);
                if scratch || finished {
                    continue;
                }
                visit(root, &path, depth + 1, files, total, walked, scope, checkpoint)?;
            } else if metadata.is_file() {
                if files.len() >= MAX_TREE_FILES {
                    return Err(TREE_TOO_MANY_FILES.into());
                }
                *total = total.checked_add(metadata.len()).ok_or("实例大小溢出")?;
                if *total > MAX_TREE_BYTES {
                    return Err(TREE_TOO_LARGE.into());
                }
                let relative = path
                    .strip_prefix(root)
                    .map_err(|_| "实例文件路径越界")?
                    .components()
                    .map(|p| p.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/");
                safe_join(root, &relative)?;
                files.push(FileRecord {
                    relative,
                    size: metadata.len(),
                    sha256: crate::storage::sha256_controlled(&path, checkpoint)?,
                });
            } else {
                return Err(TREE_SPECIAL_FILE.into());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    visit(root, root, 0, &mut files, &mut 0, &mut 0, scope, checkpoint)?;
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(files)
}

pub(crate) fn copy_snapshot(
    source: &Path,
    destination: &Path,
    files: &[FileRecord],
) -> Result<(), String> {
    copy_snapshot_controlled(source, destination, files, None)
}

pub(crate) fn copy_snapshot_controlled(
    source: &Path,
    destination: &Path,
    files: &[FileRecord],
    control: Option<&LauncherState>,
) -> Result<(), String> {
    checked_absolute(source)?;
    checked_absolute(destination)?;
    if destination.exists() {
        return Err("暂存目录已经存在，已停止以保护现有文件".into());
    }
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    copy_into_snapshot(source, destination, files, InventoryScope::All, control)
}

/// Copy into a directory that already exists (an exclusively owned staging
/// directory). The caller owns that directory and must publish or remove it.
#[cfg(test)]
pub(crate) fn copy_into_owned_directory(
    source: &Path,
    destination: &Path,
    files: &[FileRecord],
) -> Result<(), String> {
    checked_absolute(source)?;
    checked_absolute(destination)?;
    if !destination.is_dir() {
        return Err("实例暂存目录不存在".into());
    }
    copy_into_snapshot(source, destination, files, InventoryScope::Instance, None)
}

pub(crate) fn total_size(files: &[FileRecord]) -> u64 {
    files.iter().fold(0, |total, file| total.saturating_add(file.size))
}

pub(crate) fn copy_into_snapshot(
    source: &Path,
    destination: &Path,
    files: &[FileRecord],
    scope: InventoryScope,
    control: Option<&LauncherState>,
) -> Result<(), String> {
    let drive = destination.ancestors().find(|folder| folder.is_dir());
    crate::disk_space::require_import_space(total_size(files), drive.and_then(crate::disk_space::available_space))?;
    for record in files {
        if let Some(state) = control {
            sync_checkpoint(state)?;
        }
        let from = safe_join(source, &record.relative)?;
        let to = safe_join(destination, &record.relative)?;
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        // Instance clones and updates keep their native file-copy semantics.
        let copy_control = if scope == InventoryScope::All { control } else { None };
        copy_controlled(&from, &to, copy_control)?;
        if fs::metadata(&to).map_err(|e| e.to_string())?.len() != record.size
            || hash_controlled(&to, control)? != record.sha256
        {
            return Err(COPY_MISMATCH.into());
        }
    }
    // A running game changing a world/configuration causes a safe failure.
    if collect_files_in_scope(source, scope, control)? != files {
        return Err(COPY_CHANGED.into());
    }
    Ok(())
}
