//! The files of a folder with their sizes and hashes, and copies that are checked against them.

use crate::{
    errors::instances::{TREE_SPECIAL_FILE, TREE_TOO_DEEP, TREE_TOO_LARGE, TREE_TOO_MANY_ENTRIES, TREE_TOO_MANY_FILES},
    staging::stage_token, state::LauncherState,
    storage::{checked_absolute, safe_join, sha256},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};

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
    tokio::runtime::Handle::current().block_on(state.control.checkpoint())
}

/// A staged publish must contain exactly the files the plan or import
/// inventoried. A cleanup, a failed write or an external deletion between the
/// inventory and the rename must abort before the folder is published.
pub(crate) fn verify_staged_files(stage: &Path, expected: &[FileRecord]) -> Result<(), String> {
    let actual = collect_files_controlled(stage, None)?;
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
    Instance,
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
        control: Option<&LauncherState>,
    ) -> Result<(), String> {
        if depth > MAX_TREE_DEPTH {
            return Err(TREE_TOO_DEEP.into());
        }
        for entry in fs::read_dir(dir).map_err(|e| format!("无法读取实例目录：{e}"))? {
            if let Some(state) = control {
                sync_checkpoint(state)?;
            }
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
                if depth == 1 && scope == InventoryScope::Instance
                    && is_runtime_scratch(dir) && runtime_directory_name(&path)
                {
                    continue;
                }
                visit(root, &path, depth + 1, files, total, walked, scope, control)?;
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
                    sha256: sha256(&path)?,
                });
            } else {
                return Err(TREE_SPECIAL_FILE.into());
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    visit(root, root, 0, &mut files, &mut 0, &mut 0, scope, control)?;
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

pub(crate) fn copy_into_snapshot(
    source: &Path,
    destination: &Path,
    files: &[FileRecord],
    scope: InventoryScope,
    control: Option<&LauncherState>,
) -> Result<(), String> {
    for record in files {
        if let Some(state) = control {
            sync_checkpoint(state)?;
        }
        let from = safe_join(source, &record.relative)?;
        let to = safe_join(destination, &record.relative)?;
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::copy(&from, &to).map_err(|e| format!("复制实例文件失败：{e}"))?;
        if fs::metadata(&to).map_err(|e| e.to_string())?.len() != record.size
            || sha256(&to)? != record.sha256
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
