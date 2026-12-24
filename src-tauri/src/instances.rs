//! Reversible instance metadata changes, cloning, personal backups and restoration.
use crate::path_grants::{PathGrants, PathUse};
use crate::{
    errors::{AppError, AppResult, PROFILE_CONFLICT_PREFIX},
    models::{Instance, Persisted},
    modpacks::{
        preflight_zip_file, ZipPreflightError, MAX_METADATA, MAX_ZIP_BYTES, MAX_ZIP_ENTRIES,
    },
    storage::{retry_transient_io, safe_join, validate_id, LauncherState},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::State;
use uuid::Uuid;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const MAX_TREE_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_TREE_FILES: usize = 100_000;
const MAX_TREE_DEPTH: usize = 64;
/// A copy whose source changed while it was copied, or whose copy does not
/// match what was read; the server import names these for its own users.
pub(crate) const COPY_CHANGED: &str = "复制期间实例文件发生变化，请关闭游戏后重试。原实例未改变。";
pub(crate) const COPY_MISMATCH: &str = "实例副本校验失败，原实例未改变";
pub(crate) const BASE_VERSION_UNKNOWN: &str = "无法确定此实例的基础 Minecraft 版本，请先确认对应版本配置文件存在";
pub(crate) const LOADER_BACKUP_FAILED_PREFIX: &str = "更换加载器前备份实例失败：";
/// Why an instance inventory or archive cannot be made. errors.rs gives each
/// a loader-switch code, so the user learns why the backup was refused.
pub(crate) const LINKS_REFUSED: &str = "拒绝通过符号链接或目录联接访问实例文件";
pub(crate) const TREE_SPECIAL_FILE: &str = "实例包含不支持的特殊文件";
pub(crate) const TREE_TOO_DEEP: &str = "实例目录层级超过 64，拒绝继续扫描";
pub(crate) const TREE_TOO_MANY_ENTRIES: &str = "实例文件和目录超过 200000 项，请先整理后重试";
pub(crate) const TREE_TOO_MANY_FILES: &str = "实例文件超过 100000 个，请先整理后重试";
pub(crate) const TREE_TOO_LARGE: &str = "实例超过 32 GiB，请使用系统备份工具处理";
pub(crate) const BACKUP_CHANGED: &str = "备份期间实例文件发生变化，请关闭游戏后重试";
pub(crate) const BACKUP_NO_SPACE_PREFIX: &str = "备份所在磁盘可用空间不足：";
const BACKUP_NO_SPACE_NEEDED: &str = "需要约 ";
const BACKUP_NO_SPACE_AVAILABLE: &str = " MB，可用 ";
const MIB: u64 = 1024 * 1024;
/// Left free on the backup drive, so a backup never fills the system drive.
const BACKUP_SPACE_RESERVE: u64 = 256 * MIB;
/// Automatic pre-switch backups kept per instance, the newest first.
const LOADER_SWITCH_BACKUPS_KEPT: usize = 2;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct FileRecord {
    pub relative: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceBackup {
    pub id: String,
    pub instance_id: String,
    pub version_id: String,
    pub created_at: String,
    pub path: String,
    pub size: u64,
    #[serde(default)]
    pub loader_switch: bool,
    /// Written by an earlier operation and only borrowed as this one's restore
    /// point, so an operation that did not happen leaves it alone.
    #[serde(skip)]
    pub(crate) reused: bool,
}

/// A recorded loader switch. `backup_id` names the backup taken before it, or
/// is null when none was needed (same loader and version), the switch left the
/// loader install unchanged, or the user chose to switch without one. The
/// instance fields stay flattened so existing callers still receive an
/// instance document, now with one extra `backupId` property.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceLoaderChange {
    #[serde(flatten)]
    pub instance: Instance,
    pub backup_id: Option<String>,
}

/// Whether a loader switch takes its backup. Only the window's confirmed
/// second choice skips it; the assistant and MCP never do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LoaderSwitchBackup {
    Required,
    SkippedByUser,
    StandaloneFabric(crate::commands::standalone_fabric::Update),
}

impl LoaderSwitchBackup {
    /// The window's `skipBackup` flag: only an explicit `true` skips.
    pub(crate) fn from_window(skip_backup: Option<bool>) -> Self {
        if skip_backup == Some(true) {
            Self::SkippedByUser
        } else {
            Self::Required
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupManifest {
    format_version: u32,
    instance: Instance,
    created_at: String,
    files: Vec<FileRecord>,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    /// Marks the automatic backups taken before a loader switch, the only
    /// ones the launcher prunes. Absent (false) for every other backup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    loader_switch: bool,
}

pub(crate) fn sync_checkpoint(state: &LauncherState) -> Result<(), String> {
    tokio::runtime::Handle::current().block_on(state.control.checkpoint())
}

pub(crate) fn validate_absolute_syntax(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("文件或目录必须使用绝对路径".into());
    }
    for part in path.components() {
        if matches!(
            part,
            std::path::Component::ParentDir | std::path::Component::CurDir
        ) {
            return Err("路径不能包含 . 或 ..".into());
        }
    }
    Ok(())
}

/// Validate absolute user paths and reject links/junctions without following their targets.
pub(crate) fn checked_absolute(path: &Path) -> Result<PathBuf, String> {
    validate_absolute_syntax(path)?;
    for part in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(part) {
            let mut link = metadata.file_type().is_symlink();
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                link |= metadata.file_attributes() & 0x400 != 0;
            }
            if link {
                return Err(LINKS_REFUSED.into());
            }
        }
    }
    Ok(path.to_owned())
}

// Planned insertion in instances.rs, after checked_absolute.
// Use only with verified absolute siblings, within an operation lock.
#[cfg(windows)]
pub(crate) fn rename_owned_directory(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn MoveFileW(source: *const u16, target: *const u16) -> i32;
    }
    // Windows extended-length paths preserve the existing long-path behavior.
    fn wide(path: &Path) -> std::io::Result<Vec<u16>> {
        let path_wire = path.as_os_str().encode_wide();
        let mut path = match path.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Verbatim(_) | Prefix::VerbatimUNC(..) | Prefix::VerbatimDisk(_) => {
                    path_wire.collect::<Vec<_>>()
                }
                Prefix::UNC(..) => r"\\?\UNC\"
                    .encode_utf16()
                    .chain(path_wire.skip(2))
                    .collect(),
                Prefix::Disk(_) => r"\\?\".encode_utf16().chain(path_wire).collect(),
                _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
            },
            _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
        };
        if path.contains(&0) {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        }
        path.push(0);
        Ok(path)
    }
    // Canonicalizing the already verified parent also converts slash spelling
    // consistently and handles UNC before accessing its leaf.
    fn native(path: &Path) -> std::io::Result<Vec<u16>> {
        let invalid = std::io::ErrorKind::InvalidInput;
        let parent = path.parent().ok_or(invalid)?;
        let name = path.file_name().ok_or(invalid)?;
        wide(&parent.canonicalize()?.join(name))
    }
    let (source, target) = (native(source)?, native(target)?);
    // Both arguments are live, terminated UTF-16 strings; MoveFileW neither
    // changes them nor replaces an occupied directory.
    if unsafe { MoveFileW(source.as_ptr(), target.as_ptr()) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn rename_owned_directory(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::{
        ffi::{c_char, c_int, c_uint, CString},
        os::unix::ffi::OsStrExt,
    };
    #[cfg(target_os = "linux")]
    unsafe extern "C" {
        fn renameat2(
            from_fd: c_int,
            from: *const c_char,
            to_fd: c_int,
            to: *const c_char,
            flags: c_uint,
        ) -> c_int;
    }
    #[cfg(target_os = "macos")]
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    let source = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| std::io::ErrorKind::InvalidInput)?;
    let target = CString::new(target.as_os_str().as_bytes())
        .map_err(|_| std::io::ErrorKind::InvalidInput)?;
    // Absolute, checked strings; the platform primitive refuses an already
    // occupied target. No replace-based fallback on unsupported filesystems.
    #[cfg(target_os = "linux")]
    let result = unsafe { renameat2(-100, source.as_ptr(), -100, target.as_ptr(), 1) };
    #[cfg(target_os = "macos")]
    let result = unsafe { renamex_np(source.as_ptr(), target.as_ptr(), 4) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) fn rename_owned_directory(_source: &Path, _target: &Path) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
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

pub(crate) fn stage_token(name: &str, prefix: &str) -> Option<Uuid> {
    let suffix = name.strip_prefix(prefix)?;
    let token = Uuid::parse_str(suffix).ok()?;
    (suffix == token.to_string()).then_some(token)
}

pub(crate) fn old_stage(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age > std::time::Duration::from_secs(24 * 60 * 60))
}

pub(crate) fn set_directory_time(path: &Path, time: std::time::SystemTime) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.access_mode(0x100).custom_flags(0x02000000); // FILE_WRITE_ATTRIBUTES on a directory
    }
    options.open(path)?.set_modified(time)
}

#[cfg(test)]
pub(crate) fn age_directory(path: &Path, age: std::time::Duration) {
    set_directory_time(path, std::time::SystemTime::now() - age).unwrap();
}

#[cfg(test)]
pub(crate) fn make_directory_old(path: &Path) {
    age_directory(path, std::time::Duration::from_secs(25 * 3600));
}

// Own only a directory we created exclusively. Recursive removal on Drop skips
// a replaced root link and never guesses ownership of old leftover directories.
pub(crate) struct StagingDirectory(PathBuf, bool, Option<fs::File>);

fn stage_lock_options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x1 | 0x2); // No unlink while a handle is open.
    }
    options
}

impl StagingDirectory {
    pub(crate) fn create(path: PathBuf) -> Result<Self, String> {
        Self::create_inner(path, false)
    }

    /// A sibling lock stays out of the inventory and can remain open through
    /// the final directory rename on Windows.
    pub(crate) fn create_locked(path: PathBuf) -> Result<Self, String> {
        Self::create_inner(path, true)
    }

    fn create_inner(path: PathBuf, locked: bool) -> Result<Self, String> {
        checked_absolute(&path)?;
        let parent = path.parent().ok_or("暂存目录无效")?;
        fs::create_dir_all(parent).map_err(|e| format!("无法创建暂存父目录：{e}"))?;
        let lock = if locked {
            let file = stage_lock_options().create_new(true).open(path.with_extension("lock"))
                .map_err(|e| format!("无法创建独立暂存目录：{e}"))?;
            file.try_lock().map_err(|e| format!("无法创建独立暂存目录：{e}"))?;
            Some(file)
        } else {
            None
        };
        if let Err(e) = fs::create_dir(&path) {
            if lock.is_some() {
                drop(lock);
                let _ = fs::remove_file(path.with_extension("lock"));
            }
            return Err(format!("无法创建独立暂存目录：{e}"));
        }
        Ok(Self(path, true, lock))
    }

    fn save_intent(
        &mut self, state: &LauncherState, folder: &Path, intent: &RestoreIntent, files: &[FileRecord],
    ) -> Result<(), String> {
        // The lock can outlive both the intent and the pack manifest.
        let saved = RestoreLock {
            token: intent.token,
            instance_id: intent.after.id.clone(),
            original: intent.original.clone(),
            published: published_hash(intent.token, &intent.after, files)?,
        };
        let lock = self.2.as_mut().ok_or("暂存目录无效")?;
        lock.write_all(&stage_profile(state))
            .and_then(|_| lock.write_all(&serde_json::to_vec(&saved)?))
            .and_then(|_| lock.sync_all())
            .map_err(|e| format!("无法保存恢复记录：{e}"))?;
        write_intent(folder, intent)?;
        self.preserve();
        Ok(())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn preserve(&mut self) {
        self.1 = false;
    }

    /// Publishing does not imply that this guard still owns the old name. If
    /// the final move fails, preserve the finished recovery copy at that name.
    pub(crate) fn publish(&mut self, target: &Path) -> std::io::Result<()> {
        self.preserve();
        rename_owned_directory(self.path(), target)
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if checked_absolute(&self.0).is_err() {
            return;
        }
        if self.1 {
            let _ = fs::remove_dir_all(&self.0);
        }
        if self.2.is_some() && matches!(self.0.try_exists(), Ok(false)) {
            drop(self.2.take());
            let _ = fs::remove_file(self.0.with_extension("lock"));
        }
    }
}

fn stage_profile(state: &LauncherState) -> [u8; 32] {
    Sha256::digest(state.data_dir.as_os_str().as_encoded_bytes()).into()
}

#[derive(Serialize, Deserialize)]
struct RestoreLock {
    token: Uuid,
    instance_id: String,
    original: Option<RestoreIdentity>,
    published: String,
}

fn published_hash(token: Uuid, instance: &Instance, files: &[FileRecord]) -> Result<String, String> {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &(token, file_identity(instance), files)).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", hash.finalize()))
}

fn unmarked(path: &Path) -> bool {
    fs::symlink_metadata(path.join(crate::modpacks::KEPT_STAGE_MARKER))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// Whether a file in `root` was written after `time`. Only metadata is read.
fn written_after(root: &Path, time: std::time::SystemTime) -> bool {
    fn visit(dir: &Path, depth: usize, walked: &mut usize, time: std::time::SystemTime) -> bool {
        let Ok(entries) = fs::read_dir(dir) else { return true };
        for entry in entries {
            *walked += 1;
            let Ok(entry) = entry else { return true };
            let path = entry.path();
            let Ok(metadata) = fs::symlink_metadata(&path) else { return true };
            if *walked > MAX_TREE_FILES * 2 || depth > MAX_TREE_DEPTH {
                return true;
            }
            if metadata.is_dir() {
                // As in the instance inventory: launcher scratch is no part of it.
                let scratch = depth == 1 && is_runtime_scratch(dir) && runtime_directory_name(&path);
                if !scratch && visit(&path, depth + 1, walked, time) {
                    return true;
                }
            } else if !metadata.is_file() || metadata.modified().map_or(true, |modified| modified > time) {
                return true;
            }
        }
        false
    }
    visit(root, 0, &mut 0, time)
}

// A profile can have many instances in one staging folder. Only the exact
// published inventory and the matching pre-swap backup justify removal.
// This runs before the window shows the library, at every start while it keeps
// a copy, so the checks that only read metadata come before any hashing.
fn finish_restore_cleanup(
    state: &LauncherState, stage: &Path, saved: &RestoreLock, locked: std::time::SystemTime,
) -> Option<()> {
    let current = instance(&state.snapshot().ok()?, &saved.instance_id).ok()?;
    let live = checked_absolute(Path::new(&current.game_directory)).ok()?;
    let paths = RestorePaths::new(&live, saved.token).ok()?;
    if paths.stage != stage || directory_present(stage).ok()? || !unmarked(&live) {
        return None;
    }
    let previous = if directory_present(&paths.previous).ok()? {
        if !unmarked(&paths.previous) || paths.previous.canonicalize().ok()?.file_name() != paths.previous.file_name() {
            return None;
        }
        let folder = backup_folder(state, &current.id).ok()?;
        Some(verify_archive(&folder, saved.original.as_ref()?, &current.id).ok()?)
    } else {
        None
    };
    // The lock was written before the swap. A later write, even of the same bytes, keeps the copy.
    if written_after(&live, locked) {
        return None;
    }
    let files = collect_instance_files_controlled(&live, None).ok()?;
    if published_hash(saved.token, &current, &files).ok()? != saved.published {
        return None;
    }
    if let Some((archive, original)) = previous {
        // Scratch an earlier game left is no part of the backup either.
        if !matches_original_inventory(&paths.previous, &original.files).ok()? {
            return None;
        }
        // Check the backup bytes for anything absent from the new live copy.
        let mut file = fs::File::open(archive).ok()?;
        preflight_zip_file(&mut file, MAX_ZIP_ENTRIES as u64, u64::MAX).ok()?;
        let mut zip = ZipArchive::new(file).ok()?;
        for file in original.files {
            if files.binary_search_by(|item| item.relative.cmp(&file.relative)).is_ok_and(|i| files[i] == file) {
                continue;
            }
            let mut entry = zip.by_name(&file.relative).ok()?.take(file.size + 1);
            let mut hash = Sha256::new();
            if std::io::copy(&mut entry, &mut hash).ok()? != file.size || format!("{:x}", hash.finalize()) != file.sha256 {
                return None;
            }
        }
        // A second interruption now leaves a disposable stage.
        rename_owned_directory(&paths.previous, stage).ok()?;
        fs::remove_dir_all(stage).ok()?;
    }
    Some(())
}

fn claim_stage(state: &LauncherState, path: &Path, orphan: bool) -> Option<fs::File> {
    const MAX_LOCK_BYTES: u64 = 4096;
    let mut lock = stage_lock_options().open(path.with_extension("lock")).ok()?;
    lock.try_lock().ok()?;
    let mut owner = Vec::new();
    if (&mut lock).take(MAX_LOCK_BYTES + 1).read_to_end(&mut owner).ok()? > MAX_LOCK_BYTES as usize {
        return None;
    }
    if owner.is_empty() {
        return (!orphan).then_some(lock);
    }
    let extra = owner.strip_prefix(&stage_profile(state))?;
    let token = stage_token(path.file_name()?.to_str()?, ".restore-")?;
    if !orphan {
        let previous = path.with_file_name(format!(".before-restore-{token}"));
        if directory_present(&previous).ok()? {
            return None;
        }
        if extra.is_empty() {
            return Some(lock);
        }
    }
    let saved: RestoreLock = serde_json::from_slice(extra).ok()?;
    if saved.token != token {
        return None;
    }
    if orphan {
        // The cached intent scan can predate this lock.
        if pending_restore_tokens(state)?.contains(&token) {
            return None;
        }
        let locked = lock.metadata().ok()?.modified().ok()?;
        finish_restore_cleanup(state, path, &saved, locked)?;
    }
    Some(lock)
}

pub(crate) fn sweep_stages(state: &LauncherState, parent: &Path, legacy: bool, matches: impl Fn(&str) -> bool) {
    if checked_absolute(parent).is_err() {
        return;
    }
    let Ok(entries) = fs::read_dir(parent) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let (name, orphan) = match name.strip_suffix(".lock") {
            Some(stage) if stage_token(stage, ".restore-").is_some() => (stage, true),
            _ => (name, false),
        };
        let path = parent.join(name);
        if !matches(name) || directory_present(&path).ok() != Some(!orphan) {
            continue;
        }
        let lock_path = path.with_extension("lock");
        if checked_absolute(&lock_path).is_err() {
            continue;
        }
        let lock = match fs::symlink_metadata(&lock_path) {
            Ok(metadata) if metadata.is_file() => {
                let Some(lock) = claim_stage(state, &path, orphan) else { continue };
                Some(lock)
            }
            // Old clones include recovery copies promised to the user on a failed publish.
            Err(e) if legacy && !orphan && !name.starts_with(".clone-")
                && e.kind() == std::io::ErrorKind::NotFound && old_stage(&path) => None,
            _ => continue,
        };
        if !orphan && (!unmarked(&path) || fs::remove_dir_all(&path).is_err()) {
            continue;
        }
        if lock.is_some() {
            drop(lock);
            let _ = fs::remove_file(lock_path);
        }
    }
}

pub(crate) fn pending_restore_tokens(state: &LauncherState) -> Option<std::collections::HashSet<Uuid>> {
    let mut tokens = std::collections::HashSet::new();
    let root = checked_absolute(&state.data_dir.join("instance-backups")).ok()?;
    if directory_present(&root).ok()? {
        for entry in fs::read_dir(&root).ok()? {
            let entry = entry.ok()?;
            let path = checked_absolute(&entry.path()).ok()?;
            if entry.file_type().ok()?.is_dir() {
                if let Some(intent) = read_intent(&path).ok()? {
                    tokens.insert(intent.token);
                }
            }
        }
    }
    Some(tokens)
}

pub(crate) fn instance(data: &Persisted, id: &str) -> Result<Instance, String> {
    data.instances
        .iter()
        .find(|value| value.id == id)
        .cloned()
        .ok_or_else(|| "实例不存在，请刷新实例列表".into())
}

pub(crate) fn instance_root(state: &LauncherState) -> Result<PathBuf, String> {
    let config = state.snapshot()?.config;
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    let instances = safe_join(&root, "instances")?;
    fs::create_dir_all(&instances).map_err(|e| format!("无法创建实例目录：{e}"))?;
    checked_absolute(&instances)
}

/// Names inside a version folder that mean the user (or another launcher)
/// already keeps game data there. This is the PCL/HMCL isolation marker.
const VERSION_DATA_DIRECTORIES: [&str; 4] = ["saves", "mods", "config", "resourcepacks"];
const VERSION_DATA_FILES: [&str; 1] = ["options.txt"];

fn has_version_game_data(directory: &Path) -> bool {
    VERSION_DATA_DIRECTORIES
        .iter()
        .any(|name| directory.join(name).is_dir())
        || VERSION_DATA_FILES
            .iter()
            .any(|name| directory.join(name).is_file())
}

/// The isolation decision for a version folder that does not have a stored
/// record yet. Existing records keep their stored game directory forever.
pub(crate) fn decide_version_isolation(
    root: &Path,
    version: &str,
    global_isolation: bool,
) -> Result<(bool, PathBuf), String> {
    validate_id(version)?;
    let directory = safe_join(root, &format!("versions/{version}"))?;
    let own_data = has_version_game_data(&directory);
    let shared_data = has_version_game_data(root);
    if own_data || (!shared_data && global_isolation) {
        Ok((true, directory))
    } else {
        Ok((false, root.to_path_buf()))
    }
}

/// One game folder the launcher may read. `game_directory` mirrors the path of
/// the active entry so the rest of the code keeps one authoritative root.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversionJournal {
    instance_id: String,
    source: String,
    target: String,
    name: String,
    game_version: String,
    installed_id: String,
    loader: String,
    loader_version: String,
    phase: String,
    #[serde(default)]
    backup_id: String,
    /// The configured game-folder spelling that owns `target`. Recovery must
    /// keep it even when another folder became active in the meantime.
    #[serde(default)]
    game_folder: String,
    /// Set by conversions that checked their game folder and target before
    /// writing anything. A journal without it comes from an earlier version,
    /// which could journal a conversion and then fail that check on every
    /// start without moving anything.
    #[serde(default)]
    validated: bool,
    #[serde(default)]
    profile_sha256: Option<String>,
}

fn conversion_folder(state: &LauncherState) -> Result<PathBuf, String> {
    let folder = checked_absolute(&state.data_dir.join("instance-conversions"))?;
    fs::create_dir_all(&folder).map_err(|error| format!("无法创建实例转换记录目录：{error}"))?;
    checked_absolute(&folder)
}

fn conversion_journal_path(state: &LauncherState, instance_id: &str) -> Result<PathBuf, String> {
    validate_id(instance_id)?;
    safe_join(&conversion_folder(state)?, &format!("{instance_id}.json"))
}

fn write_conversion_journal(state: &LauncherState, journal: &ConversionJournal) -> Result<(), String> {
    let path = conversion_journal_path(state, &journal.instance_id)?;
    let bytes = serde_json::to_vec_pretty(journal).map_err(|error| error.to_string())?;
    let temporary = path.with_extension(format!("json-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|error| format!("无法写入实例转换记录：{error}"))?;
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(format!("无法写入实例转换记录：{}", written.unwrap_err()));
    }
    if let Err(error) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("无法保存实例转换记录：{error}"));
    }
    Ok(())
}

fn read_conversion_journal(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Option<ConversionJournal>, String> {
    let path = conversion_journal_path(state, instance_id)?;
    match retry_transient_io(|| fs::read(&path)) {
        Ok(bytes) => {
            let journal = serde_json::from_slice::<ConversionJournal>(&bytes)
                .map_err(|error| format!("实例转换记录无效：{error}"))?;
            if journal.instance_id != instance_id {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
            Ok(Some(journal))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取实例转换记录：{error}")),
    }
}

fn clear_conversion_journal(state: &LauncherState, instance_id: &str) -> Result<(), String> {
    match fs::remove_file(conversion_journal_path(state, instance_id)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("无法清理实例转换记录：{error}")),
    }
}

/// Every conversion that has not finished. A journal nobody can read names no
/// folder: it still blocks its own instance, never the other ones.
fn pending_conversions(state: &LauncherState) -> Result<Vec<ConversionJournal>, String> {
    let folder = conversion_folder(state)?;
    let entries = retry_transient_io(|| fs::read_dir(&folder))
        .map_err(|error| format!("无法读取实例转换记录：{error}"))?;
    Ok(entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let id = file.to_str()?.strip_suffix(".json")?;
            read_conversion_journal(state, id).ok().flatten()
        })
        .collect())
}

impl ConversionJournal {
    fn reserves_version(&self, root: &Path, version: &str) -> bool {
        self.name.eq_ignore_ascii_case(version)
            && conversion_folder_matches(&self.target, &root.join("versions").join(version))
    }

    fn reserves_directory(&self, directory: &Path) -> bool {
        conversion_folder_matches(&self.source, directory) || conversion_folder_matches(&self.target, directory)
    }
}

pub(crate) fn require_version_available(state: &LauncherState, root: &Path, version: &str) -> Result<(), String> {
    require_directory_available(state, &root.join("versions").join(version))
}

pub(crate) fn require_directory_available(state: &LauncherState, directory: &Path) -> Result<(), String> {
    if pending_conversions(state)?.iter().any(|journal| journal.reserves_directory(directory)) {
        return Err(crate::errors::CONVERSION_PENDING.into());
    }
    if restore_reserves_directory(state, directory)? {
        return Err(crate::errors::RESTORE_PENDING.into());
    }
    Ok(())
}

/// An unfinished restore or pack update can have parked its live directory.
/// Another instance published at that path would make its recovery refuse.
/// An intent nobody can read reserves its registered instance's directory.
fn restore_reserves_directory(state: &LauncherState, directory: &Path) -> Result<bool, String> {
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    if !directory_present(&root)? {
        return Ok(false);
    }
    let data = state.snapshot()?;
    for entry in fs::read_dir(&root).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.file_type().map_err(|error| error.to_string())?.is_dir() {
            continue;
        }
        let folders = match read_intent(&entry.path()) {
            Ok(None) => continue,
            Ok(Some(intent)) => vec![intent.before.game_directory, intent.after.game_directory],
            Err(_) => data.instances.iter()
                .filter(|item| entry.file_name().to_str() == Some(item.id.as_str()))
                .map(|item| item.game_directory.clone())
                .collect(),
        };
        if folders.iter().any(|folder| conversion_folder_matches(folder, directory)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Move every entry that is not launcher runtime scratch into the new version
/// folder. Re-running is safe: entries already moved are simply gone, and a
/// directory left half-moved by a crash is merged.
fn move_conversion_data(source: &Path, target: &Path) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(|error| format!("无法读取实例目录：{error}"))? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let relative = name.to_string_lossy();
        let destination = safe_join(target, &relative)?;
        if is_runtime_scratch(&entry.path()) && checked_absolute(&entry.path())?.is_dir() {
            for child in fs::read_dir(entry.path()).map_err(|error| error.to_string())? {
                let child = child.map_err(|error| error.to_string())?;
                let path = checked_absolute(&child.path())?;
                if path.is_dir() && runtime_directory_name(&path) {
                    let _ = fs::remove_dir_all(&path);
                    continue;
                }
                fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
                let to = safe_join(&destination, &child.file_name().to_string_lossy())?;
                move_conversion_entry(&path, &to)?;
            }
            let _ = fs::remove_dir(entry.path());
            continue;
        }
        move_conversion_entry(&entry.path(), &destination).map_err(|error| {
            format!(
                "无法移动实例文件 {}：{error}",
                relative
            )
        })?;
    }
    Ok(())
}

fn move_conversion_entry(source: &Path, destination: &Path) -> Result<(), String> {
    if !destination.exists() {
        return fs::rename(source, destination).map_err(|error| error.to_string());
    }
    if destination.is_dir() && source.is_dir() {
        for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let relative = entry.file_name().to_string_lossy().into_owned();
            let child = safe_join(destination, &relative)?;
            move_conversion_entry(&entry.path(), &child)?;
        }
        let _ = fs::remove_dir(source);
        return Ok(());
    }
    Err(format!("目标中已存在同名文件：{}", destination.display()))
}

fn conversion_target_name(
    root: &Path,
    current: &Instance,
    game_version: &str,
    requested: Option<&str>,
) -> Result<String, String> {
    if let Some(name) = requested.filter(|name| !name.trim().is_empty()) {
        let name = crate::commands::validate_version_folder_name(name)?;
        if crate::commands::folder_name_taken(root, &name) {
            return Err("实例文件夹名已存在，请换一个名称".into());
        }
        return Ok(name);
    }
    let display = current.name.trim();
    if let Ok(name) = crate::commands::validate_version_folder_name(display) {
        return Ok(crate::commands::unique_version_folder_name(root, &name, ""));
    }
    Ok(crate::commands::default_instance_name(
        root,
        game_version,
        &current.loader,
    ))
}

/// The game folder a journal's target belongs to. `target` is authoritative:
/// recovery must never rebuild it from whichever folder is active now.
fn conversion_target_root(journal: &ConversionJournal) -> Result<PathBuf, String> {
    let target = checked_absolute(Path::new(&journal.target))?;
    let versions = target.parent().ok_or("实例转换目标无效")?;
    if !versions
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("versions"))
    {
        return Err("实例转换目标不在 versions 文件夹中".into());
    }
    let root = versions.parent().ok_or("实例转换目标无效")?;
    let expected = safe_join(root, &format!("versions/{}", journal.name))?;
    if normalized_folder_identity(&expected.to_string_lossy())
        != normalized_folder_identity(&target.to_string_lossy())
    {
        return Err("实例转换目标与记录不一致".into());
    }
    Ok(root.to_path_buf())
}

fn conversion_target(journal: &ConversionJournal) -> Result<PathBuf, String> {
    conversion_target_root(journal)?;
    checked_absolute(Path::new(&journal.target))
}

/// The configured spelling of the folder that owns `root`, exactly as it is
/// saved in `gameFolders`. A record must use that string, not the resolved
/// canonical path, or the next scan cannot match it.
fn configured_folder_for_root(config: &crate::models::Config, root: &Path) -> String {
    let identity = normalized_folder_identity(&root.to_string_lossy());
    for folder in config.game_folder_roots() {
        if let Ok(configured) = crate::processes::configured_game_root(Path::new(&folder)) {
            if normalized_folder_identity(&configured.to_string_lossy()) == identity {
                return folder;
            }
        }
    }
    crate::storage::display_profile_path(root)
}

/// Whether a configured game-folder spelling names `root`: the same spelling
/// under the one shared normalisation, or the same directory once links are
/// resolved. The configured folder itself may be a junction or symlink (the
/// rest of the launcher accepts that through `configured_game_root`), so the
/// spelling is never refused for being a link.
fn conversion_folder_matches(folder: &str, root: &Path) -> bool {
    let folder = folder.trim();
    if folder.is_empty() {
        return false;
    }
    if normalized_folder_identity(folder) == normalized_folder_identity(&root.to_string_lossy()) {
        return true;
    }
    let (Ok(configured), Ok(root)) = (
        configured_game_root(Path::new(folder)),
        configured_game_root(root),
    ) else {
        return false;
    };
    // Canonicalization preserves the spelling of a missing tail. Use the
    // filesystem's ordinal case comparison for parked Windows destinations.
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
        let left: Vec<_> = configured.as_os_str().encode_wide().collect();
        let right: Vec<_> = root.as_os_str().encode_wide().collect();
        unsafe { CompareStringOrdinal(&left, &right, true) == CSTR_EQUAL }
    }
    #[cfg(not(windows))]
    {
        normalized_folder_identity(&configured.to_string_lossy())
            == normalized_folder_identity(&root.to_string_lossy())
    }
}

/// The folder spelling a converted record carries. The journal's own spelling
/// wins when it still names the target's root; otherwise the target is
/// authoritative and the configured folder that resolves to it is used. Either
/// way recovery finishes instead of failing on every start.
fn conversion_journal_root(state: &LauncherState, journal: &ConversionJournal) -> Result<String, String> {
    let target_root = conversion_target_root(journal)?;
    if conversion_folder_matches(&journal.game_folder, &target_root) {
        return Ok(journal.game_folder.trim().to_owned());
    }
    let config = state.snapshot()?.config;
    Ok(configured_folder_for_root(&config, &target_root))
}

/// The target of an unvalidated journal still holds nothing but the profile
/// this launcher wrote (and possibly its jar): no game data was moved yet.
fn conversion_nothing_moved(state: &LauncherState, journal: &ConversionJournal) -> Result<bool, String> {
    let target = conversion_target(journal)?;
    if !target.is_dir() || !checked_absolute(Path::new(&journal.source))?.is_dir() {
        return Ok(false);
    }
    let profile = conversion_profile_path(journal, &target)?;
    if !profile_is_owned(&state.snapshot()?, &profile) {
        return Ok(false);
    }
    let allowed = [
        format!("{}.json", journal.name),
        format!("{}.jar", journal.name),
    ];
    for entry in fs::read_dir(&target).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !allowed.iter().any(|value| value.eq_ignore_ascii_case(&name)) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Other version records for the conversion's target folder. A scan that ran
/// while the folder existed registers it as an instance of its own; the
/// converted record is the one record for that folder.
fn drop_conversion_placeholders(data: &mut Persisted, journal: &ConversionJournal, root: &Path) {
    data.instances.retain(|record| {
        record.id == journal.instance_id
            || !record.is_version_folder()
            || !record.version_id.eq_ignore_ascii_case(&journal.name)
            || !conversion_folder_matches(&record.game_folder, root)
    });
}

/// A converted record must stay visible: its folder joins the configured list
/// when the journal's own spelling is no longer there.
fn list_game_folder(config: &mut crate::models::Config, folder: &str) {
    if config
        .game_folder_roots()
        .iter()
        .any(|configured| crate::models::same_game_folder_path(configured, folder))
    {
        return;
    }
    config.game_folders.push(crate::models::GameFolder {
        path: folder.to_owned(),
        label: String::new(),
        active: false,
        ..Default::default()
    });
    config.normalize_game_folders();
}

fn configured_game_root(path: &Path) -> Result<PathBuf, String> {
    crate::processes::configured_game_root(path)
}

fn conversion_profile_path(journal: &ConversionJournal, target: &Path) -> Result<PathBuf, String> {
    safe_join(target, &format!("{}.json", journal.name))
}

/// Only the profile can be verified, even for legacy journals. Leave any
/// other contents untouched and retain the journal for explicit recovery.
fn rollback_prepared_conversion(
    state: &LauncherState,
    journal: &ConversionJournal,
) -> Result<(), String> {
    let target = conversion_target(journal)?;
    if target.try_exists().map_err(|error| error.to_string())? {
        if !target.is_dir() {
            return Err("实例转换目标已存在且不是文件夹，已保留原内容".into());
        }
        let profile = conversion_profile_path(journal, &target)?;
        let owned = match &journal.profile_sha256 {
            Some(expected) => sha256(&profile).is_ok_and(|hash| hash == *expected),
            None => profile_is_owned(&state.snapshot()?, &profile),
        };
        let entries = fs::read_dir(&target)
            .map_err(|error| error.to_string())?
            .count();
        if !owned && entries > 0 {
            return Err(format!(
                "{PROFILE_CONFLICT_PREFIX}{}",
                profile.display()
            ));
        }
        // A crash between creating the folder and writing its profile leaves an
        // empty folder we just made. Anything else must be provably ours.
        if owned {
            if entries != 1 {
                return Err("实例转换目标含有非启动器创建的文件，已保留原文件夹".into());
            }
            fs::remove_file(&profile).map_err(|error| format!("无法回滚实例转换：{error}"))?;
        }
        fs::remove_dir(&target).map_err(|error| format!("无法回滚实例转换：{error}"))?;
        // The folder is gone: a record a scan made for it goes too.
        let root = conversion_target_root(journal)?;
        state.update(|data| {
            drop_conversion_placeholders(data, journal, &root);
            Ok(())
        })?;
    }
    clear_conversion_journal(state, &journal.instance_id)
}

/// Finish or resume one conversion described by its journal. Idempotent.
fn apply_conversion_journal(
    state: &LauncherState,
    journal: &ConversionJournal,
) -> Result<Instance, String> {
    let current = instance(&state.snapshot()?, &journal.instance_id)?;
    if current.is_version_folder() {
        if current.version_id == journal.name
            && conversion_folder_matches(&current.game_folder, &conversion_target_root(journal)?)
        {
            // The state write may have succeeded just before the journal was cleared.
            clear_conversion_journal(state, &journal.instance_id)?;
            return Ok(current);
        }
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    if !conversion_folder_matches(&current.game_directory, Path::new(&journal.source)) {
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    state.games.require_directory_stopped(Path::new(&journal.source), Some(&current.id), false)?;
    state.games.require_directory_stopped(&conversion_target(journal)?, None, false)?;
    // "prepared" means the profile may not be complete: roll it back instead of
    // treating a folder without `<name>.json` as a finished conversion.
    if journal.phase == "prepared" {
        rollback_prepared_conversion(state, journal)?;
        return instance(&state.snapshot()?, &journal.instance_id)
            .map_err(|_| "实例不存在，请刷新实例列表".to_owned());
    }
    if journal.phase != "moving" {
        return Err(format!("未知的实例转换阶段：{}", journal.phase));
    }
    if !journal.validated && conversion_nothing_moved(state, journal)? {
        // An earlier version journaled this conversion and then refused its
        // own (junctioned) game folder before moving anything, on every
        // start. Nothing was moved, so undo it exactly like a prepared
        // conversion; the instance stays as it was and can be converted again.
        rollback_prepared_conversion(state, journal)?;
        return instance(&state.snapshot()?, &journal.instance_id)
            .map_err(|_| "实例不存在，请刷新实例列表".to_owned());
    }
    let target = conversion_target(journal)?;
    if !target.is_dir() {
        return Err("实例转换目标文件夹已不存在，已保留转换记录".into());
    }
    let profile = conversion_profile_path(journal, &target)?;
    if !profile_is_owned(&state.snapshot()?, &profile) {
        return Err(format!(
            "{PROFILE_CONFLICT_PREFIX}{}",
            profile.display()
        ));
    }
    let game_folder = conversion_journal_root(state, journal)?;
    let target_root = conversion_target_root(journal)?;
    let source = checked_absolute(Path::new(&journal.source))?;
    if source.exists() {
        move_conversion_data(&source, &target)?;
        let _ = fs::remove_dir(&source);
    }
    let updated = state.update(|data| {
        list_game_folder(&mut data.config, &game_folder);
        drop_conversion_placeholders(data, journal, &target_root);
        let record = data
            .instances
            .iter_mut()
            .find(|item| item.id == journal.instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        record.kind = "version".into();
        record.game_folder = game_folder;
        record.version_id = journal.name.clone();
        if record.name.trim().is_empty() {
            record.name = journal.name.clone();
        }
        record.game_directory = crate::storage::display_profile_path(&target);
        record.isolated = true;
        record.loader = journal.loader.clone();
        record.loader_version = journal.loader_version.clone();
        record.hidden = false;
        record.folder_missing_since = None;
        record.issue = None;
        Ok(record.clone())
    })?;
    clear_conversion_journal(state, &journal.instance_id)?;
    Ok(updated)
}

pub(crate) fn recover_conversion_inner(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    let journal = read_conversion_journal(state, instance_id)?
        .ok_or_else(|| "没有待恢复的实例转换".to_owned())?;
    apply_conversion_journal(state, &journal)
}

#[tauri::command]
pub fn recover_instance_conversion(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
) -> AppResult<Instance> {
    recover_conversion_inner(&state, &instance_id).map_err(crate::errors::expected)
}

/// Recover conversions interrupted by a crash. Called before the version scan
/// so a half-converted folder is either completed or keeps its journal.
pub(crate) fn recover_pending_conversions(state: &LauncherState) {
    let Ok(folder) = conversion_folder(state) else {
        return;
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if validate_id(id).is_err() {
            continue;
        }
        let _ = recover_conversion_inner(state, id);
    }
}

/// Convert a launcher-managed `<root>/instances/<uuid>` into a standard
/// version folder. A backup is written first and every step is journaled.
pub(crate) fn convert_managed_instance_inner(
    state: &LauncherState,
    instance_id: &str,
    requested_name: Option<&str>,
) -> Result<Instance, String> {
    convert_managed_instance_using(state, instance_id, requested_name, crate::commands::write_instance_profile_bytes)
}

fn convert_managed_instance_using(
    state: &LauncherState,
    instance_id: &str,
    requested_name: Option<&str>,
    write_profile: impl FnOnce(&Path, &str, &[u8]) -> Result<(), String>,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    if let Some(journal) = read_conversion_journal(state, instance_id)? {
        let recovered = apply_conversion_journal(state, &journal)?;
        if recovered.is_version_folder() {
            return Ok(recovered);
        }
    }
    let data = state.snapshot()?;
    let current = instance(&data, instance_id)?;
    if current.is_version_folder() {
        return Err("此实例已经是标准版本文件夹，无需转换".into());
    }
    require_no_pending_restore(state, instance_id)?;
    let root = crate::processes::configured_game_root(Path::new(&data.config.game_directory))?;
    // A record may spell its folder through the configured, junctioned or
    // symlinked game folder. game_directory rebases it onto the canonical
    // root, so only that root follows a link, never a folder below it.
    let source = crate::minecraft::game_directory(&data.config, &current.version_id, Some(&current))?;
    // Only launcher-managed folders are converted automatically.
    let instances_dir = crate::processes::canonical_game_directory(&safe_join(&root, "instances")?)?;
    let identity = crate::processes::canonical_game_directory(&source)?;
    let relative = crate::processes::directory_tail(&identity, &instances_dir)
        .ok_or_else(|| crate::errors::INSTANCE_CONVERT_UNSUPPORTED.to_owned())?;
    let mut parts = relative.components();
    if !matches!(parts.next(), Some(std::path::Component::Normal(_))) || parts.next().is_some() {
        return Err(crate::errors::INSTANCE_CONVERT_UNSUPPORTED.to_owned());
    }
    state
        .games
        .require_directory_stopped(&source, Some(instance_id), false)?;
    let game_version = resolve_instance_game_version(state, &current)?;
    let name = conversion_target_name(&root, &current, &game_version, requested_name)?;
    crate::commands::require_non_official_folder_name(state, &data.config, &name)?;
    require_version_available(state, &root, &name)?;
    let target = safe_join(&root, &format!("versions/{name}"))?;
    if target.exists() {
        return Err("实例文件夹名已存在，请换一个名称".into());
    }
    // The profile and client names belong to the destination version.
    let stem = name.to_lowercase();
    let profile = format!("{stem}.json");
    let jar = format!("{stem}.jar");
    for entry in fs::read_dir(&source).map_err(|error| error.to_string())? {
        let file = entry.map_err(|error| error.to_string())?.file_name();
        let file = file.to_string_lossy();
        let lower = file.to_lowercase();
        if lower == profile || lower == jar || crate::commands::profile_backup_token(&lower, &stem).is_some() {
            return Err(format!("{}{file}", crate::errors::CONVERSION_CONFLICT_PREFIX));
        }
    }
    let private_jar = format!(".voxelight-client/{name}.jar");
    if safe_join(&source, &private_jar)?.try_exists().map_err(|e| e.to_string())? {
        return Err(format!("{}{private_jar}", crate::errors::CONVERSION_CONFLICT_PREFIX));
    }
    // 0. Check everything recovery will rely on before anything is written or
    //    journaled: the target must lie in this root's versions folder and the
    //    recorded folder spelling must name the same root (a junctioned or
    //    symlinked game folder does).
    let game_folder = configured_folder_for_root(&data.config, &root);
    let target_text = target.to_string_lossy().into_owned();
    {
        let probe = ConversionJournal {
            instance_id: current.id.clone(),
            source: source.to_string_lossy().into_owned(),
            target: target_text.clone(),
            name: name.clone(),
            game_version: game_version.clone(),
            installed_id: current.version_id.clone(),
            loader: String::new(),
            loader_version: String::new(),
            phase: "prepared".into(),
            backup_id: String::new(),
            game_folder: game_folder.clone(),
            validated: true,
            profile_sha256: None,
        };
        let target_root = conversion_target_root(&probe)?;
        conversion_target(&probe)?;
        if !conversion_folder_matches(&game_folder, &target_root) {
            return Err(crate::errors::INSTANCE_CONVERT_UNSUPPORTED.into());
        }
    }
    // 1. Back up first. A failed backup stops the conversion before any move.
    let backup = write_backup(state, &current, false, &|_| None)?;
    let loader = if current.loader.is_empty() { "vanilla" } else { &current.loader };
    // Keep every parent of a custom base without adding a level to the chain.
    let profile = if crate::resources::version_context_for(state, &root, &current.version_id)
        .is_ok_and(|(folder, _)| folder != game_version && folder != current.version_id)
    {
        let id = &current.version_id;
        let path = safe_join(&root, &format!("versions/{id}/{id}.json"))?;
        let child = crate::minecraft::parse_json(&crate::minecraft::read_local_profile(&path, id)?)?;
        Value::Object(crate::commands::copy_profile_metadata(&child, &name, None, id))
    } else {
        crate::commands::instance_profile_value(&root, &name, &game_version, &current.version_id, loader)?
    };
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|error| error.to_string())?;
    let journal = ConversionJournal {
        instance_id: current.id.clone(),
        source: source.to_string_lossy().into_owned(),
        target: target_text,
        name: name.clone(),
        game_version: game_version.clone(),
        installed_id: current.version_id.clone(),
        loader: loader.to_owned(),
        loader_version: current.loader_version.clone(),
        phase: "prepared".into(),
        backup_id: backup.id.clone(),
        game_folder,
        validated: true,
        profile_sha256: Some(sha256_bytes(&bytes)),
    };
    // Keep partial writes outside versions and out of the recovery journal.
    let mut stage = crate::modpacks::pack_staging_directory(&root)?;
    write_profile(stage.path(), &name, &bytes)?;
    let profile_path = conversion_profile_path(&journal, &target)?;
    require_version_available(state, &root, &name)?;
    write_conversion_journal(state, &journal)?;
    let mut moving = journal.clone();
    moving.phase = "moving".into();
    if let Err(error) = stage.publish(&target) {
        clear_conversion_journal(state, instance_id)?;
        return Err(format!("无法创建实例文件夹（同名文件夹已存在？）：{error}"));
    }
    let prepared = remember_owned_profile(state, &profile_path, &bytes)
        .and_then(|()| write_conversion_journal(state, &moving));
    if let Err(error) = prepared {
        let rollback = rollback_prepared_conversion(state, &journal);
        return Err(match rollback {
            Ok(()) => error,
            Err(rollback) => format!("{error}；回滚未完成：{rollback}"),
        });
    }
    // 3. Move the game data, then 4. switch the record and 5. remove the old
    //    folder. A crash after this point is finished by the moving journal.
    apply_conversion_journal(state, &moving)
}

#[tauri::command]
pub async fn convert_managed_instance(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    name: Option<String>,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let arc = state.inner().clone();
            let id = instance_id.clone();
            let value = tokio::task::spawn_blocking(move || {
                convert_managed_instance_inner(&arc, &id, name.as_deref())
            })
            .await
            .unwrap_or_else(|error| Err(format!("实例转换任务异常：{error}")));
            value.map_err(crate::errors::expected)
        })
        .await
}

/// Stable ID for a version-folder instance. It is derived from the folder and
/// version name so a scan can merge the stored settings without a sidecar file.
/// The folder half matches the frontend's `sameGameFolderPath`: separators are
/// forward slashes, a trailing slash is dropped and the spelling is lowercased.
pub(crate) fn version_instance_id(folder: &str, version: &str) -> String {
    let mut hasher = Sha256::new();
    let folder = normalized_folder_identity(folder);
    hasher.update(folder.as_bytes());
    hasher.update([0]);
    hasher.update(version.as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    format!("vx-{}", &digest[..32])
}

/// The path spelling used for identity. Existing records keep the id they were
/// written with; a scan matches them by (game folder, version) first.
pub(crate) fn normalized_folder_identity(folder: &str) -> String {
    crate::models::normalized_game_folder_path(folder)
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

pub(crate) fn set_version_directory(record: &mut Instance, directory: &str) {
    if let Some(relative) = record.icon_path.as_deref().and_then(|path| {
        crate::instance_icon::pack_icon_relative(Path::new(&record.game_directory), Path::new(path))
    }) {
        record.icon_path = Some(crate::storage::display_profile_path(&Path::new(directory).join(relative)));
    }
    record.game_directory = crate::storage::display_profile_path(Path::new(directory));
}

/// Profile ownership hash lookup key: the path spelling is normalized, the
/// file content is not.
pub(crate) fn owned_profile_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        text.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        text
    }
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// Record a version profile Voxelight wrote so a later scan and launch can
/// trust it even when the id is not one of Mojang's.
pub(crate) fn remember_owned_profile(
    state: &LauncherState,
    path: &Path,
    bytes: &[u8],
) -> Result<(), String> {
    let key = owned_profile_key(path);
    let hash = sha256_bytes(bytes);
    state.update(|data| {
        data.owned_profiles.insert(key, hash);
        Ok(())
    })
}

pub(crate) fn profile_is_owned(data: &Persisted, path: &Path) -> bool {
    fs::read(path)
        .map(|bytes| profile_hash_matches(&data.owned_profiles, path, &bytes))
        .unwrap_or(false)
}

/// Whether these bytes are exactly the profile Voxelight wrote at this path.
/// Used by the launch resolver to trust its own named instance profiles.
pub(crate) fn profile_hash_matches(
    owned: &std::collections::BTreeMap<String, String>,
    path: &Path,
    bytes: &[u8],
) -> bool {
    owned
        .get(&owned_profile_key(path))
        .is_some_and(|expected| *expected == sha256_bytes(bytes))
}

/// The instances the library shows: never a hidden record, and never one whose
/// version folder is currently missing.
pub(crate) fn visible_instances(data: &Persisted) -> Vec<Instance> {
    let folders = data.config.game_folder_roots();
    data.instances
        .iter()
        .filter(|instance| !instance.hidden && instance.folder_missing_since.is_none())
        .filter(|instance| !instance.is_version_folder() || folders.iter().any(|folder| {
            crate::models::same_game_folder_path(folder, &instance.game_folder)
        }))
        .cloned()
        .collect()
}

/// Every version folder in `root` whose profile inherits from `target` through
/// `inheritsFrom` or `jar`, directly or through another dependant. Deleting
/// the target would break all of them, so it must be refused.
pub(crate) fn version_dependants(root: &Path, target: &str) -> Result<Vec<String>, String> {
    let versions = safe_join(root, "versions")?;
    let mut profiles: Vec<(String, Vec<String>)> = Vec::new();
    let entries = match retry_transient_io(|| fs::read_dir(&versions)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("无法读取版本文件夹：{error}")),
    };
    for (index, entry) in entries.enumerate() {
        if index >= 20_000 {
            return Err("版本文件夹条目过多，无法完整检查实例依赖".into());
        }
        let entry = entry.map_err(|error| format!("无法读取版本文件夹：{error}"))?;
        if retry_transient_io(|| entry.file_type()).map_err(|error| error.to_string())?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case(target) {
            continue;
        }
        // Only read here, so a linked version folder counts as well.
        let path = entry.path().join(format!("{name}.json"));
        let bytes = match retry_transient_io(|| fs::read(&path)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("无法读取版本 {name} 的配置：{error}")),
        };
        let metadata = serde_json::from_slice::<serde_json::Map<String, Value>>(&bytes)
            .map(|metadata| crate::merged_profile::normalized(Value::Object(metadata)))
            .map_err(|error| format!("无法解析版本 {name} 的配置：{error}"))?;
        // A `jar` in a complete version only names the file it was copied from.
        let complete = crate::merged_profile::minecraft_version(&metadata).is_some();
        let mut parents = Vec::new();
        for key in if complete { &["inheritsFrom"][..] } else { &["inheritsFrom", "jar"][..] } {
            if let Some(parent) = metadata.get(key).and_then(Value::as_str).filter(|parent| !parent.is_empty()) {
                if !parents.iter().any(|value: &String| value.eq_ignore_ascii_case(parent)) {
                    parents.push(parent.to_owned());
                }
            }
        }
        if !parents.is_empty() {
            profiles.push((name, parents));
        }
    }
    let mut broken: Vec<String> = Vec::new();
    let mut affected: Vec<String> = vec![target.to_owned()];
    loop {
        let mut grew = false;
        for (name, parents) in &profiles {
            if broken.iter().any(|value| value.eq_ignore_ascii_case(name)) {
                continue;
            }
            if parents
                .iter()
                .any(|parent| affected.iter().any(|value| value.eq_ignore_ascii_case(parent)))
            {
                broken.push(name.clone());
                affected.push(name.clone());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    broken.sort_by_key(|name| name.to_ascii_lowercase());
    Ok(broken)
}

/// Restore one hidden instance to the library. Showing a loader parent
/// also detaches the named instances that caused it to be hidden, otherwise the
/// next scan would hide it again.
pub(crate) fn restore_instance_inner(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Instance, String> {
    let _guard = state.operation.try_lock().map_err(|_| "已有安装或启动准备任务运行，请等待完成")?;
    // Allowed while a restore is unfinished: a hidden instance has no page to recover it from.
    state.update(|data| {
        let index = data
            .instances
            .iter()
            .position(|instance| instance.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        let (version_id, game_folder) = {
            let record = &mut data.instances[index];
            record.hidden = false;
            record.folder_missing_since = None;
            if !record.is_version_folder() {
                return Ok(record.clone());
            }
            (record.version_id.clone(), record.game_folder.clone())
        };
        for other in &mut data.instances {
            if other.derived_from.as_deref() == Some(version_id.as_str())
                && crate::models::same_game_folder_path(&other.game_folder, &game_folder)
            {
                other.derived_from = None;
            }
        }
        Ok(data.instances[index].clone())
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static FOLDER_PROBE: std::cell::Cell<Option<Box<dyn FnOnce(&Path) -> std::io::Result<()> + Send>>> =
        const { std::cell::Cell::new(None) };
}

/// The folder itself must be there: an instance in it is about to start.
fn probe_present_folder(path: &Path) -> std::io::Result<()> {
    let root = path.canonicalize()?;
    if crate::adopt::is_scannable_local_path(&root) {
        fs::read_dir(root)?;
    }
    Ok(())
}

/// A folder that does not exist yet on a drive that is there is an empty
/// folder, such as `.minecraft` before the first game. Only a missing drive,
/// or a folder link whose target is gone, is disconnected.
fn probe_game_root(path: &Path) -> std::io::Result<()> {
    probe_present_folder(path).or_else(|error| {
        if folder_is_missing(&error) && crate::processes::canonical_existing_ancestor(path).is_ok() {
            Ok(())
        } else {
            Err(error)
        }
    })
}

fn folder_is_missing(error: &std::io::Error) -> bool {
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
            let missing = crate::adopt::is_scannable_local_path(&path)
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

fn probe_folders(folders: &[String], probe: fn(&Path) -> std::io::Result<()>) -> Vec<bool> {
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

/// A confirmed missing local folder blocks Play, whether its drive is away or
/// the folder was moved.
pub(crate) fn game_folder_missing(folder: &str) -> bool {
    probe_folders(&[folder.to_owned()], probe_present_folder)[0]
}

/// The version scan of one game folder, returned so bootstrap can list the
/// installed versions without scanning the active folder a second time.
#[derive(Clone, Debug, Default)]
pub(crate) struct InstanceScanReport {
    pub active_versions: Vec<crate::models::InstalledVersion>,
}

/// Bring `state.instances` in line with the version folders that exist on disk.
///
/// This is the only place that creates version-folder records. It is
/// read-only for the game folders themselves: it lists `versions/*`, reads
/// their profiles and keeps the per-instance settings in `state.json`. A folder
/// that disappeared hides its instance immediately and its settings are kept
/// for 30 days in case it comes back. A folder that exists but cannot launch
/// stays listed: only a missing `<name>.json` counts as missing.
#[cfg(test)]
pub(crate) fn sync_version_instances(state: &LauncherState) -> Result<(), String> {
    sync_version_instances_reporting(state).map(|_| ())
}

// The profile scanner returns partial results on I/O errors. Confirm omissions
// with a bounded directory listing only for roots with an unseen record.
fn complete_version_listing<T>(entries: impl Iterator<Item = std::io::Result<T>>) -> bool {
    entries.enumerate().all(|(index, entry)| index < 20_000 && entry.is_ok())
}

pub(crate) fn sync_version_instances_reporting(
    state: &LauncherState,
) -> Result<InstanceScanReport, String> {
    // Startup may have missed a disconnected drive or a busy operation.
    if let Ok(_operation) = state.operation.try_lock() {
        crate::resources::recover_interrupted_deletions(state);
    }
    let report = sync_version_instances_using(state, || ())?;
    state.control.refresh_deferred_packs(&state.snapshot()?);
    Ok(report)
}

pub(crate) fn sync_version_instances_using(
    state: &LauncherState,
    mut scanned: impl FnMut(),
) -> Result<InstanceScanReport, String> {
    for _ in 0..4 {
        if let Some(report) = scan_folders_once(state, &mut scanned)? {
            return Ok(report);
        }
    }
    Err(crate::errors::STORAGE_STATE_CHANGED.into())
}

/// Every game folder that can hold version profiles: the configured roots and
/// each instance's own `game_folder`, which may lie outside the configured roots.
pub(crate) fn version_game_roots(data: &Persisted) -> Vec<String> {
    let mut roots = data.config.game_folder_roots();
    for instance in &data.instances {
        let folder = instance.game_folder.trim();
        if folder.is_empty()
            || roots
                .iter()
                .any(|root| crate::models::same_game_folder_path(root, folder))
        {
            continue;
        }
        roots.push(folder.to_owned());
    }
    roots
}

/// The Java major that a local version profile for `version_id` would ask for.
/// Uses the same rule as launch selection; `None` when no readable profile can
/// be resolved locally.
pub(crate) fn local_version_java_major(
    state: &LauncherState,
    data: &Persisted,
    version_id: &str,
) -> Option<u32> {
    for folder in version_game_roots(data) {
        let Ok(root) = crate::processes::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        if let Some(major) = local_profile_java_major(state, data, &root, version_id) {
            return Some(major);
        }
    }
    local_profile_java_major(
        state,
        data,
        &state.data_dir.join("verified-profiles"),
        version_id,
    )
}

/// One local profile requirement using the configured source's cached manifests.
pub(crate) fn local_profile_java_major(
    state: &LauncherState,
    data: &Persisted,
    root: &Path,
    version_id: &str,
) -> Option<u32> {
    crate::minecraft::local_profile_java_major(
        root,
        version_id,
        Some(&state.data_dir),
        &data.config.download_source,
    )
}

/// Java majors required by installed versions in every configured game folder
/// and every instance folder. The offline scan is read-only and follows
/// `inheritsFrom` chains. `None` means at least one installed profile could not
/// be resolved, so the runtime sweep must keep every runtime rather than guess.
pub(crate) fn installed_java_majors(
    state: &LauncherState,
    data: &crate::models::Persisted,
) -> Option<std::collections::HashSet<u32>> {
    let mut majors = std::collections::HashSet::new();
    for folder in version_game_roots(data) {
        let Ok(root) = crate::processes::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        for version in crate::minecraft::scan_versions_at_root_with_owned(
            &root,
            &data.config.download_source,
            Some(&state.data_dir),
            Some(&data.owned_profiles),
        ) {
            match version.java_major {
                Some(major) => {
                    majors.insert(major);
                }
                None => return None,
            }
        }
    }
    Some(majors)
}

/// `None`: the folder list changed while the folders were read, so nothing
/// was saved and they must be read again.
fn scan_folders_once(
    state: &LauncherState,
    scanned: &mut impl FnMut(),
) -> Result<Option<InstanceScanReport>, String> {
    let snapshot = state.snapshot()?;
    let mut config = snapshot.config.clone();
    let config_changed = config.normalize_game_folders();
    let folders = config.game_folder_roots();
    struct FolderScan {
        configured: String,
        root: Option<PathBuf>,
        complete: bool,
        versions: Vec<crate::models::InstalledVersion>,
    }
    let mut scans = Vec::new();
    for folder in folders {
        match crate::processes::configured_game_root(Path::new(&folder)) {
            Ok(root) => {
                let versions = crate::minecraft::scan_versions_at_root_with_owned(
                    &root,
                    &config.download_source,
                    Some(&state.data_dir),
                    Some(&snapshot.owned_profiles),
                );
                let listed: std::collections::HashSet<_> = versions.iter().map(|v| v.id.as_str()).collect();
                let unseen = snapshot.instances.iter().any(|item| {
                    item.is_version_folder()
                        && crate::models::same_game_folder_path(&item.game_folder, &folder)
                        && !listed.contains(item.version_id.as_str())
                });
                let complete = unseen && safe_join(&root, "versions")
                    .is_ok_and(|path| fs::read_dir(path).is_ok_and(complete_version_listing));
                scans.push(FolderScan {
                    configured: folder,
                    root: Some(root),
                    complete,
                    versions,
                });
            }
            Err(_) => scans.push(FolderScan {
                configured: folder,
                root: None,
                complete: false,
                versions: Vec::new(),
            }),
        }
    }
    let now = chrono::Utc::now();
    let missing_grace = chrono::Duration::days(30);
    scanned();
    // The profile can be visible while game data is still split across folders.
    let pending = pending_conversions(state)?;
    for scan in &mut scans {
        if let Some(root) = &scan.root {
            scan.versions.retain(|version| !pending.iter().any(|journal| journal.reserves_version(root, &version.id)));
        }
    }
    let active_versions = scans
        .iter()
        .find(|scan| {
            crate::models::same_game_folder_path(&scan.configured, &config.game_directory)
        })
        .map(|scan| scan.versions.clone())
        .unwrap_or_default();
    let published_packs = state.control.deferred_pack_directories(&config);
    let mut folders_changed = false;
    let mut expired_icons = Vec::new();
    let reconciled = state.update(|data| {
        if data.config.game_folder_roots() != snapshot.config.game_folder_roots() {
            folders_changed = true;
            return Err(crate::errors::STORAGE_STATE_CHANGED.into());
        }
        if config_changed {
            data.config.normalize_game_folders();
        }
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut changed = config_changed;
        let mut replaced_loaders = Vec::new();
        for scan in &scans {
            let Some(root) = scan.root.as_deref() else {
                continue;
            };
            // Every folder with its own `<name>.json` is an instance, even when
            // its parent or client jar is missing: its worlds and settings must
            // not disappear. Only a deleted profile counts as a missing folder.
            for version in &scan.versions {
                let name = version.id.clone();
                let existing = data.instances.iter().position(|instance| {
                    matches_version_folder(instance, &scan.configured, &name)
                });
                let index = if let Some(index) = existing {
                    index
                } else {
                    let id = version_instance_id(&scan.configured, &name);
                    if let Some(index) = data.instances.iter().position(|instance| {
                        instance.is_version_folder() && instance.id == id
                    }) {
                        index
                    } else {
                        let (isolated, directory) =
                            decide_version_isolation(root, &name, data.config.version_isolation)?;
                        let loader = version.loader.clone();
                        let loader_version = version.loader_version.clone();
                        let instance = Instance {
                            id,
                            name: name.clone(),
                            version_id: name.clone(),
                            game_directory: crate::storage::display_profile_path(&directory),
                            created_at: now.to_rfc3339(),
                            last_played: None,
                            category: "normal".into(),
                            loader,
                            loader_version,
                            kind: "version".into(),
                            game_folder: scan.configured.clone(),
                            isolated,
                            hidden: false,
                            folder_missing_since: None,
                            issue: version.reason_code.clone(),
                            derived_from: None,
                            ..Default::default()
                        };
                        data.instances.push(instance);
                        changed = true;
                        data.instances.len() - 1
                    }
                };
                let record = &mut data.instances[index];
                seen.insert(record.id.clone());
                // Recovery validates the exact identity saved before the swap.
                if !matches!(backup_folder(state, &record.id).and_then(|folder| read_intent(&folder)), Ok(None)) {
                    continue;
                }
                if record.folder_missing_since.take().is_some() {
                    changed = true;
                }
                if record.version_id != name {
                    if record.isolated {
                        let directory = safe_join(root, &format!("versions/{name}"))?;
                        set_version_directory(record, &crate::storage::display_profile_path(&directory));
                    }
                    record.version_id.clone_from(&name);
                    changed = true;
                }
                if !crate::models::same_game_folder_path(&record.game_folder, &scan.configured) {
                    // The configured spelling changed; keep the same record and
                    // re-root its stored game directory under the new spelling.
                    if let Some(relative) = crate::processes::directory_tail(
                        Path::new(&record.game_directory),
                        Path::new(&record.game_folder),
                    ) {
                        if let Ok(rebased) = checked_absolute(&root.join(relative)) {
                            record.game_directory =
                                crate::storage::display_profile_path(&rebased);
                        }
                    }
                    record.game_folder = scan.configured.clone();
                    changed = true;
                }
                // Publication may have replaced a deleted shared version before
                // register_version_instance could switch it to the pack directory.
                if !published_packs.is_empty() {
                    let directory = root.join("versions").join(&name);
                    if published_packs.contains(&directory) {
                        replaced_loaders.push((&scan.configured, &version.id));
                        if record.hidden || !record.isolated || Path::new(&record.game_directory) != directory {
                            record.hidden = false;
                            set_version_directory(record, &crate::storage::display_profile_path(&directory));
                            record.isolated = true;
                            changed = true;
                        }
                    }
                }
                let vanilla = record.loader == "vanilla";
                let detected_loader = version.loader.as_str();
                let detected_version = version.loader_version.as_str();
                if record.loader.is_empty() || (vanilla && detected_loader != "vanilla") {
                    if detected_loader != record.loader {
                        record.loader = detected_loader.to_owned();
                        record.loader_version = detected_version.to_owned();
                        changed = true;
                    }
                } else if !vanilla && record.loader_version.is_empty() {
                    if detected_loader == record.loader && !detected_version.is_empty() {
                        record.loader_version = detected_version.to_owned();
                        changed = true;
                    }
                } else if !vanilla && record.isolated {
                    // An installer can replace an inherited parent before the
                    // switch ever reaches the child's profile commit.
                    if let Some((kind, build, _)) = version.effective_loader.as_ref().filter(|(kind, build, embedded)| {
                        !embedded && !build.is_empty()
                            && (record.loader != *kind || record.loader_version != *build)
                    }) {
                        if require_no_pending_restore_for(state, record).is_ok() {
                            record.loader = kind.clone();
                            record.loader_version = build.clone();
                            changed = true;
                        }
                    }
                }
                if record.issue != version.reason_code {
                    record.issue = version.reason_code.clone();
                    changed = true;
                }
            }
        }
        let mut expired = Vec::new();
        let mut released = Vec::new();
        for (index, instance) in data.instances.iter_mut().enumerate() {
            if !instance.is_version_folder() || seen.contains(&instance.id) {
                continue;
            }
            if pending.iter().any(|journal| journal.instance_id != instance.id
                && journal.reserves_version(Path::new(&instance.game_folder), &instance.version_id))
            {
                instance.folder_missing_since = Some(String::new());
                continue;
            }
            let Some(root) = scans.iter().find(|scan| {
                scan.complete && crate::models::same_game_folder_path(&scan.configured, &instance.game_folder)
            }).and_then(|scan| scan.root.as_deref()) else { continue };
            let Ok(folder) = safe_join(root, &format!("versions/{}", instance.version_id)) else { continue };
            match folder.try_exists() {
                Err(_) => continue,
                Ok(true) => {
                    let Ok(profile) = safe_join(&folder, &format!("{}.json", instance.version_id)) else { continue };
                    if matches!(profile.try_exists(), Ok(false)) {
                        // A missing profile hides the instance, but only a missing directory starts the timer.
                        instance.folder_missing_since = Some(String::new());
                        instance.issue = None;
                    }
                    continue;
                }
                Ok(false) => (),
            }
            if instance.folder_missing_since.as_deref().is_none_or(str::is_empty) {
                instance.folder_missing_since = Some(now.to_rfc3339());
                instance.issue = None;
                if let Some(parent) = &instance.derived_from {
                    released.push((parent.clone(), instance.game_folder.clone()));
                }
                changed = true;
            }
            let expired_at = instance
                .folder_missing_since
                .as_deref()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .is_some_and(|value| now.signed_duration_since(value) > missing_grace);
            // A swap can leave the live directory parked until explicit recovery.
            if expired_at && matches!(
                backup_folder(state, &instance.id).and_then(|folder| read_intent(&folder)),
                Ok(None)
            ) {
                expired.push(index);
            }
        }
        for (parent, folder) in released {
            release_loader_parent(data, &parent, &folder);
        }
        for index in expired.into_iter().rev() {
            if let Some(icon) = data.instances.remove(index).icon_path {
                expired_icons.push(icon);
            }
            changed = true;
        }
        // 2. Records written before this model have no kind; they are managed
        //    instances and must keep working unchanged.
        for instance in &mut data.instances {
            if !instance.is_version_folder() && instance.kind.is_empty() {
                instance.kind = "managed".into();
                changed = true;
            }
        }
        // 3. A loader profile that only exists because a named instance was
        //    published from it is kept on disk but hidden. Restoring it clears
        //    the reference, so the user's choice survives the next scan.
        // A published pack may have reused a deleted loader's folder name.
        for child in &mut data.instances {
            let Some(parent) = child.derived_from.as_deref() else { continue };
            if replaced_loaders.iter().any(|(folder, name)| {
                crate::models::same_game_folder_path(&child.game_folder, folder)
                    && same_version_folder(Path::new(folder), parent, name)
            }) {
                child.derived_from = None;
                changed = true;
            }
        }
        let parent_keys: std::collections::HashSet<(String, String)> = data
            .instances
            .iter()
            .filter(|instance| !instance.hidden && instance.folder_missing_since.is_none())
            .filter_map(|instance| {
                instance
                    .derived_from
                    .as_ref()
                    .map(|parent| (normalized_folder_identity(&instance.game_folder), parent.clone()))
            })
            .collect();
        for instance in &mut data.instances {
            if !instance.is_version_folder()
                || instance.hidden
                || !parent_keys.contains(&(
                    normalized_folder_identity(&instance.game_folder),
                    instance.version_id.clone(),
                ))
            {
                continue;
            }
            instance.hidden = true;
            changed = true;
        }
        Ok(changed)
    });
    if folders_changed {
        return Ok(None);
    }
    reconciled?;
    for icon in expired_icons {
        release_unused_icon(state, Some(&icon));
    }
    Ok(Some(InstanceScanReport { active_versions }))
}

pub(crate) fn sha256(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("无法读取实例文件：{e}"))?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 128 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|e| format!("读取实例文件失败：{e}"))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InventoryScope {
    All,
    Instance,
}

fn is_runtime_scratch(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    #[cfg(windows)]
    return name.eq_ignore_ascii_case(std::ffi::OsStr::new(".launcher-temp"));
    #[cfg(not(windows))]
    return name == ".launcher-temp";
}

// Match scratch_owner's canonical run and quarantine names, and the kept native libraries, only.
fn runtime_directory_name(path: &Path) -> bool {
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

fn collect_files_in_scope(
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
            crate::modpacks::pack_update::at(&path, "entry");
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

fn copy_into_snapshot(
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

#[cfg(test)]
pub(crate) fn build_instance(
    name: &str,
    version_id: &str,
    directory: &Path,
    loader: &str,
    loader_version: &str,
) -> Result<Instance, String> {
    validate_name(name)?;
    validate_id(version_id)?;
    serde_json::from_value(json!({
        "id": uuid::Uuid::new_v4().to_string(), "name": name.trim(),
        "versionId": version_id, "gameDirectory": directory.to_string_lossy(),
        "createdAt": chrono::Utc::now().to_rfc3339(), "lastPlayed": null,
        "category":"整合包", "iconPath":null, "notes":"",
        "loader":loader, "loaderVersion":loader_version, "totalPlayTime":0
    }))
    .map_err(|e| e.to_string())
}

/// A record for an imported `versions/<folder>/` instance.
pub(crate) fn build_version_instance(
    display_name: &str,
    folder: &str,
    directory: &Path,
    game_folder: &str,
    loader: &str,
    loader_version: &str,
) -> Result<Instance, String> {
    validate_name(display_name)?;
    validate_id(folder)?;
    Ok(Instance {
        id: version_instance_id(game_folder, folder),
        name: display_name.trim().to_owned(),
        version_id: folder.to_owned(),
        game_directory: crate::storage::display_profile_path(directory),
        created_at: chrono::Utc::now().to_rfc3339(),
        last_played: None,
        category: "整合包".into(),
        loader: loader.into(),
        loader_version: loader_version.into(),
        kind: "version".into(),
        game_folder: game_folder.into(),
        isolated: true,
        hidden: false,
        folder_missing_since: None,
        ..Default::default()
    })
}

/// Register an imported version-folder instance. A hidden record for the same
/// folder (kept while its folder was missing) is revived with the new files.
pub(crate) fn register_version_instance(
    state: &LauncherState,
    value: Instance,
) -> Result<Instance, String> {
    require_no_pending_conversion(state, &value)?;
    state.update(|data| {
        if let Some(existing) = data.instances.iter_mut().find(|item| {
            item.id == value.id || matches_version_folder(item, &value.game_folder, &value.version_id)
        }) {
            existing.hidden = false;
            existing.folder_missing_since = None;
            set_version_directory(existing, &value.game_directory);
            if value.icon_path.is_some() && existing.icon_path.as_deref().is_none_or(|path| {
                crate::instance_icon::pack_icon_relative(Path::new(&existing.game_directory), Path::new(path)).is_some()
            }) {
                existing.icon_path.clone_from(&value.icon_path);
            }
            existing.version_id.clone_from(&value.version_id);
            existing.name.clone_from(&value.name);
            existing.loader.clone_from(&value.loader);
            existing.loader_version.clone_from(&value.loader_version);
            existing.kind = "version".into();
            existing.game_folder.clone_from(&value.game_folder);
            existing.isolated = true;
            existing.derived_from.clone_from(&value.derived_from);
            return Ok(existing.clone());
        }
        if data
            .instances
            .iter()
            .any(|item| item.game_directory == value.game_directory)
        {
            return Err("实例已经登记，已保留其目录".into());
        }
        data.instances.push(value.clone());
        Ok(value)
    })
}

pub(crate) fn register(state: &LauncherState, value: Instance) -> Result<Instance, String> {
    state.update(|data| {
        if data
            .instances
            .iter()
            .any(|item| item.id == value.id || item.game_directory == value.game_directory)
        {
            return Err("实例已经登记，已保留其目录".into());
        }
        data.instances.push(value.clone());
        Ok(value)
    })
}

fn validate_name(name: &str) -> Result<(), String> {
    if name.trim().is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("实例名称须为 1 至 80 个可见字符".into());
    }
    Ok(())
}

/// The runtime-reset and memory part of an instance update, in apply order.
fn runtime_memory_changes(
    reset_runtime: bool,
    max_memory_mb: Option<u32>,
    memory_mode: Option<String>,
    min_memory_mb: Option<u32>,
    clear_min_memory: bool,
    clear_max_memory: bool,
) -> Result<Vec<(String, Value)>, String> {
    let mut changes: Vec<(String, Value)> = Vec::new();
    if reset_runtime {
        for field in [
            "maxMemoryMb",
            "memoryMode",
            "minMemoryMb",
            "javaPath",
            "jvmArguments",
            "screenWidth",
            "screenHeight",
            "gameProxyMode",
        ] {
            changes.push((field.into(), Value::Null));
        }
    }
    if let Some(memory) = max_memory_mb {
        if !(512..=65536).contains(&memory) {
            return Err("实例内存需要在 512–65536 MB 之间".into());
        }
        changes.push(("maxMemoryMb".into(), json!(memory)));
    } else if clear_max_memory {
        changes.push(("maxMemoryMb".into(), Value::Null));
    }
    if let Some(mode) = memory_mode {
        if mode == "inherit" {
            changes.retain(|(key, _)| key != "maxMemoryMb");
            changes.push(("maxMemoryMb".into(), Value::Null));
            changes.push(("memoryMode".into(), Value::Null));
        } else {
            crate::memory::validate_mode(&mode)?;
            changes.push(("memoryMode".into(), json!(mode)));
        }
    }
    if clear_min_memory || min_memory_mb.is_some() {
        changes.push(("minMemoryMb".into(), json!(min_memory_mb)));
    }
    Ok(changes)
}

fn replace_metadata(value: &mut Instance, changes: &[(String, Value)]) -> Result<(), String> {
    let mut json = serde_json::to_value(&*value).map_err(|e| e.to_string())?;
    let object = json.as_object_mut().ok_or("实例信息无效")?;
    for (key, value) in changes {
        object.insert(key.clone(), value.clone());
    }
    *value = serde_json::from_value(json).map_err(|e| e.to_string())?;
    Ok(())
}

pub(crate) async fn update_instance_notes_inner(
    state: &LauncherState,
    instance_id: &str,
    notes: Option<String>,
    category: Option<String>,
) -> Result<Instance, String> {
    if notes.is_none() && category.is_none() {
        return Err("请至少提供备注或分类中的一项".into());
    }
    if let Some(ref cat) = category {
        if cat.chars().count() > 64 || cat.chars().any(char::is_control) {
            return Err("分类须少于 64 个可见字符".into());
        }
    }
    if let Some(ref text) = notes {
        if text.chars().count() > 4000 {
            return Err("备注须少于 4000 个字符".into());
        }
    }
    let _operation = state.operation.lock().await;
    require_no_pending_restore(state, instance_id)?;
    state.update(|data| {
        let target = data
            .instances
            .iter_mut()
            .find(|item| item.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        if let Some(cat) = category {
            let trimmed = cat.trim();
            target.category = if trimmed.is_empty() {
                "normal".into()
            } else {
                trimmed.to_owned()
            };
        }
        if let Some(text) = notes {
            target.notes = text;
        }
        Ok(target.clone())
    })
}

fn window_size_changes(
    changes: &mut Vec<(String, Value)>,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
    clear_window_size: bool,
) -> Result<(), String> {
    for (field, value, minimum) in [
        ("screenWidth", screen_width, 320),
        ("screenHeight", screen_height, 240),
    ] {
        if let Some(value) = value {
            if !(minimum..=16384).contains(&value) {
                return Err("实例窗口尺寸超出范围".into());
            }
            changes.push((field.into(), json!(value)));
        } else if clear_window_size {
            // An emptied box follows the launcher again; the other may keep its number.
            changes.push((field.into(), Value::Null));
        }
    }
    Ok(())
}

fn path_choice_changed(previous: Option<&str>, requested: &str) -> bool {
    !crate::storage::same_optional_profile_path(Some(requested), previous)
}

#[tauri::command]
pub async fn update_instance(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    name: Option<String>,
    category: Option<String>,
    notes: Option<String>,
    icon_path: Option<String>,
    max_memory_mb: Option<u32>,
    memory_mode: Option<String>,
    min_memory_mb: Option<u32>,
    clear_min_memory: Option<bool>,
    clear_max_memory: Option<bool>,
    java_path: Option<String>,
    jvm_arguments: Option<String>,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
    clear_window_size: Option<bool>,
    reset_runtime: Option<bool>,
    game_proxy_mode: Option<String>,
    request_id: Option<String>,
) -> crate::errors::AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let previous = instance(&state.snapshot()?, &instance_id)?;
            // Checked again under the lock; this one only spares a native dialog.
            require_no_pending_restore(&state, &instance_id)?;
            let java_path = if let Some(path) = java_path.filter(|path| path_choice_changed(previous.java_path.as_deref(), path)) {
                if path.trim().is_empty() { Some(path) }
                else {
                    let chosen = grants.choose_or_confirm(PathUse::Java, path.trim(), &window, true).await?;
                    Some(crate::storage::display_profile_path(&chosen))
                }
            } else { None };
            let _operation = state.operation.lock().await;
            require_no_pending_restore(&state, &instance_id)?;
            let current = instance(&state.snapshot()?, &instance_id)?;
            if !crate::storage::same_optional_profile_path(current.java_path.as_deref(), previous.java_path.as_deref())
                || !crate::storage::same_optional_profile_path(current.icon_path.as_deref(), previous.icon_path.as_deref())
            {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
            let mut changes = runtime_memory_changes(
                reset_runtime.unwrap_or(false),
                max_memory_mb,
                memory_mode,
                min_memory_mb,
                clear_min_memory.unwrap_or(false),
                clear_max_memory.unwrap_or(false),
            )?;
            if let Some(mode) = game_proxy_mode {
                let value = if mode == "default" {
                    Value::Null
                } else {
                    let config = state.snapshot()?.config;
                    crate::network::Settings::from_config(&config)
                        .and_then(|proxy| proxy.validate_game_save(&mode))
                        .map_err(crate::errors::AppError::from)?;
                    json!(mode)
                };
                changes.push(("gameProxyMode".into(), value));
            }
            let global = state.snapshot()?.config;
            let mut candidate = current.clone();
            replace_metadata(&mut candidate, &changes)?;
            crate::memory::validate_instance_memory(&global, &current, &candidate)?;
            if let Some(java) = java_path {
                let java = java.trim();
                if java.is_empty() {
                    changes.push(("javaPath".into(), Value::Null));
                } else {
                    let path = checked_absolute(Path::new(java))?;
                    if !path.is_file() {
                        return Err("所选 Java 可执行文件不存在".into());
                    }
                    changes.push(("javaPath".into(), json!(java)));
                }
            }
            if let Some(args) = jvm_arguments {
                if args.len() > 8192 || args.contains(['\0', '\r', '\n']) {
                    return Err("JVM 参数过长或包含非法字符".into());
                }
                crate::memory::validate_changed_heap_arguments(current.jvm_arguments.as_deref().unwrap_or(""), &args)?;
                changes.push((
                    "jvmArguments".into(),
                    if args.trim().is_empty() {
                        Value::Null
                    } else {
                        json!(args)
                    },
                ));
            }
            window_size_changes(&mut changes, screen_width, screen_height, clear_window_size.unwrap_or(false))?;
            if let Some(name) = name {
                validate_name(&name)?;
                changes.push(("name".into(), json!(name.trim())));
            }
            if let Some(category) = category {
                if category.chars().count() > 64 || category.chars().any(char::is_control) {
                    return Err("分类须少于 64 个可见字符".into());
                }
                changes.push(("category".into(), json!(category.trim())));
            }
            if let Some(notes) = notes {
                if notes.chars().count() > 4000 {
                    return Err("备注不能超过 4000 个字符".into());
                }
                changes.push(("notes".into(), json!(notes)));
            }
            // The icon picker grants a single save. Validate the other fields first.
            if let Some(icon) = icon_path.filter(|path| path_choice_changed(current.icon_path.as_deref(), path)) {
                if icon.trim().is_empty() {
                    changes.push(("iconPath".into(), Value::Null));
                } else {
                    let source = grants.consume(PathUse::InstanceIcon, &icon, &window)?;
                    return save_instance_changes(&state, &current, changes, Some(source));
                }
            }
            save_instance_changes(&state, &current, changes, None)
        })
        .await
}

const ICON_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "ico"];

#[derive(Default)]
struct PendingIcon(Option<PathBuf>);

impl Drop for PendingIcon {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            if let Err(error) = retry_transient_io(|| fs::remove_file(path)) {
                eprintln!("[voxelight/instances] could not remove {}: {error}", path.display());
            }
        }
    }
}

fn custom_icon_path(state: &LauncherState, icon: &str) -> Option<PathBuf> {
    let path = Path::new(icon);
    if path.parent()? != state.data_dir.join("instance-icons")
        || !ICON_EXTENSIONS.contains(&path.extension()?.to_str()?)
        || stage_token(path.file_stem()?.to_str()?, "")?.get_version_num() != 4
        || !fs::symlink_metadata(path).ok()?.is_file()
    {
        return None;
    }
    checked_absolute(path).ok()
}

// A local backup records the path to a custom icon, not its bytes. A
// previous instance may also have shared that icon with another instance.
pub(crate) fn icon_is_referenced(state: &LauncherState, icon: &str) -> Result<bool, String> {
    let uses_icon = |item: &Instance| item.icon_path.as_deref()
        .is_some_and(|other| crate::models::same_game_folder_path(icon, other));
    if state.snapshot()?.instances.iter().any(uses_icon) {
        return Ok(true);
    }
    let root = state.data_dir.join("instance-backups");
    if !directory_present(&root)? {
        return Ok(false);
    }
    for folder in fs::read_dir(root).map_err(|e| e.to_string())? {
        let folder = folder.map_err(|e| e.to_string())?;
        if !folder.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        let folder = checked_absolute(&folder.path())?;
        for entry in fs::read_dir(folder).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().and_then(|s| s.to_str()) == Some("zip")
                && path.file_stem().and_then(|s| s.to_str()).is_some_and(|id| Uuid::parse_str(id).is_ok())
                && uses_icon(&read_backup(&path)?.instance)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub(crate) fn release_unused_icon(state: &LauncherState, icon: Option<&str>) {
    let Some(icon) = icon else { return };
    if let Some(path) = custom_icon_path(state, icon) {
        // If even one backup cannot be checked, keep the image.
        if matches!(icon_is_referenced(state, icon), Ok(false)) {
            drop(PendingIcon(Some(path)));
        }
    }
}

fn save_instance_changes(
    state: &LauncherState,
    current: &Instance,
    mut changes: Vec<(String, Value)>,
    source: Option<PathBuf>,
) -> AppResult<Instance> {
    let mut pending = PendingIcon::default();
    if let Some(source) = source {
        let extension = source
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !ICON_EXTENSIONS.contains(&extension.as_str())
            || !source.is_file()
            || fs::metadata(&source).map_err(|e| e.to_string())?.len() > 2 * 1024 * 1024
        {
            return Err("图标须为不超过 2 MiB 的 PNG、JPEG、WebP 或 ICO 文件".into());
        }
        let root = checked_absolute(&state.data_dir.join("instance-icons"))?;
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let target = safe_join(&root, &format!("{}.{}", uuid::Uuid::new_v4(), extension))?;
        let copy_error = |e: std::io::Error| format!("保存实例图标失败：{e}");
        let mut input = fs::File::open(source).map_err(copy_error)?;
        let mut output = fs::File::create_new(&target).map_err(copy_error)?;
        pending.0 = Some(target.clone());
        std::io::copy(&mut input, &mut output).map_err(copy_error)?;
        changes.push(("iconPath".into(), json!(crate::storage::display_profile_path(&target))));
    }
    let (saved, previous) = state.update(|data| {
        let value = data.instances.iter_mut().find(|i| i.id == current.id).ok_or("实例不存在")?;
        let previous = value.icon_path.clone();
        replace_metadata(value, &changes)?;
        let saved = value.clone();
        Ok((saved, previous))
    }).map_err(crate::errors::expected)?;
    pending.0 = None;
    if saved.icon_path != previous {
        release_unused_icon(state, previous.as_deref());
    }
    Ok(saved)
}

fn normalize_target_loader(loader: &str) -> Result<String, String> {
    let normalized = loader.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "vanilla" | "fabric" | "quilt" | "forge" | "neoforge" | "optifine" => Ok(normalized),
        _ => Err("不支持的加载器；请选择原版、Fabric、Quilt、Forge、NeoForge 或 OptiFine".into()),
    }
}

pub(crate) fn resolve_instance_game_version(
    state: &LauncherState,
    current: &Instance,
) -> Result<String, String> {
    let config = state.snapshot()?.config;
    // An unrelated profile in the active folder can have the same name.
    crate::commands::require_active_loader_folder(&config, current)
        .map_err(|_| format!("{}{}", crate::errors::RETRY_OTHER_FOLDER_PREFIX, current.game_folder))?;
    if let Ok(root) = crate::processes::configured_game_root(Path::new(&config.game_directory)) {
        if let Ok((game_version, _)) = crate::resources::context_for_version_for(state, &root, &current.version_id) {
            validate_id(&game_version)?;
            return Ok(game_version);
        }
    }
    let current_loader = current.loader.trim().to_ascii_lowercase();
    if current_loader.is_empty() || current_loader == "vanilla" {
        validate_id(&current.version_id)?;
        return Ok(current.version_id.clone());
    }
    Err(BASE_VERSION_UNKNOWN.into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoaderSwitchIntent {
    profile: String,
    original: String,
    replacement: String,
    loader: String,
    loader_version: String,
    derived_from: Option<String>,
}

fn set_loader_parent(data: &mut Persisted, index: usize, derived_from: Option<String>) {
    let value = &mut data.instances[index];
    if value.derived_from != derived_from {
        let released = std::mem::replace(&mut value.derived_from, derived_from);
        let game_folder = value.game_folder.clone();
        if let Some(parent) = released {
            release_loader_parent(data, &parent, &game_folder);
        }
    }
}

/// Run under the profile lock before the first scan. Never grant ownership
/// to an external edit, or infer a switch from just the folder name.
pub(crate) fn recover_loader_switches(data: &mut Persisted) -> bool {
    let mut changed = false;
    for (id, intent) in std::mem::take(&mut data.pending_loader_switches) {
        let Some(index) = data.instances.iter().position(|item| item.id == id && item.is_version_folder()) else {
            changed = true;
            continue;
        };
        let item = &data.instances[index];
        let folder = &item.version_id;
        let live = crate::processes::configured_game_root(Path::new(&item.game_folder))
            .and_then(|root| safe_join(&root, &format!("versions/{folder}/{folder}.json")))
            .ok()
            .filter(|path| owned_profile_key(path) == intent.profile)
            .and_then(|path| crate::minecraft::read_local_profile(&path, folder).ok());
        let Some(bytes) = live else {
            // An offline game folder can be checked on a later start.
            data.pending_loader_switches.insert(id, intent);
            continue;
        };
        changed = true;
        let hash = sha256_bytes(&bytes);
        if hash == intent.replacement {
            data.owned_profiles.insert(intent.profile, hash);
            data.instances[index].loader = intent.loader;
            data.instances[index].loader_version = intent.loader_version;
            set_loader_parent(data, index, intent.derived_from);
        } else if hash != intent.original {
            eprintln!("[voxelight/instances] profile changed during loader switch for {id}");
        }
    }
    changed
}

/// The loader metadata write. Only record_loader_change calls it, after the
/// loader is installed and its pre-switch backup (if any) is on disk. Return
/// whether the installed version or the child's own profile changed.
fn apply_instance_loader_update(
    state: &LauncherState,
    instance_id: &str,
    new_version_id: &str,
    new_loader: &str,
    new_loader_version: &str,
    parents: &crate::commands::LoaderParents,
) -> Result<(Instance, bool), String> {
    apply_instance_loader_update_using(
        state, instance_id, new_version_id, new_loader, new_loader_version, parents,
        || {},
    )
}

fn apply_instance_loader_update_using(
    state: &LauncherState,
    instance_id: &str,
    new_version_id: &str,
    new_loader: &str,
    new_loader_version: &str,
    parents: &crate::commands::LoaderParents,
    before_commit: impl FnOnce(),
) -> Result<(Instance, bool), String> {
    validate_id(new_version_id)?;
    let normalized_loader = normalize_target_loader(new_loader)?;
    if normalized_loader != "vanilla" {
        validate_id(new_loader_version)?;
    }
    let current = instance(&state.snapshot()?, instance_id)?;
    let installs = |loader: &EffectiveLoader| loader.kind == normalized_loader && loader.build == new_loader_version;
    let switchable = current.is_version_folder() && normalized_loader != "vanilla";
    // The build the instance had before: a repair. Its own profile stays, apart from the loader's libraries in it.
    let repaired = switchable.then_some(parents.loader.as_ref()).flatten().filter(|loader| installs(loader));
    // The parent was replaced in place: the child follows it, and the build did change.
    let keep_child = repaired.is_some()
        || switchable && effective_loader(&current).is_some_and(|loader| !loader.embedded && installs(&loader));
    let refreshed = match repaired {
        Some(loader) if loader.embedded => {
            let root = crate::processes::configured_game_root(Path::new(&current.game_folder))?;
            crate::commands::refresh_loader_libraries(state, &root, &current, new_version_id, &normalized_loader)?
                .map(|profile| (root, profile))
        }
        _ => None,
    };
    if repaired.is_some() && refreshed.is_none()
        && current.loader == normalized_loader && current.loader_version == new_loader_version
    {
        return Ok((current, false));
    }
    let derived_from = if keep_child {
        current.derived_from.clone()
    } else {
        parents.after_switch(&current, new_version_id)
    };
    let effective_version_id = if current.is_version_folder() {
        current.version_id.as_str()
    } else {
        new_version_id
    };
    validate_id(effective_version_id)?;
    let changes = vec![
        ("versionId".into(), json!(effective_version_id)),
        ("loader".into(), json!(normalized_loader)),
        (
            "loaderVersion".into(),
            json!(if normalized_loader == "vanilla" { "" } else { new_loader_version }),
        ),
    ];
    let prepare = |path: &Path, original: &[u8], replacement: &[u8]| {
        let intent = LoaderSwitchIntent {
            profile: owned_profile_key(path),
            original: sha256_bytes(original),
            replacement: sha256_bytes(replacement),
            loader: normalized_loader.clone(),
            loader_version: if normalized_loader == "vanilla" { String::new() } else { new_loader_version.into() },
            derived_from: derived_from.clone(),
        };
        state.update(|data| {
            data.pending_loader_switches.insert(instance_id.into(), intent);
            Ok(())
        })
    };
    let commit = |profile: Option<(&Path, &[u8])>| {
        before_commit();
        state.update(|data| {
            data.pending_loader_switches.remove(instance_id);
            if let Some((path, bytes)) = profile {
                data.owned_profiles.insert(owned_profile_key(path), sha256_bytes(bytes));
            }
            let index = data
                .instances
                .iter()
                .position(|i| i.id == instance_id)
                .ok_or("实例不存在")?;
            replace_metadata(&mut data.instances[index], &changes)?;
            set_loader_parent(data, index, derived_from.clone());
            let updated = data.instances[index].clone();
            let changed = if current.is_version_folder() {
                repaired.is_none()
            } else {
                installed_loader(&updated) != installed_loader(&current)
            };
            Ok((updated, changed))
        })
    };
    let result = if let Some(update) = &parents.standalone {
        update.replace(
            state, &current, new_version_id, new_loader_version, prepare,
            |path, bytes| commit(Some((path, bytes))),
        )
    } else if let Some((root, profile)) = &refreshed {
        crate::commands::replace_version_folder_profile(
            root, &current.version_id, profile, prepare, |path, bytes| commit(Some((path, bytes))),
        )
    } else if current.is_version_folder() && !keep_child {
        crate::commands::rewrite_version_folder_profile_with(
            state, &current, new_version_id, &normalized_loader, prepare,
            |path, bytes| commit(Some((path, bytes))),
        )
    } else {
        return commit(None);
    };
    if result.as_ref().is_err_and(|error| !error.starts_with(crate::errors::LOADER_ROLLBACK_FAILED_PREFIX)) {
        let _ = state.update(|data| {
            data.pending_loader_switches.remove(instance_id);
            Ok(())
        });
    }
    result
}

/// The loader folder a named instance hid becomes a normal version again once
/// no visible instance in its game folder derives from it any more.
pub(crate) fn release_loader_parent(data: &mut Persisted, parent: &str, game_folder: &str) {
    let still_derived = data.instances.iter().any(|other| {
        !other.hidden
            && other.folder_missing_since.is_none()
            && other
                .derived_from
                .as_deref()
                .is_some_and(|value| value.eq_ignore_ascii_case(parent))
            && crate::models::same_game_folder_path(&other.game_folder, game_folder)
    });
    if still_derived {
        return;
    }
    set_loader_parent_hidden(data, parent, game_folder, false);
}

fn set_loader_parent_hidden(data: &mut Persisted, parent: &str, game_folder: &str, hidden: bool) {
    if let Some(record) = data.instances.iter_mut().find(|other| {
        other.is_version_folder()
            && other.version_id.eq_ignore_ascii_case(parent)
            && crate::models::same_game_folder_path(&other.game_folder, game_folder)
    }) {
        record.hidden = hidden;
    }
}

/// The loader a version folder starts with, read from its files.
pub(crate) struct EffectiveLoader {
    kind: String,
    build: String,
    /// In the instance's own profile, not in a parent's.
    embedded: bool,
}

/// `None` when the profile cannot be read, or names another loader or build than its parent.
fn effective_loader(current: &Instance) -> Option<EffectiveLoader> {
    let root = crate::processes::configured_game_root(Path::new(&current.game_folder)).ok()?;
    let id = &current.version_id;
    let path = safe_join(&root, &format!("versions/{id}/{id}.json")).ok()?;
    let bytes = crate::minecraft::read_local_profile(&path, id).ok()?;
    let profile = crate::merged_profile::normalized(crate::minecraft::parse_json(&bytes).ok()?);
    let parent = crate::merged_profile::parent(&profile, id)?;
    let (game, loader, build) = crate::resources::installed_version(&root, parent).ok()?;
    if let Some((kind, version)) = crate::resources::profile_loader(&profile) {
        let version = version.strip_prefix(&format!("{game}-")).unwrap_or(&version);
        if loader == "vanilla" && !version.is_empty() {
            return Some(EffectiveLoader { kind: kind.into(), build: version.into(), embedded: true });
        }
        if kind != loader || (!version.is_empty() && version != build) {
            return None;
        }
    }
    Some(EffectiveLoader { kind: loader, build, embedded: false })
}

/// Files are kept during a loader switch, but worlds opened with a different
/// loader can permanently lose modded blocks, items, entities and inventories.
/// Reinstalling the loader and version the instance already uses changes
/// neither, so it needs no backup. An empty or "latest" version may resolve to
/// another build, so it counts as a change; when it resolves to the build the
/// instance already has, record_loader_change removes that backup again.
fn loader_switch_needs_backup(
    current: &Instance,
    target_loader: &str,
    target_version: &str,
) -> bool {
    let (_, current_loader, current_version) = installed_loader(current);
    let target_loader = target_loader.trim().to_ascii_lowercase();
    if target_loader == "vanilla" {
        return current_loader != target_loader;
    }
    let target_version = target_version.trim();
    if target_version.is_empty() || target_version == "latest" {
        return true;
    }
    if current.is_version_folder() {
        return !effective_loader(current).is_some_and(|loader| loader.kind == target_loader && loader.build == target_version);
    }
    current_loader != target_loader || target_version != current_version
}

/// A cancelled backup is the user's Cancel, not a backup failure; every other
/// error keeps its reason behind the prefix that errors.rs turns into a code.
pub(crate) fn loader_backup_error(error: String) -> String {
    if error == crate::downloads::CANCELLED {
        error
    } else {
        format!("{LOADER_BACKUP_FAILED_PREFIX}{error}")
    }
}

/// The backup taken before a loader switch, before anything is downloaded or
/// installed: a refusal costs nothing, and the reason reaches the user.
async fn backup_before_loader_change(
    state: &Arc<LauncherState>,
    value: &Instance,
) -> Result<InstanceBackup, String> {
    let state = state.clone();
    let value = value.clone();
    tokio::task::spawn_blocking(move || loader_switch_backup(&state, &value, &available_space))
        .await
        .map_err(|e| format!("备份任务异常：{e}"))
        .and_then(|result| result)
        .map_err(loader_backup_error)
}

/// The loader install a registration names, as a switch compares it: the
/// version id, the loader (empty is vanilla) and, for a loader, its version.
fn installed_loader(value: &Instance) -> (&str, String, &str) {
    let loader = match value.loader.trim().to_ascii_lowercase() {
        loader if loader.is_empty() => "vanilla".to_owned(),
        loader => loader,
    };
    let version = if loader == "vanilla" { "" } else { value.loader_version.trim() };
    (value.version_id.trim(), loader, version)
}

/// The only writer for a loader change. `installed` is the outcome of the
/// install (version id, loader, loader version). Only a switch that changed
/// the loader install keeps its backup, and only then are older pre-switch
/// backups pruned, never the one it took. A failed rollback keeps the backup
/// because the profile may no longer match the registration.
async fn record_loader_change(
    state: &Arc<LauncherState>,
    current: &Instance,
    backup: Option<InstanceBackup>,
    parents: &crate::commands::LoaderParents,
    installed: Result<(String, String, String), String>,
) -> Result<InstanceLoaderChange, String> {
    let result = installed.and_then(|(new_version_id, new_loader, new_loader_version)| {
        apply_instance_loader_update(
            state,
            &current.id,
            &new_version_id,
            &new_loader,
            &new_loader_version,
            parents,
        )
    });
    let changed = matches!(&result, Ok((_, true)));
    let mut backup_id = None;
    if let Some(backup) = backup {
        if let Err(error) = &result {
            if error.starts_with(crate::errors::LOADER_ROLLBACK_FAILED_PREFIX) {
                return Err(format!("{error}{}{}", crate::errors::LOADER_ROLLBACK_BACKUP_SEPARATOR, backup.path));
            }
        }
        if changed {
            backup_id = Some(backup.id.clone());
        }
        let state = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if changed {
                prune_loader_switch_backups(&state, &backup.instance_id, &backup.id).map(|_| ())
            } else if backup.reused {
                Ok(())
            } else {
                discard_backup(&state, &backup)
            }
        })
        .await;
    }
    Ok(InstanceLoaderChange {
        instance: result?.0,
        backup_id,
    })
}

/// Every loader switch, from the window, the assistant or an OptiFine import:
/// the backup first, then `install`, then the record. `install` is a future,
/// so nothing in it runs until the backup is on disk; a refused or cancelled
/// backup returns before it starts, with nothing downloaded or run. `install`
/// yields the new version id, loader and loader version.
pub(crate) async fn run_loader_switch(
    state: &Arc<LauncherState>,
    current: &Instance,
    backup: LoaderSwitchBackup,
    target_loader: &str,
    target_version: &str,
    install: impl std::future::Future<Output = Result<(String, String, String), String>>,
) -> Result<InstanceLoaderChange, String> {
    let snapshot = if matches!(backup, LoaderSwitchBackup::StandaloneFabric(_))
        || (backup == LoaderSwitchBackup::Required && loader_switch_needs_backup(current, target_loader, target_version))
    {
        Some(backup_before_loader_change(state, current).await?)
    } else {
        None
    };
    // What versions/ holds before the install, to tell a loader folder this
    // switch creates from one that was already there.
    let mut parents = crate::commands::LoaderParents::before_active_install(state);
    if let LoaderSwitchBackup::StandaloneFabric(update) = backup {
        parents.standalone = Some(update);
    } else {
        parents.loader = current.is_version_folder().then(|| effective_loader(current)).flatten();
    }
    record_loader_change(state, current, snapshot, &parents, install.await).await
}

/// What a loader switch was asked to do, checked before anything starts.
pub(crate) struct LoaderSwitchPlan {
    standalone: Option<crate::commands::standalone_fabric::Update>,
    current: Instance,
    target_loader: String,
    game_version: String,
    requested_version: String,
}

/// Every refusal a loader switch can give before its task starts. OptiFine is
/// refused here for the window and the assistant alike: it is never
/// downloaded, only imported from a JAR the user picked.
pub(crate) fn plan_loader_switch(
    state: &LauncherState,
    instance_id: &str,
    loader: &str,
    loader_version: Option<String>,
) -> AppResult<LoaderSwitchPlan> {
    let target_loader = normalize_target_loader(loader)?;
    crate::loaders::refuse_online_optifine(&target_loader)?;
    require_no_pending_restore(state, instance_id)?;
    let current = instance(&state.snapshot()?, instance_id)?;
    crate::commands::require_isolated_instance(&current)?;
    crate::resources::require_target_stopped(state, &current.version_id, Some(instance_id))?;
    let root = crate::minecraft::require_install_root_stopped(state, &state.snapshot()?.config)?;
    let game_version = resolve_instance_game_version(state, &current)?;
    let requested_version = loader_version.unwrap_or_default().trim().to_owned();
    crate::loaders::refuse_unsupported_build(&target_loader, &game_version, &requested_version)?;
    let standalone = match crate::commands::require_switchable_instance(state, &current, &game_version) {
        Ok(()) => None,
        Err(reason) if reason == crate::errors::INSTANCE_LOADER_SWITCH_SHARED && target_loader == "fabric" => {
            Some(crate::commands::standalone_fabric::Update::inspect(state, &current, &game_version)?)
        }
        Err(reason) => return Err(crate::errors::expected(reason)),
    };
    if target_loader != "vanilla" && !requested_version.is_empty() && requested_version != "latest" {
        validate_id(&requested_version)?;
        crate::loaders::check_loader_destination(&root, &target_loader, &game_version, &requested_version)?;
    }
    Ok(LoaderSwitchPlan {
        standalone,
        current,
        target_loader,
        game_version,
        requested_version,
    })
}

/// One loader switch from the window or the assistant, run as a loader task.
async fn switch_instance_loader(
    app: &tauri::AppHandle,
    state: &Arc<LauncherState>,
    plan: LoaderSwitchPlan,
    backup: LoaderSwitchBackup,
) -> Result<InstanceLoaderChange, String> {
    let LoaderSwitchPlan {
        standalone,
        current,
        target_loader,
        game_version,
        requested_version,
    } = plan;
    let backup = standalone.map(LoaderSwitchBackup::StandaloneFabric).unwrap_or(backup);
    let task = state.control.begin_with_display(
        "loader",
        &game_version,
        &format!("更换实例加载器 {}", current.name),
        &current.name,
    )?;
    let install = async {
        if target_loader == "vanilla" {
            crate::minecraft::install(state, app, &game_version)
                .await
                .map(|_| (game_version.clone(), "vanilla".to_owned(), String::new()))
        } else {
            crate::loaders::install_loader_inner(
                state,
                app,
                &target_loader,
                &game_version,
                &requested_version,
            )
            .await
            .map(|installed| (installed.version_id, installed.loader, installed.loader_version))
        }
    };
    let result = run_loader_switch(
        state,
        &current,
        backup,
        &target_loader,
        &requested_version,
        install,
    )
    .await;
    state
        .control
        .finish(&task, result.as_ref().err().map(String::as_str));
    result
}

pub(crate) async fn update_instance_safe_settings(
    state: &LauncherState,
    instance_id: &str,
    name: Option<String>,
    category: Option<String>,
    notes: Option<String>,
    memory_mode: Option<String>,
    max_memory_mb: Option<u32>,
    min_memory_mb: Option<u32>,
    clear_min_memory: bool,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
    game_proxy_mode: Option<String>,
    reset_runtime: bool,
) -> Result<Instance, String> {
    let _operation = state.operation.lock().await;
    require_no_pending_restore(state, instance_id)?;
    let current = instance(&state.snapshot()?, instance_id)?;
    let mut changes = runtime_memory_changes(
        reset_runtime,
        max_memory_mb,
        memory_mode,
        min_memory_mb,
        clear_min_memory,
        false,
    )?;
    if let Some(mode) = game_proxy_mode {
        let value = if mode == "default" {
            Value::Null
        } else {
            let config = state.snapshot()?.config;
            crate::network::Settings::from_config(&config)
                .and_then(|proxy| proxy.validate_game_save(&mode))
                .map_err(|error| error.code().to_owned())?;
            json!(mode)
        };
        changes.push(("gameProxyMode".into(), value));
    }
    let global = state.snapshot()?.config;
    let mut candidate = current.clone();
    replace_metadata(&mut candidate, &changes)?;
    crate::memory::validate_instance_memory(&global, &current, &candidate)?;
    for (field, value, minimum) in [
        ("screenWidth", screen_width, 320),
        ("screenHeight", screen_height, 240),
    ] {
        if let Some(value) = value {
            if !(minimum..=16384).contains(&value) {
                return Err("实例窗口尺寸超出范围".into());
            }
            changes.push((field.into(), json!(value)));
        }
    }
    if let Some(name) = name {
        validate_name(&name)?;
        changes.push(("name".into(), json!(name.trim())));
    }
    if let Some(category) = category {
        if category.chars().count() > 64 || category.chars().any(char::is_control) {
            return Err("分类须少于 64 个可见字符".into());
        }
        changes.push(("category".into(), json!(category.trim())));
    }
    if let Some(notes) = notes {
        if notes.chars().count() > 4000 {
            return Err("备注须少于 4000 个字符".into());
        }
        changes.push(("notes".into(), json!(notes)));
    }
    state.update(|data| {
        let value = data
            .instances
            .iter_mut()
            .find(|item| item.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        replace_metadata(value, &changes)?;
        Ok(value.clone())
    })
}

/// The assistant and MCP entry point. It has no way to skip the backup.
pub(crate) async fn change_instance_loader_for_state(
    ctx: &crate::assistant::tools::ToolContext,
    admitted: crate::assistant::tools::Admission,
    instance_id: &str,
    loader: &str,
    loader_version: Option<String>,
) -> Result<InstanceLoaderChange, crate::assistant::tools::ToolExecError> {
    use crate::assistant::tools::{self, ToolExecError};
    let state = &ctx.state;
    let _operation = state
        .operation
        .try_lock()
        .map_err(|_| ToolExecError::Failed(tools::OPERATION_BUSY.into()))?;
    tools::recheck_write(ctx, "change_instance_loader", admitted)?;

    async fn change_instance_loader_for_state_locked(
        ctx: &tools::ToolContext,
        admitted: tools::Admission,
        app: &tauri::AppHandle,
        instance_id: &str,
        loader: &str,
        loader_version: Option<String>,
    ) -> Result<InstanceLoaderChange, ToolExecError> {
        let state = &ctx.state;
        let plan = plan_loader_switch(state, instance_id, loader, loader_version)
            .map_err(|error| ToolExecError::Failed(error.detail.unwrap_or(error.code)))?;
        tools::run_queued_write(ctx, "change_instance_loader", admitted, async {
            switch_instance_loader(app, state, plan, LoaderSwitchBackup::Required)
                .await
                .map_err(ToolExecError::Failed)
        }).await
    }

    change_instance_loader_for_state_locked(ctx, admitted, tools::require_app(ctx)?, instance_id, loader, loader_version)
        .await
}

pub(crate) async fn clone_instance_for_state_locked(
    state: &Arc<LauncherState>,
    instance_id: String,
    name: String,
) -> Result<Instance, String> {
    validate_name(&name)?;
    let task = state.control.begin_with_display("clone", &instance_id, &name, &name)?;
    let arc = state.clone();
    let result = tokio::task::spawn_blocking(move || clone_inner(&arc, &instance_id, &name))
        .await
        .unwrap_or_else(|e| Err(format!("克隆任务异常：{e}")));
    state.control.finish_with_result(&task, result.as_ref());
    result
}

pub(crate) async fn backup_instance_for_state(
    state: &Arc<LauncherState>,
    instance_id: String,
) -> Result<InstanceBackup, String> {
    let _operation = state.operation.lock().await;
    let value = instance(&state.snapshot()?, &instance_id)?;
    require_no_pending_restore_for(state, &value)?;
    let task = state.control.begin_with_display("backup", &instance_id, &value.name, &value.name)?;
    let arc = state.clone();
    let result = tokio::task::spawn_blocking(move || backup_inner(&arc, &value))
        .await
        .unwrap_or_else(|e| Err(format!("备份任务异常：{e}")));
    state
        .control
        .finish(&task, result.as_ref().err().map(String::as_str));
    result
}

pub(crate) fn list_instance_backups_for_state(
    state: &LauncherState,
    instance_id: &str,
) -> Result<BackupHistory, String> {
    let data = state.snapshot()?;
    let current = instance(&data, instance_id)?;
    let folder = backup_folder(state, instance_id)?;
    let mut history = backup_history(&folder, instance_id)?;
    let resolved = crate::minecraft::game_directory(&data.config, &current.version_id, Some(&current));
    let live = resolved.as_deref().unwrap_or_else(|_| Path::new(&current.game_directory));
    history.recovery = match read_intent(&folder) {
        Ok(Some(intent)) => Some(intent_paths(&intent, &current, live).map_or_else(
            |_| RecoveryPaths::current(live).of(intent.kind),
            |paths| paths.locations(&intent),
        )),
        Err(_) => Some(RecoveryPaths::current(live)),
        Ok(None) => None,
    };
    Ok(history)
}

/// `skip_backup` is the window's second, explicit choice after a backup was
/// refused: the switch then goes ahead without one.
#[tauri::command]
pub async fn change_instance_loader(
    app: tauri::AppHandle,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    loader: String,
    loader_version: Option<String>,
    skip_backup: Option<bool>,
    request_id: Option<String>,
) -> AppResult<InstanceLoaderChange> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state
                .operation
                .try_lock()
                .map_err(|_| crate::errors::expected("已有安装或启动准备任务运行"))?;
            let plan = plan_loader_switch(&state, &instance_id, &loader, loader_version)?;
            let mandatory = plan.standalone.is_some();
            let backup = LoaderSwitchBackup::from_window(skip_backup);
            switch_instance_loader(&app, state.inner(), plan, backup)
                .await
                .map_err(|reason| {
                    if mandatory && reason.starts_with(LOADER_BACKUP_FAILED_PREFIX) {
                        crate::errors::expected(reason).with_param("backupRequired", true)
                    } else {
                        crate::errors::expected(reason)
                    }
                })
        })
        .await
}

fn stopped_instance_directory(state: &LauncherState, value: &Instance) -> Result<PathBuf, String> {
    let config = state.snapshot()?.config;
    let directory = crate::minecraft::game_directory(&config, &value.version_id, Some(value))?;
    let identity = state.games.require_directory_stopped(&directory, Some(&value.id), false)?;
    crate::storage::to_process_path(&identity)
}

fn clone_inner(state: &LauncherState, instance_id: &str, name: &str) -> Result<Instance, String> {
    require_no_pending_restore(state, instance_id)?;
    let old = instance(&state.snapshot()?, instance_id)?;
    let source = stopped_instance_directory(state, &old)?;
    let root = instance_root(&state)?;
    let token = uuid::Uuid::new_v4().to_string();
    let staging = safe_join(&root, &format!(".clone-{token}"))?;
    let destination = safe_join(&root, &token)?;
    if crate::processes::directory_tail(&root, &source).is_some() {
        return Err(
            "共享游戏根目录不能直接作为独立实例克隆，请先导出个人备份。独立实例可正常克隆。".into(),
        );
    }
    let files = collect_instance_files_controlled(&source, Some(state))?;
    let mut staging = StagingDirectory::create_locked(staging)?;
    copy_into_snapshot(
        &source,
        staging.path(),
        &files,
        InventoryScope::Instance,
        Some(state),
    )?;
    sync_checkpoint(state)?;
    if let Err(error) = staging.publish(&destination) {
        let kept = crate::modpacks::keep_unpublished_stage(staging.path());
        return Err(format!(
            "提交克隆失败，完整暂存副本保留在 {}：{error}",
            kept.display()
        ));
    }
    let mut value = old;
    replace_metadata(
        &mut value,
        &[
            ("id".into(), json!(token)),
            ("name".into(), json!(name.trim())),
            ("gameDirectory".into(), json!(destination.to_string_lossy())),
            ("createdAt".into(), json!(chrono::Utc::now().to_rfc3339())),
            ("lastPlayed".into(), Value::Null),
            ("lastPatchedLwjgl".into(), Value::Null),
            ("failedPatchedLwjglSha256".into(), Value::Null),
            ("totalPlayTime".into(), json!(0)),
            ("playDays".into(), json!({})),
        ],
    )?;
    register(&state, value).map_err(|error| {
        format!(
            "克隆文件已完整保留在 {}，登记失败：{error}",
            destination.display()
        )
    })
}

fn backup_file_options(size: u64) -> SimpleFileOptions {
    let large = size >= 4_000_000_000;
    SimpleFileOptions::default()
        .compression_method(if large {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        })
        .large_file(large)
        .unix_permissions(0o644)
}

/// Files up to this size never reach the ratio at which a reader refuses an archive.
const ALWAYS_DEFLATED: u64 = 64 * 1024;

/// Whether a file is so repetitive that readers would take the packed copy for a ZIP bomb.
/// Ordinary files are told apart after their first few kilobytes.
fn packs_too_small(file: &mut fs::File, size: u64) -> std::io::Result<bool> {
    struct Count(u64);
    impl Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len() as u64;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    if size <= ALWAYS_DEFLATED {
        return Ok(false);
    }
    // Well below the 1000:1 that `suspicious_ratio` allows.
    let enough = size / 500;
    let mut packed = flate2::write::DeflateEncoder::new(Count(0), flate2::Compression::default());
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        packed.write_all(&buffer[..read])?;
        if packed.get_ref().0 > enough {
            return Ok(false);
        }
    }
    Ok(packed.finish()?.0 <= enough)
}

/// No replacement even if a file appeared after an earlier path check.
pub(crate) fn publish_archive_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    rename_owned_directory(source, destination)
}

fn write_archive_controlled(
    source: &Path,
    output: &Path,
    files: &[FileRecord],
    manifest_name: &str,
    manifest: &[u8],
    control: Option<&LauncherState>,
) -> Result<(), String> {
    if manifest.len() > MAX_METADATA {
        return Err("备份清单过大".into());
    }
    // The reader counts the manifest as one ZIP member and includes its expanded bytes.
    if files.len() >= MAX_ZIP_ENTRIES {
        return Err("ZIP 文件数量超过限制".into());
    }
    let expanded = files.iter().fold(manifest.len() as u64, |total, file| total.saturating_add(file.size));
    if expanded > MAX_ZIP_BYTES {
        return Err("ZIP 解压大小超过限制".into());
    }
    let output = checked_absolute(output)?;
    if output.exists() {
        return Err("导出文件已经存在，请另选文件名，现有文件未覆盖".into());
    }
    let parent = output.parent().ok_or("导出目录无效")?;
    checked_absolute(parent)?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temp = safe_join(
        parent,
        &format!(".launcher-export-{}.part", uuid::Uuid::new_v4()),
    )?;
    let result = (|| {
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        let mut zip = ZipWriter::new(file);
        zip.start_file(manifest_name, backup_file_options(manifest.len() as u64))
            .map_err(|e| e.to_string())?;
        zip.write_all(manifest).map_err(|e| e.to_string())?;
        for record in files {
            if let Some(state) = control {
                sync_checkpoint(state)?;
            }
            if record.relative.eq_ignore_ascii_case(manifest_name) {
                return Err("实例包含与备份清单冲突的文件名，无法导出".into());
            }
            let path = safe_join(source, &record.relative)?;
            let mut source_file = fs::File::open(path).map_err(|e| match e.kind() {
                // A program that came with the game removed its own file.
                std::io::ErrorKind::NotFound => BACKUP_CHANGED.to_owned(),
                _ => e.to_string(),
            })?;
            let mut options = backup_file_options(record.size);
            if packs_too_small(&mut source_file, record.size).map_err(|e| e.to_string())? {
                options = options.compression_method(CompressionMethod::Stored);
            }
            source_file.rewind().map_err(|e| e.to_string())?;
            zip.start_file(&record.relative, options).map_err(|e| e.to_string())?;
            std::io::copy(&mut source_file, &mut zip).map_err(|e| e.to_string())?;
        }
        zip.finish()
            .map_err(|e| e.to_string())?
            .sync_all()
            .map_err(|e| e.to_string())?;
        crate::modpacks::inspect_zip_limits_controlled(&temp, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES, control)?;
        if collect_instance_files_controlled(source, control)? != files {
            return Err(BACKUP_CHANGED.into());
        }
        if output.exists() {
            return Err("导出期间出现同名文件，已保留该文件".into());
        }
        publish_archive_file(&temp, &output).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn read_backup(path: &Path) -> Result<BackupManifest, String> {
    checked_absolute(path)?;
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    preflight_zip_file(&mut file, MAX_ZIP_ENTRIES as u64, u64::MAX).map_err(|error| match error {
        ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".to_owned(),
        ZipPreflightError::DirectoryTooLarge | ZipPreflightError::Invalid => {
            "不是本启动器创建的实例备份".to_owned()
        }
    })?;
    let mut zip = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut entry = zip
        .by_name("launcher-backup.json")
        .map_err(|_| "不是本启动器创建的实例备份")?;
    if entry.size() > MAX_METADATA as u64 {
        return Err("备份清单过大".into());
    }
    let mut bytes = Vec::new();
    (&mut entry)
        .take(MAX_METADATA as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_METADATA {
        return Err("备份清单解压后过大".into());
    }
    let manifest: BackupManifest = serde_json::from_slice(&bytes).map_err(|_| "备份清单无效")?;
    if manifest.format_version != 1 {
        return Err("不支持此备份格式版本".into());
    }
    Ok(manifest)
}

pub(crate) fn backup_inner(
    state: &LauncherState,
    value: &Instance,
) -> Result<InstanceBackup, String> {
    write_backup(state, value, false, &|_| None)
}

/// The automatic backup before a loader switch. Unlike the others it runs
/// without the user asking for it and must never fill the system drive: it
/// reuses a backup that already holds the same instance, and otherwise checks
/// the free space of its drive first.
fn loader_switch_backup(
    state: &LauncherState,
    value: &Instance,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> Result<InstanceBackup, String> {
    write_backup(state, value, true, free_space)
}

/// `free_space` reports what the backup folder's drive has free; `None`
/// skips the check (unknown, or a backup the user asked for).
fn write_backup(
    state: &LauncherState,
    value: &Instance,
    loader_switch: bool,
    free_space: &dyn Fn(&Path) -> Option<u64>,
) -> Result<InstanceBackup, String> {
    crate::commands::require_isolated_instance(value)?;
    let source = stopped_instance_directory(state, value)?;
    let files = collect_instance_files_controlled(&source, Some(state))?;
    validate_id(&value.id)?;
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    let folder = safe_join(&root, &value.id)?;
    if crate::processes::directory_tail(&folder, &source).is_some() {
        return Err("备份目录不能位于被备份的实例内部".into());
    }
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let dependencies = crate::modpacks::instance_dependencies(state, value).unwrap_or_default();
    if loader_switch {
        if let Some(backup) = reusable_backup(state, value, &folder, &source, &files, &dependencies)? {
            return Ok(backup);
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let path = safe_join(&folder, &format!("{id}.zip"))?;
    let created = chrono::Utc::now().to_rfc3339();
    let metadata = BackupManifest {
        format_version: 1,
        instance: value.clone(),
        created_at: created.clone(),
        files: files.clone(),
        dependencies,
        loader_switch,
    };
    let manifest = serde_json::to_vec(&metadata).map_err(|e| e.to_string())?;
    require_backup_space(backup_space_needed(&files, manifest.len()), free_space(&folder))?;
    write_archive_controlled(
        &source,
        &path,
        &files,
        "launcher-backup.json",
        &manifest,
        Some(state),
    )?;
    Ok(InstanceBackup {
        id,
        loader_switch,
        instance_id: value.id.clone(),
        version_id: value.version_id.clone(),
        created_at: created,
        size: fs::metadata(&path).map_err(|e| e.to_string())?.len(),
        path: path.to_string_lossy().into_owned(),
        reused: false,
    })
}

/// The newest backup that already holds the instance as it is. Like a new one,
/// it counts only if the files have not changed while it was being checked.
fn reusable_backup(
    state: &LauncherState,
    value: &Instance,
    folder: &Path,
    source: &Path,
    files: &[FileRecord],
    dependencies: &BTreeMap<String, String>,
) -> Result<Option<InstanceBackup>, String> {
    for backup in backup_history(folder, &value.id)?.backups {
        sync_checkpoint(state)?;
        let same = read_backup(Path::new(&backup.path)).is_ok_and(|archive| {
            archive.files == files
                && archive.dependencies == *dependencies
                && same_instance(&archive.instance, value).unwrap_or(false)
        });
        if same && archive_holds(state, Path::new(&backup.path), files)? {
            if collect_instance_files_controlled(source, Some(state))? != files {
                return Err(BACKUP_CHANGED.into());
            }
            return Ok(Some(InstanceBackup { reused: true, ..backup }));
        }
    }
    Ok(None)
}

/// Whether the archive holds the listed files, each as recorded, and nothing
/// else: a restore refuses anything more. The list alone cannot tell, since an
/// old archive may have been damaged on the drive. Only a cancelled task is an
/// error.
fn archive_holds(state: &LauncherState, path: &Path, files: &[FileRecord]) -> Result<bool, String> {
    let Some(mut zip) = fs::File::open(path).ok().and_then(|file| ZipArchive::new(file).ok()) else {
        return Ok(false);
    };
    // The manifest is an entry of its own.
    if zip.len() != files.len() + 1 {
        return Ok(false);
    }
    for record in files {
        sync_checkpoint(state)?;
        let Ok(mut entry) = zip.by_name(&record.relative) else {
            return Ok(false);
        };
        let mut hash = Sha256::new();
        let intact = entry.size() == record.size
            && std::io::copy(&mut entry, &mut hash).is_ok()
            && format!("{:x}", hash.finalize()) == record.sha256;
        if !intact {
            return Ok(false);
        }
    }
    Ok(true)
}

/// An upper bound for the archive: the content stored or deflated (deflate
/// can grow incompressible data a little), two ZIP headers per file, the
/// manifest, and the reserve left free on the drive.
fn backup_space_needed(files: &[FileRecord], manifest: usize) -> u64 {
    let content = files
        .iter()
        .fold(0u64, |total, file| total.saturating_add(file.size));
    let headers = files.iter().fold(0u64, |total, file| {
        total.saturating_add(2 * file.relative.len() as u64 + 128)
    });
    content
        .saturating_add(content / 100)
        .saturating_add(headers)
        .saturating_add(manifest as u64)
        .saturating_add(BACKUP_SPACE_RESERVE)
}

fn require_backup_space(needed: u64, available: Option<u64>) -> Result<(), String> {
    match available {
        Some(available) if available < needed => Err(format!(
            "{BACKUP_NO_SPACE_PREFIX}{BACKUP_NO_SPACE_NEEDED}{}{BACKUP_NO_SPACE_AVAILABLE}{} MB",
            needed.div_ceil(MIB),
            available / MIB
        )),
        _ => Ok(()),
    }
}

/// The needed and available MB a free-space refusal names, for errors.rs.
pub(crate) fn backup_space_shortfall(reason: &str) -> Option<(u64, u64)> {
    let rest = reason
        .strip_prefix(BACKUP_NO_SPACE_PREFIX)?
        .strip_prefix(BACKUP_NO_SPACE_NEEDED)?;
    let (needed, available) = rest.split_once(BACKUP_NO_SPACE_AVAILABLE)?;
    Some((needed.parse().ok()?, available.strip_suffix(" MB")?.parse().ok()?))
}

/// Free bytes the current user may write on the drive holding `directory`
/// (an existing folder), or `None` when it cannot be read. The archive write
/// then still fails safely and removes its partial file.
#[cfg(windows)]
pub(crate) fn available_space(directory: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
    let mut wide = directory.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.is_empty() || wide.contains(&0) {
        return None;
    }
    if wide.last() != Some(&u16::from(b'\\')) {
        wide.push(u16::from(b'\\'));
    }
    wide.push(0);
    let mut available = 0u64;
    // A live, terminated UTF-16 string and one writable output; the two
    // totals are optional and passed as null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

#[cfg(not(windows))]
pub(crate) fn available_space(_directory: &Path) -> Option<u64> {
    None
}

/// Keeps LOADER_SWITCH_BACKUPS_KEPT automatic pre-switch backups of one
/// instance, `keep` (the one the switch just took) and the newest of the
/// others, and deletes older ones of that kind. `keep` is never a candidate,
/// since a clock set back after the earlier backups dates it before them.
/// Nothing is pruned unless `keep` is one of them. Manual, restore and
/// modpack-update backups are never touched, and nothing is pruned while a
/// restore record exists, since that record names backups. Returns how many
/// were removed.
fn prune_loader_switch_backups(
    state: &LauncherState,
    instance_id: &str,
    keep: &str,
) -> Result<usize, String> {
    let folder = backup_folder(state, instance_id)?;
    if !directory_present(&folder)? || !matches!(read_intent(&folder), Ok(None)) {
        return Ok(0);
    }
    let mut kept = false;
    let mut switches = Vec::new();
    for entry in fs::read_dir(&folder).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().and_then(|s| s.to_str()) != Some("zip") || Uuid::parse_str(id).is_err() {
            continue;
        }
        if !checked_absolute(&path).is_ok_and(|_| path.is_file()) {
            continue;
        }
        let Ok(manifest) = read_backup(&path) else {
            continue;
        };
        if !manifest.loader_switch || manifest.instance.id != instance_id {
            continue;
        }
        if id == keep {
            kept = true;
        } else {
            switches.push((manifest.created_at, id.to_owned(), path.clone(), manifest.instance.icon_path));
        }
    }
    if !kept {
        return Ok(0);
    }
    switches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut removed = 0;
    for (_, _, path, icon) in switches
        .into_iter()
        .skip(LOADER_SWITCH_BACKUPS_KEPT.saturating_sub(1))
    {
        retry_transient_io(|| fs::remove_file(&path)).map_err(|e| e.to_string())?;
        release_unused_icon(state, icon.as_deref());
        removed += 1;
    }
    Ok(removed)
}

/// Removes a backup this launcher just wrote whose operation did not happen.
fn discard_backup(state: &LauncherState, backup: &InstanceBackup) -> Result<(), String> {
    Uuid::parse_str(&backup.id).map_err(|_| "备份标识无效")?;
    let path = safe_join(&backup_folder(state, &backup.instance_id)?, &format!("{}.zip", backup.id))?;
    checked_absolute(&path)?;
    let icon = read_backup(&path).ok().and_then(|archive| archive.instance.icon_path);
    retry_transient_io(|| fs::remove_file(&path)).map_err(|e| e.to_string())?;
    release_unused_icon(state, icon.as_deref());
    Ok(())
}

#[tauri::command]
pub async fn backup_instance(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    request_id: Option<String>,
) -> AppResult<InstanceBackup> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            backup_instance_for_state(state.inner(), instance_id).await.map_err(crate::errors::expected)
        })
        .await
}

// Planned replacement for instance backup listing / restoration in instances.rs.
// Application calls remain local to this module and only explicit restore /
// recover commands acquire the write lock; listing does not perform recovery.
#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum BackupWarningReason {
    Invalid,
    WrongInstance,
    Unreadable,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackupWarning {
    file_name: String,
    reason: BackupWarningReason,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupHistory {
    backups: Vec<InstanceBackup>,
    warnings: Vec<BackupWarning>,
    recovery: Option<RecoveryPaths>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryPaths {
    current_directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restored_directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_backup_id: Option<String>,
    /// The operation the pending record belongs to (a backup restore or a
    /// modpack update), when it could be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<RestoreKind>,
}

impl RecoveryPaths {
    fn current(current: &Path) -> Self {
        Self {
            current_directory: current.to_string_lossy().into_owned(),
            previous_directory: None,
            restored_directory: None,
            previous_backup_id: None,
            kind: None,
        }
    }

    fn of(mut self, kind: RestoreKind) -> Self {
        self.kind = Some(kind);
        self
    }

    fn error(self, code: &str, detail: impl Into<String>) -> AppError {
        let mut error = AppError::new(code)
            .with_param("currentDirectory", self.current_directory)
            .with_detail(detail);
        if let Some(path) = self.previous_directory {
            error = error.with_param("previousDirectory", path);
        }
        if let Some(path) = self.restored_directory {
            error = error.with_param("restoredDirectory", path);
        }
        if let Some(id) = self.previous_backup_id {
            error = error.with_param("previousBackupId", id);
        }
        if let Some(kind) = self.kind {
            error = error.with_param("kind", serde_json::to_value(kind).unwrap_or_default());
        }
        error
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreIntent {
    token: Uuid,
    /// Intents written before pack updates existed have no kind: a backup.
    #[serde(default)]
    kind: RestoreKind,
    before: Instance,
    after: Instance,
    original: Option<RestoreIdentity>,
    selected: RestoreIdentity,
}

/// What an intent's stage is: a backup being restored (`selected` is that
/// backup) or a modpack update (`selected` is the file list of the stage,
/// kept beside the intent).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum RestoreKind {
    #[default]
    Backup,
    PackUpdate,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RestoreIdentity {
    id: Uuid,
    manifest_sha256: String,
}

const RESTORE_INTENT: &str = "restore-in-progress.json";
const MAX_RESTORE_INTENT_BYTES: u64 = 2 * 1024 * 1024;

struct RestorePaths {
    live: PathBuf,
    stage: PathBuf,
    previous: PathBuf,
}

pub(crate) fn restore_stage_parent(live: &Path) -> Result<PathBuf, String> {
    checked_absolute(live)?;
    let parent = live.parent().ok_or("实例目录无效")?;
    // Other launchers list every folder in versions/ as an instance.
    if parent.file_name().is_some_and(|name| name.eq_ignore_ascii_case("versions")) {
        let root = parent.parent().ok_or("实例目录无效")?;
        safe_join(root, crate::modpacks::PACK_STAGING_DIRECTORY)
    } else {
        Ok(parent.to_owned())
    }
}

impl RestorePaths {
    fn new(live: &Path, token: Uuid) -> Result<Self, String> {
        let staging_parent = restore_stage_parent(live)?;
        Ok(Self {
            live: live.to_owned(),
            stage: safe_join(&staging_parent, &format!(".restore-{token}"))?,
            previous: safe_join(&staging_parent, &format!(".before-restore-{token}"))?,
        })
    }

    /// Recover with the new staging layout, or the old sibling layout if a
    /// pre-upgrade intent left its durable copy in versions/.
    fn resolve(live: &Path, token: Uuid) -> Result<Self, String> {
        let current = Self::new(live, token)?;
        if directory_present(&current.stage)? || directory_present(&current.previous)? {
            return Ok(current);
        }
        let parent = live.parent().ok_or("实例目录无效")?;
        let legacy = Self {
            live: live.to_owned(),
            stage: safe_join(parent, &format!(".restore-{token}"))?,
            previous: safe_join(parent, &format!(".before-restore-{token}"))?,
        };
        if directory_present(&legacy.stage)? || directory_present(&legacy.previous)? {
            return Ok(legacy);
        }
        Ok(current)
    }

    fn locations(&self, intent: &RestoreIntent) -> RecoveryPaths {
        let mut locations = RecoveryPaths::current(&self.live);
        locations.restored_directory = self
            .stage
            .is_dir()
            .then(|| self.stage.to_string_lossy().into_owned());
        locations.previous_directory = self
            .previous
            .is_dir()
            .then(|| self.previous.to_string_lossy().into_owned());
        locations.previous_backup_id = intent.original.as_ref().map(|backup| backup.id.to_string());
        locations.of(intent.kind)
    }
}

fn directory_present(path: &Path) -> Result<bool, String> {
    checked_absolute(path)?;
    match fs::symlink_metadata(path) {
        Ok(stat) if stat.is_dir() => Ok(true),
        Ok(_) => Err("恢复路径不是普通目录".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("无法检查恢复路径：{error}")),
    }
}

fn backup_folder(state: &LauncherState, instance_id: &str) -> Result<PathBuf, String> {
    validate_id(instance_id)?;
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    safe_join(&root, instance_id)
}

fn backup_history(folder: &Path, instance_id: &str) -> Result<BackupHistory, String> {
    let mut history = BackupHistory {
        backups: Vec::new(),
        warnings: Vec::new(),
        recovery: None,
    };
    if !directory_present(folder)? {
        return Ok(history);
    }
    for entry in fs::read_dir(folder).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if path.extension().and_then(|s| s.to_str()) != Some("zip") || Uuid::parse_str(id).is_err()
        {
            continue;
        }
        let (archive, length) = match checked_absolute(&path)
            .and_then(|_| fs::metadata(&path).map_err(|e| e.to_string()))
        {
            Ok(stat) if stat.is_file() => match read_backup(&path) {
                Ok(archive) => (archive, stat.len()),
                Err(_) => {
                    history.warnings.push(BackupWarning {
                        file_name: entry.file_name().to_string_lossy().into_owned(),
                        reason: BackupWarningReason::Invalid,
                    });
                    continue;
                }
            },
            _ => {
                history.warnings.push(BackupWarning {
                    file_name: entry.file_name().to_string_lossy().into_owned(),
                    reason: BackupWarningReason::Unreadable,
                });
                continue;
            }
        };
        if archive.instance.id != instance_id {
            history.warnings.push(BackupWarning {
                file_name: entry.file_name().to_string_lossy().into_owned(),
                reason: BackupWarningReason::WrongInstance,
            });
            continue;
        }
        history
            .backups
            .push(backup_entry(&path, id, length, &archive));
    }
    history.backups.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    history
        .warnings
        .sort_by(|a, b| a.file_name.cmp(&b.file_name));
    Ok(history)
}

fn backup_entry(path: &Path, id: &str, length: u64, archive: &BackupManifest) -> InstanceBackup {
    InstanceBackup {
        id: id.into(),
        instance_id: archive.instance.id.clone(),
        version_id: archive.instance.version_id.clone(),
        loader_switch: archive.loader_switch,
        created_at: archive.created_at.clone(),
        path: path.to_string_lossy().into_owned(),
        size: length,
        reused: false,
    }
}

#[tauri::command]
pub fn list_instance_backups(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
) -> AppResult<BackupHistory> {
    let data = state.snapshot()?;
    let current = instance(&data, &instance_id)?;
    let folder = backup_folder(&state, &instance_id)?;
    let mut history = backup_history(&folder, &instance_id)?;
    let resolved = crate::minecraft::game_directory(&data.config, &current.version_id, Some(&current));
    let live = resolved.as_deref().unwrap_or_else(|_| Path::new(&current.game_directory));
    history.recovery = match read_intent(&folder) {
        Ok(Some(intent)) => Some(intent_paths(&intent, &current, live).map_or_else(
            |_| RecoveryPaths::current(live).of(intent.kind),
            |paths| paths.locations(&intent),
        )),
        Err(_) => Some(RecoveryPaths::current(live)),
        Ok(None) => None,
    };
    Ok(history)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptedInstance {
    instance_id: String,
    name: String,
    kind: RestoreKind,
    missing: bool,
}

#[tauri::command]
pub fn list_interrupted_instances(
    state: State<'_, Arc<LauncherState>>,
) -> AppResult<Vec<InterruptedInstance>> {
    interrupted_instances(&state).map_err(crate::errors::expected)
}

fn interrupted_instances(state: &LauncherState) -> Result<Vec<InterruptedInstance>, String> {
    let root = checked_absolute(&state.data_dir.join("instance-backups"))?;
    let mut pending = Vec::new();
    if !directory_present(&root)? {
        return Ok(pending);
    }
    // Older scans could expire a record while its directory was parked.
    let data = state.snapshot()?;
    let records: BTreeMap<_, _> = data.instances.iter().map(|item| (item.id.as_str(), item)).collect();
    for entry in fs::read_dir(&root).map_err(|error| error.to_string())? {
        let Ok(entry) = entry else {
            eprintln!("[voxelight/instances] cannot read a backup directory entry");
            continue;
        };
        let name = entry.file_name();
        let Some(id) = name.to_str() else {
            eprintln!("[voxelight/instances] invalid backup directory name");
            continue;
        };
        let read = || -> Result<Option<RestoreIntent>, String> {
            if !entry.file_type().map_err(|error| error.to_string())?.is_dir() {
                return Ok(None);
            }
            validate_id(id)?;
            read_intent(&safe_join(&root, id)?)
        };
        let current = records.get(id).copied();
        let intent = match read() {
            Ok(None) => continue,
            Ok(Some(intent)) if restore_at_work(&intent) => continue,
            Ok(Some(intent)) if intent.before.id == id && validate_intent(&intent, current.unwrap_or(&intent.before)).is_ok() => intent,
            _ => {
                eprintln!("[voxelight/instances] cannot read the restore intent for {id:?}");
                continue;
            }
        };
        pending.push(InterruptedInstance {
            instance_id: intent.before.id.clone(),
            name: current.unwrap_or(&intent.before).name.clone(),
            kind: intent.kind,
            missing: current.is_none_or(|item| item.hidden || item.folder_missing_since.is_some()),
        });
    }
    Ok(pending)
}

/// A restore or a pack update holds the lock beside its stage until it ends.
fn restore_at_work(intent: &RestoreIntent) -> bool {
    RestorePaths::new(Path::new(&intent.before.game_directory), intent.token)
        .ok()
        .and_then(|paths| stage_lock_options().open(paths.stage.with_extension("lock")).ok())
        .is_some_and(|lock| matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)))
}

fn intent_paths(intent: &RestoreIntent, current: &Instance, live: &Path) -> Result<RestorePaths, String> {
    validate_intent(intent, current)?;
    RestorePaths::resolve(live, intent.token)
}

fn validate_intent(intent: &RestoreIntent, current: &Instance) -> Result<(), String> {
    if intent.before.game_directory != current.game_directory
        || intent.after.game_directory != current.game_directory
        || intent.before.id != current.id
        || intent.after.id != current.id
        || intent
            .original
            .as_ref()
            .is_some_and(|before| before.id == intent.selected.id)
    {
        return Err("恢复记录与当前实例不一致".into());
    }
    Ok(())
}

fn read_intent(folder: &Path) -> Result<Option<RestoreIntent>, String> {
    let path = safe_join(folder, RESTORE_INTENT)?;
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("无法读取恢复记录：{error}")),
    };
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("恢复记录路径无效".into());
    }
    let mut bytes = vec![];
    (&mut file)
        .take(MAX_RESTORE_INTENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_RESTORE_INTENT_BYTES {
        return Err("恢复记录过大".into());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("恢复记录无效：{e}"))
}

fn write_intent(folder: &Path, intent: &RestoreIntent) -> Result<(), String> {
    let output = safe_join(folder, RESTORE_INTENT)?;
    let temporary = safe_join(folder, &format!(".restore-intent-{}.part", Uuid::new_v4()))?;
    let bytes = serde_json::to_vec_pretty(intent).map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    // Same-volume rename which fails on existing target, also when another
    // process was active before the future profile lock. The helper supports
    // regular files in the same parent as well as directory moves.
    let result = written.and_then(|()| rename_owned_directory(&temporary, &output));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result.map_err(|e| format!("无法保存恢复记录：{e}"))
}

fn selected_archive(folder: &Path, id: Uuid) -> Result<(PathBuf, BackupManifest), String> {
    let path = safe_join(folder, &format!("{id}.zip"))?;
    let archive = read_backup(&path)?;
    Ok((path, archive))
}

fn identify_archive(id: Uuid, archive: &BackupManifest) -> Result<RestoreIdentity, String> {
    let bytes = serde_json::to_vec(archive).map_err(|e| e.to_string())?;
    Ok(RestoreIdentity {
        id,
        manifest_sha256: format!("{:x}", Sha256::digest(bytes)),
    })
}

fn verify_archive(
    folder: &Path,
    saved: &RestoreIdentity,
    expected_id: &str,
) -> Result<(PathBuf, BackupManifest), String> {
    let (path, archive) = selected_archive(folder, saved.id)?;
    if archive.instance.id != expected_id
        || saved.manifest_sha256 != identify_archive(saved.id, &archive)?.manifest_sha256
    {
        return Err("恢复记录对应的备份已改变".into());
    }
    Ok((path, archive))
}

fn same_instance(a: &Instance, b: &Instance) -> Result<bool, String> {
    Ok(serde_json::to_value(a).map_err(|e| e.to_string())?
        == serde_json::to_value(b).map_err(|e| e.to_string())?)
}

/// The part of a registration its directory's files depend on. Which side of
/// a restore or pack update a registration is on is decided by this alone:
/// the rest (name, notes, launch and play time, settings) may have been
/// changed by the user since.
fn file_identity(value: &Instance) -> [&str; 5] {
    [
        &value.id,
        &value.game_directory,
        &value.version_id,
        &value.loader,
        &value.loader_version,
    ]
}

/// `current` moved from `from` to `to` field by field: a field still as
/// `from` has it takes `to`'s value, one changed since keeps its own.
fn rebase_registration(current: &Instance, from: &Instance, to: &Instance) -> Result<Instance, String> {
    let from = serde_json::to_value(from).map_err(|e| e.to_string())?;
    let to = serde_json::to_value(to).map_err(|e| e.to_string())?;
    let mut value = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let (Some(from), Some(to), Some(fields)) = (from.as_object(), to.as_object(), value.as_object_mut()) else {
        return Err("实例信息无效".into());
    };
    // Optional fields are absent from the backup when cleared.
    fields.retain(|key, value| to.contains_key(key) || from.get(key) != Some(value));
    for (key, target) in to {
        if fields.get(key) == from.get(key) {
            fields.insert(key.clone(), target.clone());
        }
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

fn reconcile_loader_parents(data: &mut Persisted, before: &Instance, after: &Instance) {
    if before.derived_from != after.derived_from {
        if let Some(parent) = &before.derived_from {
            release_loader_parent(data, parent, &before.game_folder);
        }
    }
    if !after.hidden && after.folder_missing_since.is_none() {
        if let Some(parent) = &after.derived_from {
            set_loader_parent_hidden(data, parent, &after.game_folder, true);
        }
    }
}

/// Moves the registered instance from `from` to `to` (see
/// `rebase_registration`). Its file identity must be one of theirs; any other
/// belongs to a change this swap does not know.
fn rebase_registered_instance(state: &LauncherState, from: &Instance, to: &Instance) -> Result<Instance, String> {
    state.update(|data| {
        let value = data
            .instances
            .iter_mut()
            .find(|entry| entry.id == from.id)
            .ok_or("实例已被移除")?;
        if file_identity(value) != file_identity(from) && file_identity(value) != file_identity(to) {
            return Err("当前实例信息已改变".into());
        }
        let rebased = rebase_registration(value, from, to)?;
        let previous = std::mem::replace(value, rebased.clone());
        reconcile_loader_parents(data, &previous, &rebased);
        Ok(rebased)
    })
}

fn replace_registered_instance(
    state: &LauncherState,
    expected: &Instance,
    replacement: &Instance,
) -> Result<(), String> {
    rebase_registered_instance(state, expected, replacement).map(|_| ())
}

fn require_no_pending_conversion(state: &LauncherState, instance: &Instance) -> Result<(), String> {
    let own = !matches!(conversion_journal_path(state, &instance.id)?.try_exists(), Ok(false));
    if own || pending_conversions(state)?.iter().any(|journal| {
        journal.reserves_directory(Path::new(&instance.game_directory))
            || journal.reserves_version(Path::new(&instance.game_folder), &instance.version_id)
    }) {
        return Err(crate::errors::CONVERSION_PENDING.into());
    }
    Ok(())
}

/// Launching or changing an instance while a restore or pack update of it is
/// unfinished would change what that recovery checks. An unreadable record
/// counts as unfinished.
pub(crate) fn require_no_pending_restore(state: &LauncherState, instance_id: &str) -> Result<(), String> {
    require_no_pending_restore_for(state, &instance(&state.snapshot()?, instance_id)?)
}

pub(crate) fn require_no_pending_restore_for(state: &LauncherState, instance: &Instance) -> Result<(), String> {
    require_no_pending_conversion(state, instance)?;
    match read_intent(&backup_folder(state, &instance.id)?) {
        Ok(None) => Ok(()),
        Ok(Some(_)) | Err(_) => Err(crate::errors::RESTORE_PENDING.into()),
    }
}

fn restore_target(state: &LauncherState, current: &Instance) -> AppResult<PathBuf> {
    let data = state.snapshot()?;
    let registered = instance(&data, &current.id)?;
    if file_identity(&registered) != file_identity(current) {
        return Err("当前实例信息已改变".into());
    }
    restore_directory(state, &data.config, &registered)
}

fn restore_directory(state: &LauncherState, config: &crate::models::Config, current: &Instance) -> AppResult<PathBuf> {
    require_no_pending_conversion(state, current)?;
    crate::commands::require_isolated_instance(current)
        .map_err(crate::errors::expected)?;
    let directory = crate::minecraft::game_directory(config, &current.version_id, Some(current))?;
    let target = state.games.require_directory_stopped(&directory, Some(&current.id), false)?;
    let configured = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    let configured = crate::processes::canonical_game_directory(&configured)?;
    let profile = crate::processes::canonical_game_directory(&state.data_dir)?;
    let source = build_checkout();
    let contains = |parent: &Path, child: &Path| crate::processes::directory_tail(child, parent).is_some();
    let overlaps = |a: &Path, b: &Path| contains(a, b) || contains(b, a);
    // Only an independent instance directory can be replaced in place.
    if contains(&target, &configured) || overlaps(&target, &profile) || source.as_deref().is_some_and(|source| contains(&target, source)) {
        return Err(SHARED_ROOT_RESTORE.into());
    }
    Ok(directory)
}

/// The checkout a development build runs from, which a restore must not
/// replace; it may not exist where the build runs.
#[cfg(any(test, debug_assertions))]
fn build_checkout() -> Option<PathBuf> {
    crate::processes::canonical_game_directory(Path::new(env!("CARGO_MANIFEST_DIR"))).ok()
}

/// A release build names no folder of the machine that built it: the path
/// remapping never rewrites a value env! compiles in.
#[cfg(not(any(test, debug_assertions)))]
fn build_checkout() -> Option<PathBuf> {
    None
}

const SHARED_ROOT_RESTORE: &str = "共享游戏根目录或启动器目录不能原地恢复。请将备份导入为新的独立实例。";

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub instance: Instance,
    pub previous_backup: Option<InstanceBackup>,
    pub previous_directory: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RecoverRestoreResult {
    pub instance: Instance,
    pub previous_backup: Option<InstanceBackup>,
    pub preserved_directory: Option<String>,
}

#[tauri::command]
pub async fn restore_instance_backup(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    backup_id: String,
    request_id: Option<String>,
) -> AppResult<RestoreResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state.operation.lock().await;
            let label = instance(&state.snapshot()?, &instance_id)?.name;
            let task = state.control.begin_with_display("restore", &instance_id, "恢复实例备份", &label)?;
            let arc = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || restore_inner(&arc, &instance_id, &backup_id))
                .await
                .unwrap_or_else(|e| Err(AppError::internal(format!("恢复任务异常：{e}"))));
            state
                .control
                .finish(&task, result.as_ref().err().map(backup_task_error));
            result
        })
        .await
}

fn backup_task_error(error: &AppError) -> &str {
    error.detail.as_deref().unwrap_or(&error.code)
}

#[tauri::command]
pub async fn recover_instance_restore(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    request_id: Option<String>,
) -> AppResult<RecoverRestoreResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state.operation.lock().await;
            validate_id(&instance_id)?;
            let label = state.snapshot()?.instances.into_iter()
                .find(|item| item.id == instance_id)
                .map_or_else(|| instance_id.clone(), |item| item.name);
            let task = state
                .control
                .begin_with_display("restore", &instance_id, "恢复中断的实例备份", &label)?;
            let arc = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || recover_restore_inner(&arc, &instance_id))
                .await
                .unwrap_or_else(|e| Err(AppError::internal(format!("恢复任务异常：{e}"))));
            state
                .control
                .finish(&task, result.as_ref().err().map(backup_task_error));
            result
        })
        .await
}

fn recover_restore_inner(state: &LauncherState, instance_id: &str) -> AppResult<RecoverRestoreResult> {
    let data = state.snapshot()?;
    let registered = data.instances.iter().find(|item| item.id == instance_id);
    let folder = backup_folder(state, instance_id)?;
    let intent = read_intent(&folder)
        .map_err(|err| match registered {
            Some(item) => RecoveryPaths::current(Path::new(&item.game_directory)).error("backup.restoreRecoveryRequired", err),
            None => AppError::new("backup.restoreRecoveryRequired").with_detail(err),
        })?
        .ok_or_else(|| AppError::new("backup.restoreRecoveryMissing"))?;
    let current = registered.unwrap_or(&intent.before);
    if current.id != instance_id {
        return Err(AppError::new("backup.restoreRecoveryRequired"));
    }
    let directory = restore_directory(state, &data.config, current)?;
    let paths = intent_paths(&intent, current, &directory).map_err(|err| {
        RecoveryPaths::current(&directory).error("backup.restoreRecoveryRequired", err)
    })?;
    recover_with_state(state, &folder, &intent, &paths, registered).map_err(|err| {
        paths.locations(&intent).error("backup.restoreRecoveryRequired", err)
    })
}

fn recover_with_state(
    state: &LauncherState,
    folder: &Path,
    intent: &RestoreIntent,
    paths: &RestorePaths,
    registered: Option<&Instance>,
) -> Result<RecoverRestoreResult, String> {
    let current = registered.unwrap_or(&intent.before);
    // Only what the files depend on says which side the registration is on;
    // a rename, launch time or play time written since stays the user's.
    let identity = file_identity(current);
    if identity != file_identity(&intent.before) && identity != file_identity(&intent.after) {
        return Err("实例已改变，已保留恢复副本".into());
    }

    // A pending recovery should validate against the pinned archive inventory
    // without selecting another user's game or accepting an unrelated snapshot.
    let original = intent
        .original
        .as_ref()
        .map(|backup| verify_archive(folder, backup, &current.id))
        .transpose()?;
    if registered.is_none() {
        // An expired registration may only be rebuilt from the matching pre-swap
        // backup at an instance path owned by a configured game folder.
        let data = state.snapshot()?;
        let owned = data.config.game_folder_roots().iter().any(|folder| {
            let Ok(root) = crate::processes::configured_game_root(Path::new(folder)) else { return false };
            let relative = if current.is_version_folder() {
                format!("versions/{}", current.version_id)
            } else {
                format!("instances/{}", current.id)
            };
            safe_join(&root, &relative).is_ok_and(|path| {
                crate::processes::directory_tail(&paths.live, &path).is_some_and(|tail| tail.as_os_str().is_empty())
            })
        });
        let (_, backup) = original.as_ref().ok_or("恢复记录与当前实例不一致")?;
        if !owned || !same_instance(&backup.instance, current)?
            || data.instances.iter().any(|item| crate::models::same_game_folder_path(&item.game_directory, &current.game_directory))
        {
            return Err("恢复记录与当前实例不一致".into());
        }
    }
    let selected = selected_files(folder, intent, &current.id)?;
    recover_layout(
        paths,
        original.as_ref().map(|(_, backup)| backup.files.as_slice()),
        &selected,
    )?;
    // Fields still as the swap wrote them go back; nothing to write when the
    // registration never left `before`.
    let instance = if registered.is_none() {
        state.update(|data| {
            if data.instances.iter().any(|item| item.id == current.id
                || crate::models::same_game_folder_path(&item.game_directory, &current.game_directory))
            {
                return Err("当前实例信息已改变".into());
            }
            data.instances.push(current.clone());
            reconcile_loader_parents(data, &intent.after, current);
            Ok(current.clone())
        })?
    } else if same_instance(&rebase_registration(current, &intent.after, &intent.before)?, current)? {
        current.clone()
    } else {
        rebase_registered_instance(state, &intent.after, &intent.before)?
    };
    let previous_backup = original
        .map(|(path, archive)| {
            fs::metadata(&path).map(|stat| {
                backup_entry(
                    &path,
                    &intent.original.as_ref().unwrap().id.to_string(),
                    stat.len(),
                    &archive,
                )
            })
        })
        .transpose()
        .map_err(|e| e.to_string())?;
    // Until the marker is durable the intent must protect this copy from cleanup.
    let preserved_directory = if directory_present(&paths.stage)? {
        let marker = safe_join(&paths.stage, crate::modpacks::KEPT_STAGE_MARKER)?;
        fs::OpenOptions::new().write(true).create(true).truncate(false).open(marker)
            .and_then(|file| file.sync_all())
            .map_err(|e| format!("无法标记保留的恢复副本：{e}"))?;
        Some(paths.stage.to_string_lossy().into_owned())
    } else {
        None
    };
    clear_intent(folder)?;
    if intent.kind == RestoreKind::PackUpdate {
        let _ = fs::remove_file(pack_manifest_path(folder, intent.token)?);
    }
    Ok(RecoverRestoreResult {
        instance,
        previous_backup,
        preserved_directory,
    })
}

/// The files the intent's stage must hold: the selected backup's inventory,
/// or the file list a pack update recorded (checked against its hash).
fn selected_files(folder: &Path, intent: &RestoreIntent, instance_id: &str) -> Result<Vec<FileRecord>, String> {
    match intent.kind {
        RestoreKind::Backup => verify_archive(folder, &intent.selected, instance_id).map(|(_, archive)| archive.files),
        RestoreKind::PackUpdate => read_pack_manifest(folder, intent),
    }
}

/// A pack update's stage file list: beside the intent, which stays small
/// however many files a pack has.
fn pack_manifest_path(folder: &Path, token: Uuid) -> Result<PathBuf, String> {
    safe_join(folder, &format!("pack-update-{token}.json"))
}

const MAX_PACK_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

/// Writes the list without replacing anything and returns its hash.
fn write_pack_manifest(folder: &Path, token: Uuid, files: &[FileRecord]) -> Result<String, String> {
    let output = pack_manifest_path(folder, token)?;
    let temporary = safe_join(folder, &format!(".pack-update-{}.part", Uuid::new_v4()))?;
    let bytes = serde_json::to_vec(files).map_err(|e| e.to_string())?;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|e| e.to_string())?;
    let written = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|()| rename_owned_directory(&temporary, &output));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|e| format!("无法保存更新文件清单：{e}"))?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

fn read_pack_manifest(folder: &Path, intent: &RestoreIntent) -> Result<Vec<FileRecord>, String> {
    let path = pack_manifest_path(folder, intent.token)?;
    let mut file = fs::File::open(&path).map_err(|e| format!("无法读取更新文件清单：{e}"))?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("更新文件清单路径无效".into());
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(MAX_PACK_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PACK_MANIFEST_BYTES
        || format!("{:x}", Sha256::digest(&bytes)) != intent.selected.manifest_sha256
    {
        return Err("更新文件清单已改变".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| format!("更新文件清单无效：{e}"))
}

fn clear_intent(folder: &Path) -> Result<(), String> {
    fs::remove_file(safe_join(folder, RESTORE_INTENT)?)
        .map_err(|e| format!("无法清除恢复记录：{e}"))
}

fn matches_original_inventory(path: &Path, original: &[FileRecord]) -> Result<bool, String> {
    // Pre-C2 restore journals may include scratch in their automatic backup.
    // Respect those manifests instead of silently ignoring recorded files.
    let contains_legacy_scratch = original.iter().any(|file| {
        let mut components = Path::new(&file.relative).components();
        components.next().is_some_and(|part| is_runtime_scratch(Path::new(part.as_os_str())))
            && components.next().is_some_and(|part| runtime_directory_name(Path::new(part.as_os_str())))
            && components.next().is_some()
    });
    let actual = if contains_legacy_scratch {
        collect_files(path)?
    } else {
        collect_instance_files_controlled(path, None)?
    };
    Ok(actual == original)
}

/// Recover only known layouts and never replace an unrelated or modified live
/// directory. Compare both stage presence and file inventories; old and new
/// may be byte-identical and an empty folder is not equivalent to no folder.
fn recover_layout(
    paths: &RestorePaths,
    original: Option<&[FileRecord]>,
    selected: &[FileRecord],
) -> Result<(), String> {
    let (has_live, has_previous, has_stage) = (
        directory_present(&paths.live)?,
        directory_present(&paths.previous)?,
        directory_present(&paths.stage)?,
    );
    if has_stage {
        let mut files = collect_files(&paths.stage)?;
        // Recovery can stop between marking the copy and clearing the intent.
        if !selected.iter().any(|file| file.relative == crate::modpacks::KEPT_STAGE_MARKER) {
            files.retain(|file| file.relative != crate::modpacks::KEPT_STAGE_MARKER || file.size != 0);
        }
        if files != selected {
            return Err("暂存恢复目录已改变，已保留所有文件".into());
        }
    }
    if has_previous {
        let original = original.ok_or("恢复前没有活动目录，发现非预期副本")?;
        if !matches_original_inventory(&paths.previous, original)? {
            return Err("恢复前目录校验失败，已保留所有文件".into());
        }
        if has_live {
            if has_stage || collect_files(&paths.live)? != selected {
                return Err("活动目录不符合本次恢复记录，未覆盖".into());
            }
            rename_owned_directory(&paths.live, &paths.stage)
                .map_err(|e| format!("无法保留已发布的备份副本：{e}"))?;
        }
        // If interrupted after parking the selected live, a later recover sees
        // active missing with a verified previous and can resume just this move.
        return rename_owned_directory(&paths.previous, &paths.live)
            .map_err(|e| format!("无法复位恢复前目录：{e}"));
    }
    if let Some(original) = original {
        if !has_live || !matches_original_inventory(&paths.live, original)? {
            return Err("恢复前目录不存在或与备份不符，未覆盖活动目录".into());
        }
    } else if has_live {
        if has_stage || collect_files(&paths.live)? != selected {
            return Err("活动目录不符合本次恢复记录，未覆盖".into());
        }
        rename_owned_directory(&paths.live, &paths.stage)
            .map_err(|e| format!("无法保留已发布的备份副本：{e}"))?;
    }
    Ok(())
}

fn restore_inner(
    state: &LauncherState,
    instance_id: &str,
    backup_id: &str,
) -> AppResult<RestoreResult> {
    restore_inner_using(
        state,
        instance_id,
        backup_id,
        rename_owned_directory,
        replace_registered_instance,
    )
}

fn restore_inner_using(
    state: &LauncherState,
    instance_id: &str,
    backup_id: &str,
    move_dir: impl FnMut(&Path, &Path) -> std::io::Result<()>,
    replace: impl FnOnce(&LauncherState, &Instance, &Instance) -> Result<(), String>,
) -> AppResult<RestoreResult> {
    let current = instance(&state.snapshot()?, instance_id)?;
    let directory = restore_target(state, &current)?;
    let folder = backup_folder(state, instance_id)?;
    match read_intent(&folder) {
        Ok(None) => (),
        Ok(Some(pending)) => {
            let locations = intent_paths(&pending, &current, &directory).map_or_else(
                |_| RecoveryPaths::current(&directory).of(pending.kind),
                |paths| paths.locations(&pending),
            );
            return Err(locations.error(
                "backup.restoreRecoveryRequired",
                "此实例有未完成的恢复，请先显式恢复",
            ));
        }
        Err(error) => {
            return Err(
                RecoveryPaths::current(&directory).error("backup.restoreRecoveryRequired", error)
            )
        }
    }

    let selected_id = Uuid::parse_str(backup_id).map_err(|_| AppError::new("backup.notFound"))?;
    if selected_id.to_string() != backup_id {
        return Err(AppError::new("backup.notFound"));
    }
    let (archive, metadata) = selected_archive(&folder, selected_id)
        .map_err(|e| AppError::new("backup.invalid").with_detail(e))?;
    if metadata.instance.id != instance_id {
        return Err(AppError::new("backup.notFound"));
    }
    // A backup of another kind of instance keeps the id but not the layout:
    // the backup a conversion takes first is of the managed instance, without
    // `<name>.json`. Restoring it in place would delete the version profile
    // and turn the record back into a managed one inside versions/. It can
    // still be imported as a new instance.
    if metadata.instance.is_version_folder() != current.is_version_folder()
        || (current.is_version_folder()
            && !metadata.instance.version_id.eq_ignore_ascii_case(&current.version_id))
    {
        return Err(AppError::new(crate::errors::BACKUP_KIND_MISMATCH));
    }
    let mut restored = metadata.instance.clone();
    validate_id(&restored.version_id)?;
    restored.game_directory = current.game_directory.clone();
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&directory, token)?;
    let mut staging = StagingDirectory::create_locked(paths.stage.clone())?;
    if directory_present(&paths.previous)? {
        return Err("恢复副本目录已存在".into());
    }
    crate::modpacks::extract_zip_controlled(
        &archive,
        staging.path(),
        "",
        &["launcher-backup.json"],
        Some(state),
    )?;
    if collect_files_controlled(staging.path(), Some(state))? != metadata.files {
        return Err(AppError::new("backup.invalid"));
    }

    let (previous_backup, original) = if directory_present(&paths.live)? {
        crate::resources::recover_game_deletions(state, &paths.live)?;
        let backup = backup_inner(state, &current)?;
        let id = Uuid::parse_str(&backup.id).map_err(|_| "恢复前备份标识无效")?;
        let original = identify_archive(id, &read_backup(Path::new(&backup.path))?)?;
        (Some(backup), Some(original))
    } else {
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        (None, None)
    };
    sync_checkpoint(state)?;
    let intent = RestoreIntent {
        token,
        kind: RestoreKind::Backup,
        before: current.clone(),
        after: restored.clone(),
        original,
        selected: identify_archive(selected_id, &metadata)?,
    };
    staging.save_intent(state, &folder, &intent, &metadata.files)?;

    swap_instance_directory_using(
        state,
        &folder,
        &intent,
        &paths,
        &current,
        &restored,
        move_dir,
        replace,
    )?;
    Ok(RestoreResult {
        instance: restored,
        previous_backup,
        previous_directory: paths.locations(&intent).previous_directory,
    })
}

/// Publish the staged directory that `intent` records: park the live
/// directory, move the stage into place and update the registration. Any
/// failure rolls back from the durable intent; the intent is cleared only after
/// a complete publish. Restore uses it now; pack updates reuse it with their own
/// `after` registration.
#[allow(clippy::too_many_arguments)]
fn swap_instance_directory_using(
    state: &LauncherState,
    folder: &Path,
    intent: &RestoreIntent,
    paths: &RestorePaths,
    current: &Instance,
    after: &Instance,
    mut move_dir: impl FnMut(&Path, &Path) -> std::io::Result<()>,
    replace: impl FnOnce(&LauncherState, &Instance, &Instance) -> Result<(), String>,
) -> AppResult<()> {
    let publish = (|| -> Result<(), String> {
        if intent.original.is_some() {
            move_dir(&paths.live, &paths.previous).map_err(|e| e.to_string())?;
        }
        move_dir(&paths.stage, &paths.live).map_err(|e| e.to_string())?;
        replace(state, current, after)
    })();
    if let Err(error) = publish {
        let on_disk = state
            .snapshot()
            .and_then(|data| instance(&data, &current.id));
        return Err(
            match on_disk.and_then(|on_disk| recover_with_state(state, folder, intent, paths, Some(&on_disk))) {
                Ok(_) => paths.locations(intent).error("backup.restoreRolledBack", error),
                Err(recovery) => paths.locations(intent).error(
                    "backup.restoreRecoveryRequired",
                    format!("{error}; {recovery}"),
                ),
            },
        );
    }
    clear_intent(folder).map_err(|error| {
        paths
            .locations(intent)
            .error("backup.restoreRecoveryRequired", error)
    })
}

/// A pack update's copy of an instance: beside the live directory, owned by
/// this update until its intent takes it over.
pub(crate) struct PackStage {
    token: Uuid,
    paths: RestorePaths,
    staging: StagingDirectory,
    folder: PathBuf,
    original: RestoreIdentity,
    previous_backup: InstanceBackup,
    /// The live files as copied (instance scope).
    pub(crate) files: Vec<FileRecord>,
}

impl PackStage {
    pub(crate) fn path(&self) -> &Path {
        self.staging.path()
    }
}

pub(crate) struct PackUpdateDone {
    pub(crate) instance: Instance,
    pub(crate) previous_backup: InstanceBackup,
    /// The old directory, kept when it changed while the update ran.
    pub(crate) previous_directory: Option<String>,
}

/// The directory a modpack update may replace: the same rules as a restore
/// (stopped, not a shared root), and no unfinished restore or update.
pub(crate) fn pack_update_target(state: &LauncherState, current: &Instance) -> AppResult<PathBuf> {
    let directory = restore_target(state, current).map_err(|error| {
        if error.detail.as_deref() == Some(SHARED_ROOT_RESTORE)
            || error.code == crate::errors::INSTANCE_SHARED_ROOT
        {
            crate::errors::expected(crate::modpacks::pack_update::SHARED_ROOT)
        } else {
            error
        }
    })?;
    let folder = backup_folder(state, &current.id)?;
    match read_intent(&folder) {
        Ok(None) => Ok(directory),
        Ok(Some(pending)) => {
            let locations = intent_paths(&pending, current, &directory).map_or_else(
                |_| RecoveryPaths::current(&directory).of(pending.kind),
                |paths| paths.locations(&pending),
            );
            Err(locations.error("backup.restoreRecoveryRequired", "此实例有未完成的恢复，请先显式恢复"))
        }
        Err(error) => Err(RecoveryPaths::current(&directory).error("backup.restoreRecoveryRequired", error)),
    }
}

/// An automatic backup of the live directory, then a verified copy of it
/// (instance scope) beside it, which the update changes.
pub(crate) fn stage_pack_update(state: &LauncherState, current: &Instance) -> AppResult<PackStage> {
    let directory = pack_update_target(state, current)?;
    let folder = backup_folder(state, &current.id)?;
    // With no intent pending, a file list left by an update whose cleanup
    // failed belongs to nothing.
    sweep_pack_manifests(&folder);
    let token = Uuid::new_v4();
    let paths = RestorePaths::new(&directory, token)?;
    if directory_present(&paths.previous)? || directory_present(&paths.stage)? {
        return Err("更新副本目录已存在".into());
    }
    crate::resources::recover_game_deletions(state, &directory)?;
    let previous_backup = backup_inner(state, current)?;
    crate::modpacks::pack_update::at(&directory, "backup");
    let id = Uuid::parse_str(&previous_backup.id).map_err(|_| "更新前备份标识无效")?;
    let backed_up = read_backup(Path::new(&previous_backup.path))?;
    let original = identify_archive(id, &backed_up)?;
    let files = collect_instance_files_controlled(&directory, Some(state))?;
    // The copy is of what the backup holds: recovery restores the backup, and
    // the old directory is removed only while it still matches the copy.
    if files != backed_up.files {
        return Err(crate::modpacks::pack_update::PLAN_CHANGED.into());
    }
    let staging = StagingDirectory::create_locked(paths.stage.clone())?;
    copy_into_snapshot(&directory, staging.path(), &files, InventoryScope::Instance, Some(state))?;
    Ok(PackStage { token, paths, staging, folder, original, previous_backup, files })
}

/// Checks that the changed copy holds exactly `expected`, records the intent,
/// swaps the copy in like a restore (a failure rolls back from the intent),
/// then removes the previous directory: the automatic backup keeps it.
pub(crate) fn commit_pack_update(
    state: &LauncherState,
    stage: PackStage,
    current: &Instance,
    after: &Instance,
    expected: &[FileRecord],
) -> AppResult<PackUpdateDone> {
    commit_pack_update_using(state, stage, current, after, expected, rename_owned_directory, replace_registered_instance)
}

fn commit_pack_update_using(
    state: &LauncherState,
    stage: PackStage,
    current: &Instance,
    after: &Instance,
    expected: &[FileRecord],
    move_dir: impl FnMut(&Path, &Path) -> std::io::Result<()>,
    replace: impl FnOnce(&LauncherState, &Instance, &Instance) -> Result<(), String>,
) -> AppResult<PackUpdateDone> {
    let PackStage { token, paths, mut staging, folder, original, previous_backup, files } = stage;
    let actual = collect_files_controlled(staging.path(), Some(state))?;
    if !same_files(&actual, expected) {
        return Err(crate::modpacks::pack_update::STAGE_MISMATCH.into());
    }
    // The live directory must still be what was copied and backed up: the
    // intent describes it by that backup, and a change made meanwhile would
    // otherwise be parked out of sight.
    if collect_instance_files_controlled(&paths.live, Some(state))? != files {
        return Err(crate::modpacks::pack_update::PLAN_CHANGED.into());
    }
    let manifest_sha256 = write_pack_manifest(&folder, token, &actual)?;
    // The last point a cancel stops the update; the swap below runs to the end
    // or rolls back from the intent.
    let intent = RestoreIntent {
        token,
        kind: RestoreKind::PackUpdate,
        before: current.clone(),
        after: after.clone(),
        original: Some(original),
        selected: RestoreIdentity { id: token, manifest_sha256 },
    };
    let durable = sync_checkpoint(state).and_then(|()| staging.save_intent(state, &folder, &intent, &actual));
    if let Err(error) = durable {
        let _ = fs::remove_file(pack_manifest_path(&folder, token)?);
        return Err(error.into());
    }
    swap_instance_directory_using(state, &folder, &intent, &paths, current, after, move_dir, replace)?;
    let _ = fs::remove_file(pack_manifest_path(&folder, token)?);
    // The old directory goes only while it still is what the copy was made
    // from (the backup holds that); a change made during the update stays.
    if directory_present(&paths.previous).unwrap_or(false)
        && collect_instance_files_controlled(&paths.previous, None).is_ok_and(|old| old == files)
    {
        // Removing a large folder takes a while. Under the stage's name, which
        // its lock still claims, the startup sweep finishes what an ended
        // process left; a folder kept on purpose never gets that name.
        let removed = if rename_owned_directory(&paths.previous, &paths.stage).is_ok() {
            &paths.stage
        } else {
            &paths.previous
        };
        crate::modpacks::pack_update::at(&paths.live, "cleanup");
        let _ = fs::remove_dir_all(removed);
    }
    let previous_directory = directory_present(&paths.previous)
        .unwrap_or(true)
        .then(|| paths.previous.to_string_lossy().into_owned());
    Ok(PackUpdateDone { instance: after.clone(), previous_backup, previous_directory })
}

/// The same files, names compared without case.
fn same_files(a: &[FileRecord], b: &[FileRecord]) -> bool {
    let keyed = |records: &[FileRecord]| {
        let mut keys: Vec<_> = records
            .iter()
            .map(|record| (record.relative.to_lowercase(), record.size, record.sha256.to_ascii_lowercase()))
            .collect();
        keys.sort();
        keys
    };
    keyed(a) == keyed(b)
}

/// Removes file lists (and their partial writes) of pack updates that have
/// no intent; called only while no intent is pending.
fn sweep_pack_manifests(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let token = name
            .strip_prefix("pack-update-")
            .and_then(|rest| rest.strip_suffix(".json"))
            .or_else(|| name.strip_prefix(".pack-update-").and_then(|rest| rest.strip_suffix(".part")));
        if token.is_some_and(|token| Uuid::parse_str(token).is_ok())
            && fs::symlink_metadata(entry.path()).is_ok_and(|stat| stat.is_file())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[tauri::command]
pub async fn export_instance_zip(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    output_path: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let output_path = crate::storage::display_profile_path(&grants.consume(PathUse::InstanceArchive, &output_path, &window)?);
            let _operation = state.operation.lock().await;
            let label = instance(&state.snapshot()?, &instance_id)?.name;
            let task = state
                .control
                .begin_with_display("backup", &instance_id, "导出个人实例备份", &label)?;
            let arc = state.inner().clone();
            let result =
                tokio::task::spawn_blocking(move || export_zip_inner(&arc, &instance_id, &output_path))
                    .await
                    .unwrap_or_else(|e| Err(format!("导出任务异常：{e}")));
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result.map_err(crate::errors::expected)
        })
        .await
}

pub(crate) fn export_zip_inner(
    state: &LauncherState,
    instance_id: &str,
    output_path: &str,
) -> Result<String, String> {
    let value = instance(&state.snapshot()?, instance_id)?;
    require_no_pending_restore_for(state, &value)?;
    crate::commands::require_isolated_instance(&value)?;
    let source = stopped_instance_directory(state, &value)?;
    let output = checked_absolute(&crate::storage::to_process_path(Path::new(output_path))?)?;
    if output
        .extension()
        .and_then(|s| s.to_str())
        .is_none_or(|s| !s.eq_ignore_ascii_case("zip"))
    {
        return Err("个人备份导出路径必须以 .zip 结尾".into());
    }
    if crate::processes::directory_tail(&output, &source).is_some() {
        return Err("备份文件不能写入正在备份的实例目录".into());
    }
    let files = collect_instance_files_controlled(&source, Some(state))?;
    let dependencies = crate::modpacks::export_dependencies(state, &value)?;
    let manifest = BackupManifest {
        format_version: 1,
        instance: value,
        created_at: chrono::Utc::now().to_rfc3339(),
        files: files.clone(),
        dependencies,
        loader_switch: false,
    };
    write_archive_controlled(
        &source,
        &output,
        &files,
        "launcher-backup.json",
        &serde_json::to_vec(&manifest).map_err(|e| e.to_string())?,
        Some(state),
    )?;
    Ok(output.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod backup_recovery_tests;
