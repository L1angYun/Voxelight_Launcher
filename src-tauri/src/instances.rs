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
mod tests {
    use super::*;

    #[test]
    fn version_listing_must_finish_without_an_error_or_a_cutoff() {
        assert!(complete_version_listing((0..20_000).map(Ok)));
        assert!(!complete_version_listing((0..20_001).map(Ok)));
        assert!(!complete_version_listing([Ok(()), Err(std::io::ErrorKind::PermissionDenied.into())].into_iter()));
    }

    #[test]
    fn instance_fields_are_checked_before_consuming_the_icon_selection() {
        let (_, body) = include_str!("instances.rs").split_once("pub async fn update_instance(").unwrap();
        let body = crate::storage::executable_source(body.split_once("\n}").unwrap().0);
        let icon = body.find("grants.consume(PathUse::InstanceIcon").unwrap();
        for check in [
            "runtime_memory_changes(", "validate_game_save(", "validate_instance_memory(",
            "validate_changed_heap_arguments(", "window_size_changes(", "validate_name(",
            "category.chars().count()", "notes.chars().count()",
        ] {
            assert!(body.find(check).unwrap() < icon, "{check}");
        }
    }

    #[test]
    fn c5_instance_memory_changes_validate_modes_inherit_and_reset() {
        let apply = |changes: Vec<(String, Value)>, start: Instance| {
            let mut row = start;
            replace_metadata(&mut row, &changes).unwrap();
            row
        };
        let start = Instance {
            max_memory_mb: Some(6144), memory_mode: Some("manual".into()), min_memory_mb: Some(1024),
            ..Default::default()
        };
        assert!(runtime_memory_changes(false, None, Some("bogus".into()), None, false, false).is_err());
        assert!(runtime_memory_changes(false, Some(256), None, None, false, false).is_err());
        let inherit = apply(runtime_memory_changes(false, Some(4096), Some("inherit".into()), None, false, false).unwrap(), start.clone());
        assert_eq!((inherit.max_memory_mb, inherit.memory_mode.as_deref()), (None, None),
            "inherit must not leave a max that the legacy rule reads as manual");
        let reset = apply(runtime_memory_changes(true, None, None, None, false, false).unwrap(), start.clone());
        assert_eq!((reset.max_memory_mb, reset.memory_mode.as_deref(), reset.min_memory_mb), (None, None, None));
        let auto = apply(runtime_memory_changes(false, Some(6144), Some("auto".into()), None, false, false).unwrap(), start.clone());
        assert_eq!((auto.max_memory_mb, auto.memory_mode.as_deref(), auto.min_memory_mb), (Some(6144), Some("auto"), Some(1024)));
        let cleared = apply(runtime_memory_changes(false, None, None, None, true, false).unwrap(), start.clone());
        assert_eq!(cleared.min_memory_mb, None);
        let no_max = apply(runtime_memory_changes(false, None, Some("manual".into()), None, false, true).unwrap(), start.clone());
        assert_eq!((no_max.memory_mode.as_deref(), no_max.max_memory_mb, no_max.min_memory_mb), (Some("manual"), None, Some(1024)));
        let set = apply(runtime_memory_changes(false, None, None, Some(2048), false, false).unwrap(), start);
        assert_eq!(set.min_memory_mb, Some(2048));
    }

    #[test]
    fn m08_file_inventory_declines_deep_empty_directories() {
        let root = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/instance-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let leaf = (0..65).fold(root.path().to_owned(), |path, _| path.join("d"));
        std::fs::create_dir_all(leaf).unwrap();
        let result = collect_files(root.path());
        assert!(result.unwrap_err().contains("64"));
    }


    #[test]
    fn clone_is_verified_and_existing_destination_is_preserved() {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/instance-tests");
        let root = parent.join(uuid::Uuid::new_v4().to_string());
        let source = root.join("original");
        let copy = root.join("clone");
        fs::create_dir_all(source.join("saves/world")).unwrap();
        fs::write(source.join("saves/world/level.dat"), b"user world").unwrap();
        fs::create_dir(source.join(".launcher-temp")).unwrap();
        fs::write(source.join(".launcher-temp/world-import-data"), b"world import data").unwrap();
        let records = collect_files(&source).unwrap();
        copy_snapshot(&source, &copy, &records).unwrap();
        assert_eq!(
            fs::read(copy.join(".launcher-temp/world-import-data")).unwrap(),
            b"world import data"
        );
        assert_eq!(collect_files(&copy).unwrap(), records);
        assert!(copy_snapshot(&source, &copy, &records).is_err());
        assert_eq!(
            fs::read(copy.join("saves/world/level.dat")).unwrap(),
            b"user world"
        );
        assert!(
            root.is_absolute()
                && root.starts_with(&parent)
                && root.file_name().unwrap().to_string_lossy().len() == 36
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn c5_final_publisher_keeps_destination_created_after_preflight() {
        let fixture = StagingDirectory::create(Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(Uuid::new_v4().to_string())).unwrap();
        let source = fixture.path().join("owned.part");
        let destination = fixture.path().join("saved.zip");
        fs::write(&source, b"new temporary bytes").unwrap();
        assert!(!destination.exists());
        fs::write(&destination, b"user-owned bytes").unwrap();
        let result = publish_archive_file(&source, &destination);
        assert!(result.is_err(), "the final move itself must refuse replacement");
        assert_eq!(fs::read(&destination).unwrap(), b"user-owned bytes");
        assert_eq!(fs::read(&source).unwrap(), b"new temporary bytes");
    }

    #[test]
    fn archive_output_never_overwrites_existing_user_file() {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/instance-tests");
        let root = parent.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let output = root.join("my-backup.zip");
        fs::write(&output, b"original backup").unwrap();
        assert!(
            write_archive_controlled(&root, &output, &[], "launcher-backup.json", b"{}", None)
                .is_err()
        );
        assert_eq!(fs::read(&output).unwrap(), b"original backup");
        assert!(
            root.is_absolute()
                && root.starts_with(&parent)
                && root.file_name().unwrap().to_string_lossy().len() == 36
        );
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod backup_recovery_tests {
    use super::*;
    use std::io::Cursor;

    fn fixture_folder(prefix: &str) -> StagingDirectory {
        StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/instance-tests")
                .join(format!("{prefix}-{}", Uuid::new_v4())),
        )
        .unwrap()
    }

    fn backup_manifest(id: &str, path: &Path, records: Vec<FileRecord>) -> BackupManifest {
        BackupManifest {
            format_version: 1,
            instance: Instance {
                id: id.into(),
                game_directory: path.to_string_lossy().into_owned(),
                version_id: "1.20.1".into(),
                ..Instance::default()
            },
            created_at: "2026-11-16T12:01:00Z".into(),
            files: records,
            dependencies: BTreeMap::new(),
            loader_switch: false,
        }
    }

    fn write_backup_manifest(folder: &Path, id: Uuid, manifest: &BackupManifest) {
        let file = fs::File::create(folder.join(format!("{id}.zip"))).unwrap();
        let mut zip = ZipWriter::new(file);
        zip.start_file("launcher-backup.json", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&serde_json::to_vec(manifest).unwrap())
            .unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn clear_window_size_preserves_other_instance_settings() {
        let holder = fixture_folder("window-size");
        let state = fixture_state(holder.path(), &Instance {
            id: "test".into(), screen_width: Some(1280), screen_height: Some(720),
            max_memory_mb: Some(4096), ..Default::default()
        });
        let update = |width, clear| {
            let mut changes = Vec::new();
            window_size_changes(&mut changes, width, None, clear)?;
            state.update(|data| {
                let instance = &mut data.instances[0];
                replace_metadata(instance, &changes)?;
                Ok(instance.clone())
            })
        };
        assert!(update(Some(100), false).is_err());
        assert_eq!(update(Some(1600), false).unwrap().screen_height, Some(720));
        assert_eq!(update(None, false).unwrap().screen_width, Some(1600));
        let one = update(Some(1280), true).unwrap();
        assert_eq!((one.screen_width, one.screen_height), (Some(1280), None), "only the emptied side is cleared");
        let cleared = update(None, true).unwrap();
        assert_eq!((cleared.screen_width, cleared.screen_height), (None, None));
        let saved: Persisted = serde_json::from_slice(&fs::read(state.data_dir.join("state.json")).unwrap()).unwrap();
        let instance = &saved.instances[0];
        assert_eq!((instance.screen_width, instance.screen_height), (None, None));
        assert_eq!(instance.max_memory_mb, Some(4096));
    }

    fn fixture_state(root: &Path, instance: &Instance) -> LauncherState {
        let data_dir = root.join("launcher-data");
        fs::create_dir_all(&data_dir).unwrap();
        LauncherState::test_fixture(
            data_dir,
            Persisted {
                config: crate::models::Config {
                    game_directory: root.join("game").to_string_lossy().into_owned(),
                    ..Default::default()
                },
                instances: vec![instance.clone()],
                ..Default::default()
            },
            reqwest::Client::builder().no_proxy().build().unwrap(),
        )
    }

    #[test]
    fn c39_failed_save_discards_the_new_icon_only() {
        let holder = fixture_folder("c39-failed");
        let record = Instance { id: "test".into(), ..Default::default() };
        let state = fixture_state(holder.path(), &record);
        let source = holder.path().join("image.png");
        fs::write(&source, b"selected").unwrap();
        let saved = save_instance_changes(&state, &record, vec![], Some(source.clone())).unwrap();
        fs::write(state.data_dir.join("state.json"), b"{}").unwrap();
        assert!(save_instance_changes(&state, &saved, vec![], Some(source.clone())).is_err());
        assert_eq!(crate::parts::file_count(state.data_dir.join("instance-icons")), 1);
        assert!(Path::new(saved.icon_path.as_ref().unwrap()).is_file() && source.is_file());
    }

    #[test]
    fn c39_changes_reclaim_only_unreferenced_custom_icons() {
        let holder = fixture_folder("c39-changes");
        let source = holder.path().join("image.png");
        fs::write(&source, b"selected").unwrap();
        let record = Instance {
            id: "test".into(), icon_path: Some(source.to_string_lossy().into_owned()), ..Default::default()
        };
        let state = fixture_state(holder.path(), &record);
        let change = |item: &Instance| save_instance_changes(&state, item, vec![], Some(source.clone())).unwrap();
        let clear = |item: &Instance| save_instance_changes(&state, item, vec![("iconPath".into(), Value::Null)], None).unwrap();
        let first = change(&record);
        let second = change(&first);
        assert!(!Path::new(first.icon_path.as_ref().unwrap()).exists());
        let copy = Instance { id: "copy".into(), hidden: true, ..second.clone() };
        state.update(|data| { data.instances.push(copy.clone()); Ok(()) }).unwrap();
        clear(&second);
        let shared = Path::new(second.icon_path.as_ref().unwrap());
        assert!(shared.is_file());
        clear(&copy);
        assert!(!shared.exists());
        assert!(source.is_file());
    }

    fn with_instance_scratch(
        verify: impl FnOnce(&LauncherState, &Instance, &Path) + Send + 'static,
    ) {
        let root = fixture_folder("a3-scratch");
        let source = root.path().join("game/instances/source");
        let scratch = source.join(".launcher-temp/run-c6792868-d4ed-42d8-a6fc-4251c8726903");
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("launcher.args"), b"runtime only").unwrap();
        fs::create_dir_all(source.join("config/.launcher-temp")).unwrap();
        fs::write(source.join("config/.launcher-temp/preserved.txt"), b"user config").unwrap();
        fs::create_dir_all(source.join("saves/world")).unwrap();
        fs::write(source.join("saves/world/level.dat"), b"user world").unwrap();
        let instance = backup_manifest("source", &source, vec![]).instance;
        let state = fixture_state(root.path(), &instance);
        let path = root.path().to_owned();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::task::spawn_blocking(move || verify(&state, &instance, &path))
                    .await
                    .unwrap()
            });
        assert_eq!(fs::read(scratch.join("launcher.args")).unwrap(), b"runtime only");
    }

    fn assert_instance_archive_omits_runtime_scratch(path: &Path) {
        let expected = ["config/.launcher-temp/preserved.txt", "saves/world/level.dat"];
        let manifest = read_backup(path).unwrap();
        let listed = manifest
            .files
            .iter()
            .map(|record| record.relative.as_str())
            .collect::<Vec<_>>();
        assert_eq!(listed, expected, "manifest inventory");
        let mut archive = ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
        let mut names = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
            .collect::<Vec<_>>();
        names.sort_unstable();
        assert_eq!(
            names,
            [expected[0], "launcher-backup.json", expected[1]],
            "ZIP member inventory"
        );
    }

    #[test]
    fn a3_instance_backup_omits_only_top_level_launcher_scratch() {
        with_instance_scratch(|state, instance, _| {
            let archive = backup_inner(state, instance).unwrap();
            assert_instance_archive_omits_runtime_scratch(Path::new(&archive.path));
        });
    }

    #[test]
    fn a3_personal_backup_omits_only_top_level_launcher_scratch() {
        with_instance_scratch(|state, instance, root| {
            let output = root.join("personal.zip");
            export_zip_inner(state, &instance.id, output.to_str().unwrap()).unwrap();
            assert_instance_archive_omits_runtime_scratch(&output);
        });
    }

    #[test]
    fn completed_clone_identifies_the_new_instance() {
        let root = fixture_folder("clone-task");
        let source = root.path().join("game/instances/source");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("options.txt"), b"test").unwrap();
        let mut original = backup_manifest("source", &source, vec![]).instance;
        original.last_played = Some("2026-12-01T10:00:00Z".into());
        original.last_patched_lwjgl = Some(crate::processes::PatchedLwjgl {
            version: "3.3.1".into(),
            sha256: "a".repeat(64),
        });
        original.failed_patched_lwjgl_sha256 = Some("a".repeat(64));
        let state = Arc::new(fixture_state(root.path(), &original));
        let copy = tokio::runtime::Runtime::new().unwrap()
            .block_on(crate::commands::copy_instance_inner(&state, &original.id, Some("Pine Copy")))
            .unwrap();
        let task = &state.control.list()[0];
        assert_eq!(task.status, "completed");
        assert_eq!(task.display_target.as_deref(), Some("Pine Copy"));
        assert_ne!(copy.id, original.id);
        assert_eq!(serde_json::to_value(task).unwrap()["resultInstanceId"], copy.id);
        let saved = state.snapshot().unwrap();
        let source = instance(&saved, &original.id).unwrap();
        assert_eq!(source.last_patched_lwjgl, original.last_patched_lwjgl);
        assert_eq!(source.failed_patched_lwjgl_sha256, original.failed_patched_lwjgl_sha256);
        for clone in [instance(&saved, &copy.id).unwrap(), copy] {
            assert_eq!(clone.last_played, None);
            assert_eq!((clone.last_patched_lwjgl, clone.failed_patched_lwjgl_sha256), (None, None));
        }
    }

    #[test]
    fn a3_clone_omits_only_top_level_launcher_scratch() {
        with_instance_scratch(|state, instance, _| {
            let cloned = clone_inner(state, &instance.id, "Cloned instance").unwrap();
            let destination = Path::new(&cloned.game_directory);
            assert!(!destination.join(".launcher-temp").exists());
            assert_eq!(
                fs::read(destination.join("config/.launcher-temp/preserved.txt")).unwrap(),
                b"user config"
            );
            assert_eq!(
                fs::read(destination.join("saves/world/level.dat")).unwrap(),
                b"user world"
            );
        });
    }

    #[test]
    fn c3_restore_target_refuses_a_running_root() {
        let fixture = crate::storage::SameRootFixture::new();
        assert!(restore_target(&fixture.state, &fixture.instance).is_ok());
        fixture.mark_running();
        let error = restore_target(&fixture.state, &fixture.instance).unwrap_err();
        assert_eq!(error.code, "instance.running");
    }

    #[test]
    fn a4_same_root_blocks_instance_backup_personal_export_and_clone() {
        let fixture = crate::storage::SameRootFixture::new();
        let original = fixture.game.join("user-option.txt");
        fs::write(&original, b"user bytes").unwrap();
        fixture.mark_running();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::task::spawn_blocking(move || {
                    let output_parent = fixture.root().join("export");
                    let output = output_parent.join("personal.zip");
                    let export = export_zip_inner(
                        &fixture.state,
                        &fixture.instance.id,
                        output.to_str().unwrap(),
                    );
                    let backup = backup_inner(&fixture.state, &fixture.instance);
                    let clone = clone_inner(&fixture.state, &fixture.instance.id, "New clone");
                    for (name, error) in [
                        ("personal export", export.err()),
                        ("instance backup", backup.err()),
                        ("clone", clone.err()),
                    ] {
                        let error = error.unwrap_or_else(|| panic!("{name} accepted a running root"));
                        assert_eq!(crate::errors::expected(error).code, "instance.running", "{name}");
                    }
                    assert!(!output_parent.exists());
                    assert!(!fixture.state.data_dir.join("instance-backups").exists());
                    let siblings = crate::parts::file_count(fixture.game.parent().unwrap());
                    assert_eq!(siblings, 1, "no clone directory or temporary copy");
                    assert_eq!(fs::read(original).unwrap(), b"user bytes");
                })
                .await
                .unwrap()
            });
    }

    #[cfg(windows)]
    #[test]
    fn r4_restore_refuses_the_launcher_profile_and_its_subdirectory() {
        let root = fixture_folder("r4-restore-profile");
        let profile = root.path().join("profile");
        fs::create_dir_all(profile.join("internal")).unwrap();
        for target in [profile.clone(), profile.join("internal")] {
            let instance = Instance {
                id: "restore-example".into(), version_id: "1.20.1".into(),
                game_directory: target.display().to_string(), ..Instance::default()
            };
            let state = LauncherState::test_fixture(
                profile.canonicalize().unwrap(),
                Persisted {
                    config: crate::models::Config {
                        game_directory: root.path().join("game").display().to_string(),
                        ..Default::default()
                    },
                    instances: vec![instance.clone()],
                    ..Default::default()
                },
                crate::storage::test_client(),
            );
            let error = restore_target(&state, &instance).unwrap_err();
            assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("不能原地恢复")));
        }
    }

    #[test]
    fn malformed_and_misattributed_backups_keep_the_valid_history_accessible() {
        let folder = fixture_folder("history");
        let good = Uuid::new_v4();
        let other = Uuid::new_v4();
        let broken = Uuid::new_v4();
        write_backup_manifest(
            folder.path(),
            good,
            &backup_manifest("test", folder.path(), vec![]),
        );
        write_backup_manifest(
            folder.path(),
            other,
            &backup_manifest("other", folder.path(), vec![]),
        );
        let broken_path = folder.path().join(format!("{broken}.zip"));
        fs::write(&broken_path, b"owned malformed archive").unwrap();
        let history = backup_history(folder.path(), "test").unwrap();
        assert_eq!(
            history
                .backups
                .into_iter()
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            [good.to_string()]
        );
        let warnings: BTreeMap<_, _> = history
            .warnings
            .into_iter()
            .map(|warning| (warning.file_name, warning.reason))
            .collect();
        assert_eq!(
            warnings.get(&format!("{broken}.zip")),
            Some(&BackupWarningReason::Invalid)
        );
        assert_eq!(
            warnings.get(&format!("{other}.zip")),
            Some(&BackupWarningReason::WrongInstance)
        );
        assert_eq!(fs::read(&broken_path).unwrap(), b"owned malformed archive");
    }

    #[test]
    fn low_version_restore_staging_lives_outside_versions() {
        let root = fixture_folder("restore-staging-location");
        let live = root.path().join("versions/Pack");
        fs::create_dir_all(&live).unwrap();
        let paths = RestorePaths::new(&live, Uuid::new_v4()).unwrap();
        assert!(paths.stage.starts_with(root.path().join(".voxelight-staging")));
        assert!(paths.previous.starts_with(root.path().join(".voxelight-staging")));
        assert!(!paths.stage.starts_with(root.path().join("versions")));
        assert!(!paths.previous.starts_with(root.path().join("versions")));
    }

    #[test]
    fn n2_a_staged_publish_rejects_a_missing_or_changed_expected_file() {
        let root = fixture_folder("verify-staged");
        let stage = root.path().join("stage");
        fs::create_dir_all(stage.join("mods")).unwrap();
        fs::write(stage.join("mods/a.jar"), b"a").unwrap();
        fs::write(stage.join("mods/b.jar"), b"b").unwrap();
        let expected = collect_files(&stage).unwrap();
        verify_staged_files(&stage, &expected).unwrap();
        fs::remove_file(stage.join("mods/b.jar")).unwrap();
        let error = verify_staged_files(&stage, &expected).unwrap_err();
        assert!(error.contains("mods/b.jar"), "{error}");
        fs::write(stage.join("mods/b.jar"), b"changed").unwrap();
        assert!(verify_staged_files(&stage, &expected).is_err(), "changed bytes are refused too");
        fs::write(stage.join("mods/b.jar"), b"b").unwrap();
        require_staged_file(&stage, "mods/a.jar").unwrap();
        assert!(require_staged_file(&stage, "mods/missing.jar").is_err());
    }

    #[test]
    fn audit_b_staged_publish_refuses_unexpected_extra_files() {
        let root = fixture_folder("verify-extra");
        let stage = root.path().join("stage");
        fs::create_dir_all(stage.join("mods")).unwrap();
        fs::write(stage.join("mods/a.jar"), b"a").unwrap();
        let expected = collect_files(&stage).unwrap();
        verify_staged_files(&stage, &expected).unwrap();
        fs::write(stage.join("unexpected.txt"), b"extra").unwrap();
        let error = verify_staged_files(&stage, &expected).unwrap_err();
        assert!(error.contains("unexpected.txt"), "{error}");
    }

    #[test]
    fn staging_owns_only_its_exclusive_directory_and_can_preserve_verified_copies() {
        let root = fixture_folder("staging");
        let existing = root.path().join("existing");
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("data"), b"independent").unwrap();
        assert!(StagingDirectory::create(existing.clone()).is_err());
        assert_eq!(fs::read(existing.join("data")).unwrap(), b"independent");
        let failed = root.path().join("failed");
        {
            let stage = StagingDirectory::create(failed.clone()).unwrap();
            fs::write(stage.path().join("data"), b"partial").unwrap();
        }
        assert!(!failed.exists());
        let recovery_copy = root.path().join("complete");
        {
            let mut stage = StagingDirectory::create(recovery_copy.clone()).unwrap();
            fs::write(stage.path().join("data"), b"complete").unwrap();
            stage.preserve();
        }
        assert_eq!(fs::read(recovery_copy.join("data")).unwrap(), b"complete");
        let published_from = root.path().join("old-stage-name");
        let published_to = root.path().join("published");
        {
            let mut stage = StagingDirectory::create(published_from.clone()).unwrap();
            fs::write(stage.path().join("data"), b"published").unwrap();
            stage.publish(&published_to).unwrap();
            fs::create_dir(&published_from).unwrap();
            fs::write(published_from.join("data"), b"new owner").unwrap();
        }
        assert_eq!(fs::read(published_from.join("data")).unwrap(), b"new owner");
        assert_eq!(fs::read(published_to.join("data")).unwrap(), b"published");

        // A failed publish keeps the named staging folder the error message
        // points at, with every completed file still in it.
        let kept_stage = root.path().join("kept-stage");
        let occupied = root.path().join("occupied");
        fs::create_dir(&occupied).unwrap();
        {
            let mut stage = StagingDirectory::create(kept_stage.clone()).unwrap();
            fs::write(stage.path().join("data"), b"completed").unwrap();
            assert!(stage.publish(&occupied).is_err());
        }
        assert_eq!(fs::read(kept_stage.join("data")).unwrap(), b"completed");
    }

    #[test]
    fn recovery_move_never_replaces_even_an_empty_occupied_target() {
        let root = fixture_folder("publish");
        let source = root.path().join("source");
        let target = root.path().join("target");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(source.join("fixture"), b"source").unwrap();
        assert!(rename_owned_directory(&source, &target).is_err());
        assert!(target.is_dir() && fs::read_dir(&target).unwrap().next().is_none());
        assert!(source.join("fixture").is_file());
        fs::remove_dir(&target).unwrap();
        rename_owned_directory(&source, &target).unwrap();
        assert!(!source.exists() && target.join("fixture").is_file());
    }

    #[test]
    fn backed_up_large_entries_emit_zip64_local_headers_with_readable_stored_data() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("large", backup_file_options(4 * 1024 * 1024 * 1024))
            .unwrap();
        zip.write_all(b"finite stand-in for large payload").unwrap();
        zip.start_file("small", backup_file_options(32)).unwrap();
        zip.write_all(b"small payload").unwrap();
        let cursor = zip.finish().unwrap();
        let header = cursor.get_ref();
        assert_eq!(&header[0..4], b"PK\x03\x04");
        assert_eq!(&header[18..26], &[0xff; 8]);
        let mut zip = ZipArchive::new(cursor).unwrap();
        let mut entry = zip.by_name("large").unwrap();
        assert_eq!(entry.compression(), CompressionMethod::Stored);
        let mut actual = String::new();
        entry.read_to_string(&mut actual).unwrap();
        assert_eq!(actual, "finite stand-in for large payload");
        drop(entry);
        assert_eq!(
            zip.by_name("small").unwrap().compression(),
            CompressionMethod::Deflated
        );
    }

    fn place(path: &Path, data: &[u8]) -> Vec<FileRecord> {
        fs::create_dir(path).unwrap();
        fs::write(path.join("fixture"), data).unwrap();
        collect_files(path).unwrap()
    }

    #[test]
    fn interrupted_restores_continue_from_each_known_directory_layout() {
        let old = b"prior instance files";
        let new = b"selected archive files";
        for step in [
            "beforeMove",
            "oldMoved",
            "newPublished",
            "newParked",
            "oldReapplied",
        ] {
            let root = fixture_folder("restore");
            let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
            let old_files = place(
                if matches!(step, "beforeMove" | "oldReapplied") {
                    &paths.live
                } else {
                    &paths.previous
                },
                old,
            );
            let new_files = place(
                if step == "newPublished" {
                    &paths.live
                } else {
                    &paths.stage
                },
                new,
            );
            recover_layout(&paths, Some(&old_files), &new_files).unwrap();
            recover_layout(&paths, Some(&old_files), &new_files).unwrap();
            assert_eq!(fs::read(paths.live.join("fixture")).unwrap(), old);
            assert_eq!(fs::read(paths.stage.join("fixture")).unwrap(), new);
            assert!(!paths.previous.exists());
        }
    }


    fn assert_restore_uses_backup_scope_and_preserves_runtime_scratch(step: &str) {
        fn with_scratch(root: &Path, contents: &[u8]) -> PathBuf {
            let directory = root
                .join(".launcher-temp")
                .join(format!("run-{}", Uuid::new_v4()));
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join("launcher.args"), contents).unwrap();
            directory.strip_prefix(root).unwrap().join("launcher.args")
        }
        let root = fixture_folder("restore-scratch");
        let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
        let old = if step == "beforeMove" {
            &paths.live
        } else {
            &paths.previous
        };
        place(old, b"live data");
        let old_scratch = with_scratch(old, b"live scratch");
        let original = collect_instance_files_controlled(old, None).unwrap();
        assert_eq!(original.len(), 1);

        // Legacy selected archives can include top-level scratch. Their
        // exact contents must still be verified and parked on rollback.
        let new = if step == "newPublished" {
            &paths.live
        } else {
            &paths.stage
        };
        place(new, b"legacy selected backup");
        let new_scratch = with_scratch(new, b"legacy scratch");
        let selected = collect_files(new).unwrap();
        assert_eq!(selected.len(), 2);
        {
            fs::write(new.join(&new_scratch), b"changed legacy scratch").unwrap();
            assert!(recover_layout(&paths, Some(&original), &selected).is_err());
            assert_eq!(fs::read(old.join(&old_scratch)).unwrap(), b"live scratch");
            assert_eq!(
                fs::read(new.join(&new_scratch)).unwrap(),
                b"changed legacy scratch"
            );
            fs::write(new.join(&new_scratch), b"legacy scratch").unwrap();
        }

        for _ in 0..2 {
            recover_layout(&paths, Some(&original), &selected)
                .unwrap_or_else(|error| panic!("{step}: {error}"));
        }
        assert_eq!(
            fs::read(paths.live.join(old_scratch)).unwrap(),
            b"live scratch"
        );
        assert_eq!(
            fs::read(paths.stage.join(new_scratch)).unwrap(),
            b"legacy scratch"
        );
        assert_eq!(fs::read(paths.live.join("fixture")).unwrap(), b"live data");
        assert!(!paths.previous.exists());
    }

    #[test]
    fn interrupted_restore_recovers_before_move_with_runtime_scratch() {
        assert_restore_uses_backup_scope_and_preserves_runtime_scratch("beforeMove");
    }

    #[test]
    fn interrupted_restore_recovers_moved_original_with_runtime_scratch() {
        assert_restore_uses_backup_scope_and_preserves_runtime_scratch("oldMoved");
    }

    #[test]
    fn interrupted_restore_rolls_back_published_snapshot_with_runtime_scratch() {
        assert_restore_uses_backup_scope_and_preserves_runtime_scratch("newPublished");
    }

    #[test]
    fn interrupted_restore_checks_scratch_if_legacy_original_journal_included_it() {
        let root = fixture_folder("restore-legacy-original");
        let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
        place(&paths.previous, b"legacy original");
        let scratch = paths.previous.join(".launcher-temp/legacy-file");
        fs::create_dir(scratch.parent().unwrap()).unwrap();
        fs::write(&scratch, b"legacy original scratch").unwrap();
        let original = collect_files(&paths.previous).unwrap();
        let selected = place(&paths.stage, b"selected backup");
        fs::write(&scratch, b"changed legacy original scratch").unwrap();
        assert!(recover_layout(&paths, Some(&original), &selected).is_err());
        assert!(!paths.live.exists());
        fs::write(scratch, b"legacy original scratch").unwrap();
        recover_layout(&paths, Some(&original), &selected).unwrap();
        assert_eq!(collect_files(&paths.live).unwrap(), original);
    }

    #[test]
    fn interrupted_restore_refuses_changed_live_or_mismatched_previous_before_moving() {
        let root = fixture_folder("restore-conflict");
        let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
        let old_files = place(&paths.previous, b"original");
        let new_files = place(&paths.stage, b"restored");
        let external_files = place(&paths.live, b"independently created");
        assert!(recover_layout(&paths, Some(&old_files), &new_files).is_err());
        assert_eq!(collect_files(&paths.live).unwrap(), external_files);
        assert_eq!(collect_files(&paths.previous).unwrap(), old_files);
        rename_owned_directory(&paths.live, &root.path().join("outside-the-restore")).unwrap();
        rename_owned_directory(&paths.stage, &paths.live).unwrap();
        fs::write(paths.previous.join("fixture"), b"changed original").unwrap();
        assert!(recover_layout(&paths, Some(&old_files), &new_files).is_err());
        assert_eq!(collect_files(&paths.live).unwrap(), new_files);
        assert_eq!(
            fs::read(paths.previous.join("fixture")).unwrap(),
            b"changed original"
        );
        assert!(!paths.stage.exists());
    }

    #[test]
    fn interrupted_restore_of_a_missing_instance_preserves_true_absence() {
        let root = fixture_folder("restore-absence");
        let paths = RestorePaths::new(&root.path().join("live"), Uuid::new_v4()).unwrap();
        let selected = place(&paths.live, b"just published");
        recover_layout(&paths, None, &selected).unwrap();
        recover_layout(&paths, None, &selected).unwrap();
        assert!(!paths.live.exists());
        assert_eq!(collect_files(&paths.stage).unwrap(), selected);
        fs::create_dir(&paths.live).unwrap();
        assert!(recover_layout(&paths, None, &selected).is_err());
        assert!(paths.live.is_dir());
    }

    #[test]
    fn interrupted_restore_intent_is_not_overwritten_and_keeps_recovery_paths() {
        let root = fixture_folder("restore-marker");
        let live = root.path().join("live");
        let token = Uuid::new_v4();
        let paths = RestorePaths::new(&live, token).unwrap();
        let original = place(&paths.previous, b"prior");
        let selected = place(&paths.stage, b"selected");
        let before = backup_manifest("test", &live, original);
        let after = backup_manifest("test", &live, selected);
        let first = RestoreIntent {
            token,
            kind: RestoreKind::Backup,
            before: before.instance.clone(),
            after: after.instance.clone(),
            original: Some(identify_archive(Uuid::new_v4(), &before).unwrap()),
            selected: identify_archive(Uuid::new_v4(), &after).unwrap(),
        };
        write_intent(root.path(), &first).unwrap();
        let reopened = read_intent(root.path()).unwrap().unwrap();
        let second = RestoreIntent {
            token: Uuid::new_v4(),
            ..reopened
        };
        assert!(write_intent(root.path(), &second).is_err());
        let reopened = read_intent(root.path()).unwrap().unwrap();
        assert_eq!(reopened.token, token);
        let paths = intent_paths(&reopened, &first.before, &live).unwrap();
        let error = paths.locations(&reopened).error(
            "backup.restoreRecoveryRequired",
            "detail goes to diagnostics",
        );
        assert_eq!(
            error.params["currentDirectory"],
            live.to_string_lossy().into_owned()
        );
        assert_eq!(
            error.params["previousDirectory"],
            paths.previous.to_string_lossy().into_owned()
        );
        assert_eq!(
            error.params["restoredDirectory"],
            paths.stage.to_string_lossy().into_owned()
        );
        assert_eq!(
            error.params["previousBackupId"],
            first.original.unwrap().id.to_string()
        );
    }

    #[test]
    fn follow_c39_backup_keeps_its_custom_icon_through_replacement_and_restore() {
        let root = fixture_folder("restore-custom-icon");
        let live = root.path().join("game/instances/test");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        let original = backup_manifest("test", &live, place(&live, b"data")).instance;
        let state = fixture_state(root.path(), &original);
        let image = root.path().join("source.png");
        fs::write(&image, b"old icon").unwrap();
        blocking(&runtime(), move || {
            let first = save_instance_changes(&state, &original, vec![], Some(image.clone())).unwrap();
            let backup = backup_inner(&state, &first).unwrap();
            fs::write(&image, b"new icon").unwrap();
            save_instance_changes(&state, &first, vec![], Some(image)).unwrap();
            restore_inner(&state, &first.id, &backup.id).unwrap();
            let restored = current(&state, &first.id);
            assert_eq!(fs::read(restored.icon_path.unwrap()).unwrap(), b"old icon");
        });
    }

    #[test]
    fn follow_c39_only_the_last_backup_releases_an_unused_icon() {
        let (holder, state, instance) = loader_switch_fixture("backup-icon");
        let image = holder.path().join("source.png");
        fs::write(&image, b"icon").unwrap();
        blocking(&runtime(), move || {
            let first = save_instance_changes(&state, &instance, vec![], Some(image)).unwrap();
            let one = backup_inner(&state, &first).unwrap();
            played(&holder, 1);
            let two = loader_switch_backup(&state, &first, &|_| None).unwrap();
            save_instance_changes(&state, &first, vec![("iconPath".into(), Value::Null)], None).unwrap();
            let icon = Path::new(first.icon_path.as_ref().unwrap());
            discard_backup(&state, &one).unwrap();
            assert!(icon.is_file());
            discard_backup(&state, &two).unwrap();
            assert!(!icon.exists());
        });
    }

    #[test]
    fn full_restore_has_previous_backup_and_original_directory() {
        let root = fixture_folder("verified-restore");
        let live = root.path().join("game").join("instances").join("test");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        let before = place(&live, b"prior bytes");
        let before = backup_manifest("test", &live, before);
        let state = fixture_state(root.path(), &before.instance);
        fs::write(live.join("fixture"), b"remaining current bytes").unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let (result, state) = runtime.block_on(async {
            tokio::task::spawn_blocking(move || {
                let backup = backup_inner(&state, &before.instance).unwrap();
                fs::write(live.join("fixture"), b"user edits after backup").unwrap();
                let stage = live.join(format!("mods/.launcher-delete-{}", Uuid::new_v4()));
                fs::create_dir_all(stage.join("mods")).unwrap();
                fs::write(stage.join("mods/A.jar"), b"deleted").unwrap();
                fs::write(stage.join("delete-intent.json"), br#"{"files":[{"folder":"mods","name":"A.jar"}]}"#).unwrap();
                fs::write(stage.join("committed"), b"").unwrap();
                let result = restore_inner(&state, &before.instance.id, &backup.id).unwrap();
                assert_eq!(
                    fs::read(live.join("fixture")).unwrap(),
                    b"remaining current bytes"
                );
                (result, state)
            })
            .await
            .unwrap()
        });
        crate::modpacks::cleanup_stale_pack_staging(&state);
        let preserve = PathBuf::from(result.previous_directory.unwrap());
        assert_eq!(crate::parts::file_count(preserve.join("mods")), 0);
        assert_eq!(
            fs::read(preserve.join("fixture")).unwrap(),
            b"user edits after backup"
        );
        assert!(Path::new(&result.previous_backup.unwrap().path).is_file());
        assert!(read_intent(&backup_folder(&state, "test").unwrap())
            .unwrap()
            .is_none());
    }

    #[derive(Clone, Copy)]
    enum PublishFailure {
        /// The stage move fails after `before` ran on the live path.
        Stage(fn(&Path)),
        /// Both moves succeed, then the registry update fails.
        Registry,
    }

    /// Restore with injected doubles after a real backup. The archived
    /// registration differs from the live one (its name), so a rollback that
    /// kept the archived registration would be visible.
    fn restore_with_failing_publish(
        prefix: &str,
        failure: PublishFailure,
    ) -> (StagingDirectory, LauncherState, Instance, PathBuf, AppError) {
        let root = fixture_folder(prefix);
        let live = root.path().join("game").join("instances").join("test");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        let before = backup_manifest("test", &live, place(&live, b"selected backup bytes"));
        let scratch = live.join(".launcher-temp/run-0f5d2f8e-5d0c-4b8e-9d55-0d1c5a3f4e21");
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("launcher.args"), b"runtime only").unwrap();
        let registered = before.instance.clone();
        let mut archived = before.instance.clone();
        archived.name = "archived title".into();
        let state = fixture_state(root.path(), &registered);
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let (state, error) = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let backup = backup_inner(&state, &archived).unwrap();
                fs::write(live.join("fixture"), b"current bytes").unwrap();
                let error = restore_inner_using(
                    &state,
                    "test",
                    &backup.id,
                    |from, to| match failure {
                        PublishFailure::Stage(before) if to.ends_with("test") => {
                            before(to);
                            Err(std::io::Error::other("injected publish failure"))
                        }
                        _ => fs::rename(from, to),
                    },
                    |state, current, after| match failure {
                        PublishFailure::Registry => Err("injected registry failure".into()),
                        PublishFailure::Stage(_) => replace_registered_instance(state, current, after),
                    },
                )
                .err()
                .expect("the injected publish failure is reported");
                (state, error)
            })
            .await
            .unwrap()
        });
        let live = root.path().join("game/instances/test");
        (root, state, registered, live, error)
    }

    fn assert_rolled_back(state: &LauncherState, registered: &Instance, live: &Path, error: &AppError) {
        assert_eq!(error.code, "backup.restoreRolledBack");
        assert_eq!(error.params.get("kind"), Some(&serde_json::json!("backup")));
        assert_eq!(fs::read(live.join("fixture")).unwrap(), b"current bytes");
        assert_eq!(
            fs::read(live.join(".launcher-temp/run-0f5d2f8e-5d0c-4b8e-9d55-0d1c5a3f4e21/launcher.args")).unwrap(),
            b"runtime only"
        );
        let stage = PathBuf::from(error.params["restoredDirectory"].as_str().unwrap());
        assert_eq!(fs::read(stage.join("fixture")).unwrap(), b"selected backup bytes");
        assert!(read_intent(&backup_folder(state, "test").unwrap()).unwrap().is_none());
        let now = state.snapshot().unwrap().instances[0].clone();
        assert!(same_instance(&now, registered).unwrap(), "the live registration is kept");
        assert_eq!(now.name, registered.name);
    }

    #[test]
    fn f1_publish_failure_rolls_back_with_real_journal_and_runtime_scratch() {
        let (_root, state, registered, live, error) =
            restore_with_failing_publish("f1-rollback", PublishFailure::Stage(|_| {}));
        assert_rolled_back(&state, &registered, &live, &error);
    }

    #[test]
    fn f1_registry_failure_after_both_moves_rolls_back() {
        let (_root, state, registered, live, error) =
            restore_with_failing_publish("f1-registry", PublishFailure::Registry);
        assert_rolled_back(&state, &registered, &live, &error);
    }

    #[test]
    fn f1_incomplete_rollback_is_recovered_from_the_journal_later() {
        // The double leaves an unrelated empty directory at the live name, so
        // the automatic rollback must refuse and keep the intent.
        let (_root, state, instance, live, error) = restore_with_failing_publish(
            "f1-recovery",
            PublishFailure::Stage(|live| fs::create_dir(live).unwrap()),
        );
        assert_eq!(error.code, "backup.restoreRecoveryRequired");
        let folder = backup_folder(&state, "test").unwrap();
        let intent = read_intent(&folder).unwrap().expect("the intent is kept for recovery");
        fs::remove_dir(&live).unwrap();
        let paths = intent_paths(&intent, &instance, &live).unwrap();
        recover_with_state(&state, &folder, &intent, &paths, Some(&instance)).unwrap();
        assert_eq!(fs::read(live.join("fixture")).unwrap(), b"current bytes");
        assert!(live.join(".launcher-temp").is_dir());
        assert!(read_intent(&folder).unwrap().is_none());
    }

    fn preserved_files(stage: &Path) -> Vec<FileRecord> {
        let mut files = collect_files(stage).unwrap();
        let marker = files.iter().position(|file| file.relative == crate::modpacks::KEPT_STAGE_MARKER).unwrap();
        assert_eq!(files.remove(marker).size, 0);
        files
    }

    #[test]
    fn explicit_recovery_after_published_restore_recovers_registration_and_preserves_selected_copy()
    {
        let root = fixture_folder("explicit-recovery");
        let live = root.path().join("game").join("instances").join("test");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        let token = Uuid::new_v4();
        let paths = RestorePaths::new(&live, token).unwrap();
        let before = backup_manifest("test", &live, place(&paths.previous, b"original files"));
        let mut after = backup_manifest(
            "test",
            &live,
            place(&paths.live, b"selected restored files"),
        );
        after.instance.name = "selected archive title".into();
        let state = fixture_state(root.path(), &after.instance);
        let folder = backup_folder(&state, "test").unwrap();
        fs::create_dir_all(&folder).unwrap();
        let original = Uuid::new_v4();
        let selected = Uuid::new_v4();
        write_backup_manifest(&folder, original, &before);
        write_backup_manifest(&folder, selected, &after);
        let intent = RestoreIntent {
            token,
            kind: RestoreKind::Backup,
            before: before.instance.clone(),
            after: after.instance.clone(),
            original: Some(identify_archive(original, &before).unwrap()),
            selected: identify_archive(selected, &after).unwrap(),
        };
        write_intent(&folder, &intent).unwrap();
        let read_only_history = backup_history(&folder, "test").unwrap();
        assert_eq!(read_only_history.backups.len(), 2);
        assert_eq!(collect_files(&paths.live).unwrap(), after.files);
        let intent = read_intent(&folder).unwrap().unwrap();
        let result = recover_with_state(&state, &folder, &intent, &paths, Some(&after.instance)).unwrap();
        assert!(same_instance(&result.instance, &before.instance).unwrap());
        assert!(same_instance(&state.snapshot().unwrap().instances[0], &before.instance).unwrap());
        assert_eq!(result.previous_backup.unwrap().id, original.to_string());
        assert_eq!(result.preserved_directory.as_deref(), paths.stage.to_str());
        assert_eq!(collect_files(&paths.live).unwrap(), before.files);
        assert_eq!(preserved_files(&paths.stage), after.files);
        assert!(read_intent(&folder).unwrap().is_none());
    }

    fn c10_setup(prefix: &str) -> (StagingDirectory, PathBuf, Instance, LauncherState) {
        let fixture = fixture_folder(prefix);
        let live = fixture
            .path()
            .join("game")
            .join("instances")
            .join("test");
        fs::create_dir_all(live.join("config")).unwrap();
        fs::create_dir_all(live.join("mods")).unwrap();
        fs::write(live.join("config/old.txt"), b"old config").unwrap();
        fs::write(live.join("mods/a.jar"), b"old jar").unwrap();
        let registered =
            backup_manifest("test", &live, collect_files(&live).unwrap()).instance;
        let state = fixture_state(fixture.path(), &registered);
        (fixture, live, registered, state)
    }

    #[test]
    fn a_hidden_instance_with_an_unfinished_restore_can_be_shown_again() {
        let (_fixture, _live, registered, state) = c10_setup("hidden-restore");
        state.update(|data| {
            data.instances[0].kind = "version".into();
            data.instances[0].hidden = true;
            Ok(())
        }).unwrap();
        let folder = backup_folder(&state, &registered.id).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(RESTORE_INTENT), b"unfinished").unwrap();
        assert!(require_no_pending_restore(&state, &registered.id).is_err());
        assert!(!restore_instance_inner(&state, &registered.id).unwrap().hidden);
    }

    #[test]
    fn c07_a_parked_restore_keeps_its_version_folder_reserved() {
        check_parked_name("Pack", "Pack");
    }

    #[cfg(windows)]
    #[test]
    fn follow_c07_parked_unicode_alias_is_reserved() {
        check_parked_name("Äther", "äther");
    }

    fn check_parked_name(name: &str, candidate: &str) {
        let root = fixture_folder("c07-reserved");
        let game = root.path().join("game");
        let live = game.join("versions").join(name);
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        let token = Uuid::new_v4();
        let paths = RestorePaths::new(&live, token).unwrap();
        fs::create_dir_all(paths.previous.parent().unwrap()).unwrap();
        // The restore stopped after parking versions/Pack: the live path is vacant.
        let before = backup_manifest("test", &live, place(&paths.previous, b"parked files"));
        let mut registered = before.instance.clone();
        registered.kind = "version".into();
        registered.version_id = name.into();
        registered.game_folder = game.to_string_lossy().into_owned();
        let state = fixture_state(root.path(), &registered);
        let folder = backup_folder(&state, "test").unwrap();
        fs::create_dir_all(&folder).unwrap();
        let intent = RestoreIntent {
            token,
            kind: RestoreKind::Backup,
            before: registered.clone(),
            after: registered.clone(),
            original: Some(identify_archive(Uuid::new_v4(), &before).unwrap()),
            selected: identify_archive(Uuid::new_v4(), &before).unwrap(),
        };
        write_intent(&folder, &intent).unwrap();
        assert!(!live.exists());
        assert_eq!(
            require_version_available(&state, &game, candidate).unwrap_err(),
            crate::errors::RESTORE_PENDING,
            "a new instance must not take the parked instance's path"
        );
        require_version_available(&state, &game, "Other").unwrap();

        // Both resource providers suggest a free name and validate the submitted one.
        let version = crate::resource_targets::VersionLite {
            dependencies: Vec::new(),
            id: "mod".into(), game_versions: vec!["1.21.1".into()], loaders: vec!["fabric".into()],
            version_type: "release".into(), date_published: String::new(),
        };
        let plan = crate::resource_targets::build_plan(
            "project", candidate, "mod", crate::resources::ResourceKind::Mod, &[], &[version],
            &[("1.21.1".into(), "release".into())],
        );
        let suggestion = crate::resources::with_free_folder_name(&state, plan).suggestion.unwrap();
        let check = |name| crate::resources::resource_create_folder(&state, name, "1.21.1").map_err(|error| error.code);
        assert_eq!(check(candidate).unwrap_err(), "instance.restorePending");
        assert_eq!(suggestion.name, format!("{candidate}-2"));
        assert_eq!(check(&suggestion.name).unwrap(), suggestion.name);

        // An intent nobody can read still reserves its registered instance.
        fs::write(folder.join(RESTORE_INTENT), b"unfinished").unwrap();
        assert!(require_version_available(&state, &game, candidate).is_err());
        require_version_available(&state, &game, "Other").unwrap();
    }

    fn c10_change_stage(stage: &Path) -> Vec<FileRecord> {
        fs::write(stage.join("mods/a.jar"), b"changed jar").unwrap();
        fs::write(stage.join("mods/new.jar"), b"added mod").unwrap();
        fs::remove_file(stage.join("config/old.txt")).unwrap();
        collect_files(stage).unwrap()
    }

    /// The durable part of `commit_pack_update_using`: a changed stage, its
    /// file list, and the pack-update intent, with the stage preserved.
    fn c10_prepare_intent(
        state: &LauncherState,
        current: &Instance,
    ) -> (PackStage, RestoreIntent) {
        let mut after = current.clone();
        after.name = "pending pack update".into();
        c10_prepare_intent_with(state, current, after)
    }

    fn c10_prepare_intent_with(
        state: &LauncherState,
        current: &Instance,
        after: Instance,
    ) -> (PackStage, RestoreIntent) {
        let mut stage = stage_pack_update(state, current).unwrap();
        let expected = c10_change_stage(stage.path());
        let folder = stage.folder.clone();
        let manifest_sha256 = write_pack_manifest(&folder, stage.token, &expected).unwrap();
        let intent = RestoreIntent {
            token: stage.token,
            kind: RestoreKind::PackUpdate,
            before: current.clone(),
            after,
            original: Some(RestoreIdentity {
                id: stage.original.id,
                manifest_sha256: stage.original.manifest_sha256.clone(),
            }),
            selected: RestoreIdentity {
                id: stage.token,
                manifest_sha256,
            },
        };
        stage.staging.save_intent(state, &folder, &intent, &expected).unwrap();
        (stage, intent)
    }

    fn c10_pack_manifests(folder: &Path) -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with("pack-update-"))
            .collect()
    }

    #[test]
    fn startup_distinguishes_locked_clones_and_external_restores_from_user_directories() {
        let fixture = fixture_folder("managed-stages");
        let live = fixture.path().join("custom/registered");
        fs::create_dir_all(&live).unwrap();
        let registered = backup_manifest("registered", &live, vec![]).instance;
        let state = fixture_state(fixture.path(), &registered);
        let instances = instance_root(&state).unwrap();
        let clone_path = || instances.join(format!(".clone-{}", Uuid::new_v4()));
        let external = || RestorePaths::new(&live, Uuid::new_v4()).unwrap().stage;
        let mut clone = StagingDirectory::create_locked(clone_path()).unwrap();
        let mut restore = StagingDirectory::create_locked(external()).unwrap();
        let abandoned = [clone.path().to_owned(), restore.path().to_owned()];
        let preserved = [clone_path(), external()];
        for dir in &preserved {
            fs::create_dir(dir).unwrap();
            make_directory_old(dir);
        }
        let mut complete = StagingDirectory::create_locked(clone_path()).unwrap();
        fs::write(complete.path().join(crate::modpacks::KEPT_STAGE_MARKER), b"").unwrap();
        let kept = complete.path().to_owned();
        complete.preserve();
        drop(complete);
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(abandoned.iter().all(|dir| dir.is_dir()));
        clone.preserve();
        restore.preserve();
        drop((clone, restore));
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(abandoned.iter().all(|dir| !dir.exists()));
        assert!(preserved.iter().all(|dir| dir.is_dir()));
        assert!(kept.is_dir());
    }

    #[test]
    fn recovery_copy_survives_startup_after_the_intent_is_cleared() {
        let (_fixture, _, registered, state) = c10_setup("kept-stage");
        blocking(&runtime(), move || {
            let (stage, _) = c10_prepare_intent(&state, &registered);
            drop(stage);
            let result = recover_restore_inner(&state, &registered.id).unwrap();
            let kept = PathBuf::from(result.preserved_directory.unwrap());
            fs::write(kept.join("extra"), b"user file").unwrap();
            make_directory_old(&kept);
            crate::modpacks::cleanup_stale_pack_staging(&state);
            assert!(kept.join("mods/new.jar").is_file());
            assert_eq!(fs::read(kept.join("extra")).unwrap(), b"user file");
        });
    }

    #[test]
    fn recovery_copy_stays_pending_when_marking_fails() {
        let (_fixture, _, registered, state) = c10_setup("kept-stage-failure");
        blocking(&runtime(), move || {
            let (stage, _) = c10_prepare_intent(&state, &registered);
            let path = stage.path().to_owned();
            let marker = path.join(crate::modpacks::KEPT_STAGE_MARKER);
            fs::create_dir(&marker).unwrap();
            drop(stage);
            assert!(recover_restore_inner(&state, &registered.id).is_err());
            assert!(read_intent(&backup_folder(&state, &registered.id).unwrap()).unwrap().is_some());
            fs::remove_dir(marker).unwrap();
            crate::modpacks::cleanup_stale_pack_staging(&state);
            assert!(path.join("mods/new.jar").is_file());
            recover_restore_inner(&state, &registered.id).unwrap();
        });
    }

    #[test]
    fn startup_recovers_uncommitted_restore_stages_but_never_intent_copies() {
        let (fixture, live, registered, state) = c10_setup("restore-stages");
        let other = LauncherState::test_fixture(
            fixture.path().join("observer"),
            state.snapshot().unwrap(),
            crate::storage::test_client(),
        );
        let game = fixture.path().join("game");
        let version = game.join("versions/Pack");
        let paths = RestorePaths::new(&version, Uuid::new_v4()).unwrap();
        let mut unpacking = StagingDirectory::create_locked(paths.stage.clone()).unwrap();
        fs::create_dir(&paths.previous).unwrap();
        let runtime = runtime();
        let (state, managed) = blocking(&runtime, move || {
            let mut stage = stage_pack_update(&state, &registered).unwrap();
            let managed = stage.path().to_owned();
            make_directory_old(&managed);
            crate::modpacks::cleanup_stale_pack_staging(&state);
            assert!(managed.is_dir());
            stage.staging.preserve();
            drop(stage);
            (state, managed)
        });
        assert!(paths.stage.is_dir());
        unpacking.preserve();
        drop(unpacking);
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(!paths.stage.exists() && !managed.exists());
        assert!(paths.previous.is_dir() && live.is_dir());

        let (state, pending, intent) = blocking(&runtime, move || {
            let current = state.snapshot().unwrap().instances[0].clone();
            let (stage, intent) = c10_prepare_intent(&state, &current);
            let pending = stage.path().to_owned();
            drop(stage);
            (state, pending, intent)
        });
        make_directory_old(&pending);
        crate::modpacks::cleanup_stale_pack_staging(&other);
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(pending.join("mods/new.jar").is_file());

        // A legacy owner wrote an intent before per-stage locks existed.
        fs::remove_file(pending.with_extension("lock")).unwrap();
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(pending.join("mods/new.jar").is_file());
        let folder = backup_folder(&state, &intent.before.id).unwrap();
        fs::write(folder.join(RESTORE_INTENT), b"broken").unwrap();
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(pending.is_dir(), "an unreadable intent fails closed");
        clear_intent(&folder).unwrap();
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(!pending.exists());
    }

    fn published_update() -> (StagingDirectory, LauncherState, PackStage, RestoreIntent) {
        let root = fixture_folder("published-update");
        let game = root.path().join("game");
        let live = game.join("versions/Pack");
        fs::create_dir_all(live.join("config")).unwrap();
        fs::create_dir(live.join("mods")).unwrap();
        fs::write(live.join("mods/a.jar"), b"old jar").unwrap();
        fs::create_dir_all(live.join("saves/world")).unwrap();
        fs::write(live.join("saves/world/level.dat"), b"world").unwrap();
        fs::write(live.join("config/old.txt"), b"old config").unwrap();
        fs::write(live.join("Pack.json"), br#"{"id":"Pack"}"#).unwrap();
        let current = build_version_instance("Pack", "Pack", &live, &game.to_string_lossy(), "vanilla", "").unwrap();
        let state = fixture_state(root.path(), &current);
        blocking(&runtime(), move || {
            let (stage, intent) = c10_prepare_intent(&state, &current);
            swap_instance_directory_using(
                &state, &stage.folder, &intent, &stage.paths, &current, &intent.after,
                rename_owned_directory, replace_registered_instance,
            ).unwrap();
            (root, state, stage, intent)
        })
    }

    #[test]
    fn startup_finishes_cleanup_after_the_update_intent_is_gone() {
        let (_root, state, mut stage, _) = published_update();
        let lock = stage.path().with_extension("lock");
        fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
        // A killed process releases the handle without running Drop.
        drop(stage.staging.2.take());
        assert!(stage.paths.previous.is_dir() && lock.is_file());
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&state);
        assert!(!stage.paths.previous.exists());
        assert!(!lock.exists());
        assert_eq!(fs::read(stage.paths.live.join("saves/world/level.dat")).unwrap(), b"world");
        assert!(Path::new(&stage.previous_backup.path).is_file());
    }

    #[test]
    fn startup_cleanup_ignores_what_an_earlier_game_left_in_the_old_copy() {
        let (_root, state, mut stage, _) = published_update();
        fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
        drop(stage.staging.2.take());
        // Launcher scratch is never part of a backup, and every started instance has some.
        for kind in ["run", "natives"] {
            let scratch = stage.paths.previous.join(format!(".launcher-temp/{kind}-{}", Uuid::new_v4()));
            fs::create_dir_all(&scratch).unwrap();
            fs::write(scratch.join("lwjgl.dll"), b"runtime").unwrap();
        }
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&state);
        assert!(!stage.paths.previous.exists());
    }

    #[test]
    fn startup_keeps_the_old_copy_once_the_new_one_was_written() {
        let (_root, state, mut stage, _) = published_update();
        fs::remove_file(pack_manifest_path(&stage.folder, stage.token).unwrap()).unwrap();
        drop(stage.staging.2.take());
        // Same bytes, but written after the swap: only a full hash at every start could
        // tell, and this runs before the window shows the library.
        let world = stage.paths.live.join("saves/world/level.dat");
        fs::write(&world, fs::read(&world).unwrap()).unwrap();
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&state);
        assert!(stage.paths.previous.join("saves/world/level.dat").is_file());
    }

    #[test]
    fn startup_removes_the_lock_if_only_the_lock_remains() {
        let (_root, state, mut stage, _) = published_update();
        let lock = stage.path().with_extension("lock");
        fs::remove_dir_all(&stage.paths.previous).unwrap();
        drop(stage.staging.2.take());
        assert!(lock.is_file());
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&state);
        assert!(!lock.exists());
        assert!(stage.paths.live.join("mods/new.jar").is_file());
    }

    #[test]
    fn startup_keeps_restored_files_until_the_backup_can_replace_them() {
        let (_root, state, paths, intent, before, after) = backup_intent_after_crash("restore-lock", true);
        let folder = backup_folder(&state, &intent.before.id).unwrap();
        let lock = paths.stage.with_extension("lock");
        clear_intent(&folder).unwrap();
        let mut stage = StagingDirectory::create_locked(paths.stage.clone()).unwrap();
        stage.save_intent(&state, &folder, &intent, &after.files).unwrap();
        fs::remove_dir(&paths.stage).unwrap();
        clear_intent(&folder).unwrap();
        drop(stage.2.take());

        // This fixture's ZIP has the right manifest but no file data.
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(lock.is_file() && paths.previous.join("fixture").is_file());
        let archive = folder.join(format!("{}.zip", intent.original.unwrap().id));
        fs::remove_file(&archive).unwrap();
        write_archive_controlled(
            &paths.previous, &archive, &before.files, "launcher-backup.json",
            &serde_json::to_vec(&before).unwrap(), None,
        ).unwrap();
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(!paths.previous.exists() && !lock.exists());
        assert_eq!(collect_files(&paths.live).unwrap(), after.files);
    }

    #[test]
    fn startup_leaves_an_uncertain_swap_alone() {
        let (root, state, mut stage, intent) = published_update();
        let paths = &stage.paths;
        let lock = paths.stage.with_extension("lock");
        let keep = || {
            crate::modpacks::cleanup_stale_pack_staging(&state);
            assert!(lock.is_file());
            assert_eq!(fs::read(paths.previous.join("saves/world/level.dat")).unwrap(), b"world");
        };
        keep();
        drop(stage.staging.2.take());
        let other = backup_folder(&state, "other").unwrap();
        fs::create_dir_all(&other).unwrap();
        write_intent(&other, &intent).unwrap();
        keep();
        fs::write(other.join(RESTORE_INTENT), b"broken").unwrap();
        keep();
        clear_intent(&other).unwrap();

        let owner = fs::read(&lock).unwrap();
        let mut foreign = owner.clone();
        foreign[0] ^= 1;
        for bytes in [&foreign[..], &stage_profile(&state)[..], b"", b"broken"] {
            fs::write(&lock, bytes).unwrap();
            keep();
        }
        fs::remove_file(&lock).unwrap();
        make_directory_old(&paths.previous);
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(paths.previous.is_dir());
        fs::write(&lock, owner).unwrap();

        let moved = root.path().join("moved");
        fs::rename(&paths.live, &moved).unwrap();
        keep();
        fs::rename(&moved, &paths.live).unwrap();
        let added = paths.live.join("mods/new.jar");
        let written = fs::metadata(&added).unwrap().modified().unwrap();
        fs::remove_file(&added).unwrap();
        keep();
        fs::write(&added, b"added mod").unwrap();
        // The same file as at the swap, not one written since.
        fs::File::options().write(true).open(&added).unwrap().set_modified(written).unwrap();
        let late = paths.previous.join("saves/late");
        fs::write(&late, b"only copy").unwrap();
        keep();
        fs::remove_file(late).unwrap();
        let marker = paths.previous.join(crate::modpacks::KEPT_STAGE_MARKER);
        fs::write(&marker, b"").unwrap();
        keep();
        fs::remove_file(marker).unwrap();
        fs::create_dir(&paths.stage).unwrap();
        keep();
        let stamp = fs::read(&lock).unwrap();
        fs::write(&lock, stage_profile(&state)).unwrap();
        keep();
        fs::write(&lock, stamp).unwrap();
        assert!(paths.stage.is_dir());
        fs::remove_dir(&paths.stage).unwrap();

        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(!paths.previous.exists() && !lock.exists());
    }

    #[test]
    fn startup_does_not_follow_links_or_guess_restore_names() {
        let (root, state, mut stage, _) = published_update();
        drop(stage.staging.2.take());
        let paths = &stage.paths;
        let lock = paths.stage.with_extension("lock");
        let moved = root.path().join("moved");
        fs::rename(&paths.previous, &moved).unwrap();
        #[cfg(windows)]
        junction(&paths.previous, &moved);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&moved, &paths.previous).unwrap();
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert!(paths.previous.is_dir() && lock.is_file());
        assert!(moved.join("saves/world/level.dat").is_file());

        for token in ["mine".to_owned(), stage.token.simple().to_string(), Uuid::new_v4().to_string()] {
            let parent = lock.parent().unwrap();
            let fake = parent.join(format!(".restore-{token}.lock"));
            let previous = parent.join(format!(".before-restore-{token}"));
            fs::copy(&lock, &fake).unwrap();
            fs::create_dir(&previous).unwrap();
            crate::modpacks::cleanup_stale_pack_staging(&state);
            assert!(fake.is_file() && previous.is_dir());
        }
    }

    #[test]
    fn c10_a_pack_update_swaps_in_the_changed_copy_and_keeps_only_the_backup() {
        let (_fixture, live, registered, state) = c10_setup("c10-swap");
        let original = collect_files(&live).unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .build()
            .unwrap();
        let (state, after, expected) = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&state, &registered).unwrap();
                let expected = c10_change_stage(stage.path());
                let mut after = registered.clone();
                after.name = "updated pack title".into();
                let done =
                    commit_pack_update(&state, stage, &registered, &after, &expected).unwrap();
                assert!(same_instance(&done.instance, &after).unwrap());
                (state, after, expected)
            })
            .await
            .unwrap()
        });
        assert_eq!(collect_files(&live).unwrap(), expected, "live inventory");
        assert!(
            same_instance(&state.snapshot().unwrap().instances[0], &after).unwrap(),
            "the updated registration is live"
        );
        let folder = backup_folder(&state, "test").unwrap();
        assert!(read_intent(&folder).unwrap().is_none(), "no intent");
        assert!(c10_pack_manifests(&folder).is_empty(), "no pack manifest");
        let mut archives = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("zip"))
            .collect::<Vec<_>>();
        archives.sort();
        assert_eq!(archives.len(), 1, "one automatic backup");
        assert_eq!(read_backup(&archives[0]).unwrap().files, original);
        let siblings = fs::read_dir(live.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            !siblings.iter().any(|name| {
                name.starts_with(".restore-") || name.starts_with(".before-restore-")
            }),
            "recovery staging directories are removed: {siblings:?}"
        );
    }

    #[test]
    fn pack_copy_and_backup_keep_user_files_in_launcher_temp() {
        let (_fixture, live, registered, state) = c10_setup("user-temp");
        let scratch = live.join(".launcher-temp");
        let kept = [
            ".launcher-temp/config",
            ".launcher-temp/run-custom/item",
            ".launcher-temp/.stale-custom/item",
            ".launcher-temp/natives-custom/item",
        ];
        for path in kept {
            fs::create_dir_all(live.join(path).parent().unwrap()).unwrap();
            fs::write(live.join(path), b"user data").unwrap();
        }
        for prefix in ["run-", ".stale-", "natives-"] {
            let owned = scratch.join(format!("{prefix}{}", Uuid::new_v4()));
            fs::create_dir(&owned).unwrap();
            fs::write(owned.join("launcher.args"), b"runtime").unwrap();
        }
        blocking(&runtime(), move || {
            let stage = stage_pack_update(&state, &registered).unwrap();
            let archive = read_backup(Path::new(&stage.previous_backup.path)).unwrap();
            for path in kept {
                assert!(archive.files.iter().any(|file| file.relative == path), "{path}");
                assert_eq!(fs::read(stage.path().join(path)).unwrap(), b"user data");
            }
            assert!(!stage.files.iter().any(|file| file.relative.ends_with("launcher.args")));
            assert!(matches_original_inventory(&live, &archive.files).unwrap());
            fs::write(scratch.join("extra"), b"new").unwrap();
            assert!(!matches_original_inventory(&live, &archive.files).unwrap());
            fs::remove_file(scratch.join("extra")).unwrap();
            let expected = c10_change_stage(stage.path());
            let done = commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap();
            for path in kept {
                assert_eq!(fs::read(live.join(path)).unwrap(), b"user data");
                fs::remove_file(live.join(path)).unwrap();
            }
            restore_inner(&state, &registered.id, &done.previous_backup.id).unwrap();
            for path in kept {
                assert_eq!(fs::read(live.join(path)).unwrap(), b"user data");
            }
        });
    }

    #[test]
    fn c10_the_copy_leaves_out_runtime_scratch() {
        let (_fixture, live, registered, state) = c10_setup("c10-scratch");
        let scratch = live
            .join(".launcher-temp")
            .join(format!("run-{}", Uuid::new_v4()));
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("launcher.args"), b"runtime only").unwrap();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .build()
            .unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&state, &registered).unwrap();
                assert!(
                    !stage.path().join(".launcher-temp").exists(),
                    "a top-level scratch directory is not copied"
                );
                let live_inventory =
                    collect_instance_files_controlled(&live, Some(&state)).unwrap();
                assert_eq!(stage.files, live_inventory);
                assert_eq!(stage.files.len(), 2);
                assert_eq!(collect_files(stage.path()).unwrap(), stage.files);
            })
            .await
            .unwrap()
        });
    }

    #[derive(Clone, Copy, Debug)]
    enum PackFailure {
        ParkLive,
        PublishStage,
        Registry,
    }

    #[test]
    fn c10_a_failure_at_each_step_of_the_swap_rolls_back_to_the_old_instance() {
        let cases = [
            (PackFailure::ParkLive, "park"),
            (PackFailure::PublishStage, "publish"),
            (PackFailure::Registry, "registry"),
        ];
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .build()
            .unwrap();
        for (failure, label) in cases {
            let (_fixture, live, registered, state) =
                c10_setup(&format!("c10-failure-{label}"));
            let original = collect_files(&live).unwrap();
            let expected_registration = registered.clone();
            runtime.block_on(async move {
                tokio::task::spawn_blocking(move || {
                    let stage = stage_pack_update(&state, &registered).unwrap();
                    let stage_path = stage.path().to_owned();
                    let expected = c10_change_stage(&stage_path);
                    let mut after = registered.clone();
                    after.name = "failed pack update".into();
                    let error = match commit_pack_update_using(
                        &state,
                        stage,
                        &registered,
                        &after,
                        &expected,
                        |from, to| match failure {
                            PackFailure::ParkLive if from == live.as_path() => {
                                Err(std::io::Error::other("injected park failure"))
                            }
                            PackFailure::PublishStage if from == stage_path.as_path() => {
                                Err(std::io::Error::other("injected publish failure"))
                            }
                            _ => fs::rename(from, to),
                        },
                        |state, current, after| match failure {
                            PackFailure::Registry => Err("injected registry failure".into()),
                            _ => replace_registered_instance(state, current, after),
                        },
                    ) {
                        Ok(_) => panic!("the injected swap failure is reported"),
                        Err(error) => error,
                    };
                    assert_eq!(error.code, "backup.restoreRolledBack", "{label}: {error:?}");
                    assert_eq!(error.params.get("kind"), Some(&serde_json::json!("packUpdate")), "{label}: the record is a pack update");
                    assert_eq!(
                        collect_files(&live).unwrap(),
                        original,
                        "{label}: the original live files are restored"
                    );
                    assert!(
                        same_instance(
                            &state.snapshot().unwrap().instances[0],
                            &expected_registration
                        )
                        .unwrap(),
                        "{label}: the original registration is kept"
                    );
                    let folder = backup_folder(&state, "test").unwrap();
                    assert!(
                        read_intent(&folder).unwrap().is_none(),
                        "{label}: no intent remains"
                    );
                    assert!(
                        c10_pack_manifests(&folder).is_empty(),
                        "{label}: no manifest remains"
                    );
                    assert_eq!(
                        preserved_files(&stage_path),
                        expected,
                        "{label}: the changed copy is preserved"
                    );
                    // A later recovery entry point sees nothing to resume.
                    assert!(read_intent(&folder).unwrap().is_none());
                })
                .await
                .unwrap()
            });
        }
    }

    #[test]
    fn c10_an_interrupted_pack_update_is_recovered_from_its_intent_twice_safely() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .build()
            .unwrap();
        for layout in ["intentOnly", "liveParked", "stagePublished", "registrySwitched"] {
            let (_fixture, live, registered, state) =
                c10_setup(&format!("c10-interrupted-{layout}"));
            let original = collect_files(&live).unwrap();
            runtime.block_on(async move {
                tokio::task::spawn_blocking(move || {
                    let (stage, intent) = c10_prepare_intent(&state, &registered);
                    let stage_path = stage.path().to_owned();
                    let previous = stage.paths.previous.clone();
                    let folder = stage.folder.clone();
                    match layout {
                        "intentOnly" => {}
                        "liveParked" => fs::rename(&live, &previous).unwrap(),
                        "stagePublished" => {
                            fs::rename(&live, &previous).unwrap();
                            fs::rename(&stage_path, &live).unwrap();
                        }
                        "registrySwitched" => {
                            fs::rename(&live, &previous).unwrap();
                            fs::rename(&stage_path, &live).unwrap();
                            replace_registered_instance(&state, &registered, &intent.after).unwrap();
                        }
                        _ => unreachable!("unknown interrupted layout"),
                    }
                    let manifest = pack_manifest_path(&folder, intent.token).unwrap();
                    let manifest_bytes = fs::read(&manifest).unwrap();
                    let current = instance(&state.snapshot().unwrap(), "test").unwrap();
                    let recovered =
                        recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
                            .unwrap_or_else(|error| panic!("{layout}: {error}"));
                    assert!(same_instance(&recovered.instance, &registered).unwrap());
                    assert!(
                        same_instance(&state.snapshot().unwrap().instances[0], &registered)
                            .unwrap(),
                        "{layout}: the original registration is restored"
                    );
                    assert_eq!(
                        collect_files(&live).unwrap(),
                        original,
                        "{layout}: the original files are live"
                    );
                    assert!(
                        read_intent(&folder).unwrap().is_none(),
                        "{layout}: no intent remains"
                    );
                    assert!(
                        c10_pack_manifests(&folder).is_empty(),
                        "{layout}: no manifest remains"
                    );
                    // Interrupted again before the intent was cleared: a second
                    // recovery from the same intent leaves the same result.
                    write_intent(&folder, &intent).unwrap();
                    fs::write(&manifest, &manifest_bytes).unwrap();
                    let current = instance(&state.snapshot().unwrap(), "test").unwrap();
                    recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
                        .unwrap_or_else(|error| panic!("{layout}, second pass: {error}"));
                    assert_eq!(collect_files(&live).unwrap(), original, "{layout}: a second pass keeps the original");
                    assert!(
                        same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap(),
                        "{layout}: a second pass keeps the original registration"
                    );
                    assert!(read_intent(&folder).unwrap().is_none(), "{layout}: no intent after the second pass");
                    assert!(c10_pack_manifests(&folder).is_empty(), "{layout}: no manifest after the second pass");
                })
                .await
                .unwrap()
            });
        }
    }

    #[test]
    fn c10_a_tampered_file_list_stops_recovery_and_moves_nothing() {
        let (_fixture, live, registered, state) = c10_setup("c10-tampered");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .build()
            .unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let (stage, intent) = c10_prepare_intent(&state, &registered);
                let folder = stage.folder.clone();
                let manifest = pack_manifest_path(&folder, intent.token).unwrap();
                let mut bytes = fs::read(&manifest).unwrap();
                bytes[0] ^= 0x01;
                fs::write(&manifest, bytes).unwrap();
                let live_before = collect_files(&live).unwrap();
                let stage_before = collect_files(stage.path()).unwrap();
                let current = instance(&state.snapshot().unwrap(), "test").unwrap();
                let error = match recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
                {
                    Ok(_) => panic!("a changed file list must stop recovery"),
                    Err(error) => error,
                };
                assert!(error.contains("更新文件清单已改变"), "{error}");
                assert_eq!(collect_files(&live).unwrap(), live_before);
                assert_eq!(collect_files(stage.path()).unwrap(), stage_before);
                assert!(
                    same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap()
                );
                assert!(
                    read_intent(&folder).unwrap().is_some(),
                    "the intent is kept for a later retry"
                );
            })
            .await
            .unwrap()
        });
    }

    #[test]
    fn c10_an_intent_written_before_pack_updates_reads_as_a_backup_restore() {
        let folder = fixture_folder("c10-legacy-intent");
        let live = folder.path().join("game/instances/test");
        let manifest = backup_manifest("test", &live, vec![]);
        let intent = RestoreIntent {
            token: Uuid::new_v4(),
            kind: RestoreKind::PackUpdate,
            before: manifest.instance.clone(),
            after: manifest.instance.clone(),
            original: Some(RestoreIdentity {
                id: Uuid::new_v4(),
                manifest_sha256: "original backup".into(),
            }),
            selected: RestoreIdentity {
                id: Uuid::new_v4(),
                manifest_sha256: "selected backup".into(),
            },
        };
        let mut value = serde_json::to_value(&intent).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("kind")
            .expect("the kind was serialized");
        fs::write(
            folder.path().join(RESTORE_INTENT),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();
        let read = read_intent(folder.path()).unwrap().unwrap();
        assert_eq!(read.kind, RestoreKind::Backup);
        assert_eq!(read.token, intent.token);
    }

    #[test]
    fn c10_a_copy_that_differs_from_the_plan_is_not_committed() {
        let (_fixture, live, registered, state) = c10_setup("c10-mismatch");
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .build()
            .unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let original = collect_files(&live).unwrap();
                let stage = stage_pack_update(&state, &registered).unwrap();
                let expected = c10_change_stage(stage.path());
                let incomplete = expected[..expected.len() - 1].to_vec();
                let mut after = registered.clone();
                after.name = "unplanned update".into();
                let error =
                    match commit_pack_update(&state, stage, &registered, &after, &incomplete) {
                        Ok(_) => panic!("a copy that differs from the plan is refused"),
                        Err(error) => error,
                    };
                assert!(
                    error
                        .detail
                        .as_deref()
                        .is_some_and(|detail| detail.contains("更新副本与计划不一致")),
                    "{error:?}"
                );
                assert_eq!(collect_files(&live).unwrap(), original);
                assert!(
                    same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap()
                );
                let folder = backup_folder(&state, "test").unwrap();
                assert!(read_intent(&folder).unwrap().is_none());
                assert!(c10_pack_manifests(&folder).is_empty());
            })
            .await
            .unwrap()
        });
    }

    #[test]
    fn c10_a_change_made_during_the_swap_keeps_the_old_directory() {
        let (_fixture, live, registered, state) = c10_setup("c10-late");
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let (done, expected) = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&state, &registered).unwrap();
                let expected = c10_change_stage(stage.path());
                let parked = live.clone();
                let done = commit_pack_update_using(
                    &state,
                    stage,
                    &registered,
                    &registered,
                    &expected,
                    |from, to| {
                        // Written by something else after the last check.
                        if from == parked.as_path() {
                            fs::write(parked.join("config/late.txt"), b"written during the update")?;
                        }
                        fs::rename(from, to)
                    },
                    replace_registered_instance,
                )
                .unwrap();
                (done, expected)
            })
            .await
            .unwrap()
        });
        let kept = PathBuf::from(done.previous_directory.expect("the old directory is kept"));
        assert_eq!(fs::read(kept.join("config/late.txt")).unwrap(), b"written during the update");
        assert_eq!(collect_files(&_fixture.path().join("game/instances/test")).unwrap(), expected);
    }

    #[test]
    fn c10_a_change_made_before_the_swap_stops_the_update() {
        let (_fixture, live, registered, state) = c10_setup("c10-before-swap");
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&state, &registered).unwrap();
                let stage_path = stage.path().to_owned();
                let expected = c10_change_stage(&stage_path);
                // Written by something else while the update ran.
                fs::write(live.join("config/late.txt"), b"written during the update").unwrap();
                let changed = collect_files(&live).unwrap();
                let mut after = registered.clone();
                after.name = "refused pack update".into();
                let error = match commit_pack_update(&state, stage, &registered, &after, &expected) {
                    Ok(_) => panic!("a live directory that changed is not swapped"),
                    Err(error) => error,
                };
                assert_eq!(error.code, "modpack.planChanged", "{error:?}");
                assert_eq!(collect_files(&live).unwrap(), changed, "the live directory is as the user left it");
                assert!(same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap());
                let folder = backup_folder(&state, "test").unwrap();
                assert!(read_intent(&folder).unwrap().is_none(), "no intent");
                assert!(c10_pack_manifests(&folder).is_empty(), "no file list");
                assert!(!stage_path.exists(), "the copy is removed");
            })
            .await
            .unwrap()
        });
    }

    #[test]
    fn c10_a_change_made_during_the_backup_stops_the_update() {
        let (_fixture, live, registered, state) = c10_setup("c10-during-backup");
        let changed = live.clone();
        crate::modpacks::pack_update::hook(&live, "backup", move || {
            fs::write(changed.join("config/old.txt"), b"edited while the backup was written").unwrap();
        });
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let error = match stage_pack_update(&state, &registered) {
                    Ok(_) => panic!("a copy that differs from the backup is not made"),
                    Err(error) => error,
                };
                assert_eq!(error.code, "modpack.planChanged", "{error:?}");
                assert_eq!(fs::read(live.join("config/old.txt")).unwrap(), b"edited while the backup was written");
                let siblings: Vec<_> = fs::read_dir(live.parent().unwrap())
                    .unwrap()
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                assert_eq!(siblings, ["test"], "no copy is left");
            })
            .await
            .unwrap()
        });
    }

    #[test]
    fn c10_a_name_written_in_another_case_inside_an_existing_folder_is_committed() {
        let (_fixture, live, registered, state) = c10_setup("c10-case");
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let expected = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&state, &registered).unwrap();
                // The new version spells the folder `Config`; the copy's folder is `config`.
                fs::write(stage.path().join("Config/new.toml"), b"new setting").unwrap();
                let mut expected = stage.files.clone();
                expected.push(FileRecord {
                    relative: "Config/new.toml".into(),
                    size: b"new setting".len() as u64,
                    sha256: format!("{:x}", Sha256::digest(b"new setting")),
                });
                expected.sort_by(|a, b| a.relative.cmp(&b.relative));
                commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap();
                expected
            })
            .await
            .unwrap()
        });
        assert_eq!(fs::read(live.join("config/new.toml")).unwrap(), b"new setting");
        assert_eq!(collect_files(&live).unwrap().len(), expected.len());
    }

    #[test]
    fn c10_a_file_list_left_by_an_earlier_update_is_cleared() {
        let (_fixture, _live, registered, state) = c10_setup("c10-sweep");
        let folder = backup_folder(&state, "test").unwrap();
        fs::create_dir_all(&folder).unwrap();
        let stale = folder.join(format!("pack-update-{}.json", Uuid::new_v4()));
        let partial = folder.join(format!(".pack-update-{}.part", Uuid::new_v4()));
        let other = folder.join("pack-update-notes.json");
        for path in [&stale, &partial, &other] {
            fs::write(path, b"[]").unwrap();
        }
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let done = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&state, &registered).unwrap();
                let expected = collect_files(stage.path()).unwrap();
                commit_pack_update(&state, stage, &registered, &registered, &expected).unwrap()
            })
            .await
            .unwrap()
        });
        assert!(done.previous_directory.is_none(), "an unchanged old directory is removed");
        assert!(!stale.exists() && !partial.exists(), "the leftovers of an earlier update are gone");
        assert!(other.exists(), "a file that is not one of them stays");
    }

    #[test]
    fn a_file_that_goes_while_its_folder_is_listed_is_not_part_of_it() {
        let (_fixture, live, _, _) = c10_setup("listed-away");
        let before = collect_files(&live).unwrap();
        // An antivirus program drops a copy beside a changed file and takes it away again.
        let copy = live.join("mods/A.JAR.tmp");
        fs::write(&copy, b"copy").unwrap();
        let gone = copy.clone();
        crate::modpacks::pack_update::hook(&copy, "entry", move || fs::remove_file(gone).unwrap());
        let listed = collect_files(&live).unwrap();
        assert!(!copy.exists(), "the copy went during the listing");
        assert_eq!(listed, before);
    }

    #[test]
    fn c10_an_old_folder_the_process_could_not_finish_removing_goes_at_the_next_start() {
        let (_fixture, live, registered, state) = c10_setup("c10-cleanup");
        let state = std::sync::Arc::new(state);
        let others = {
            let parent = live.parent().unwrap().to_owned();
            move || {
                fs::read_dir(&parent)
                    .unwrap()
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    .filter(|name| name != "test")
                    .collect::<Vec<_>>()
            }
        };
        // The update is complete and its record is gone; only the old folder is left to remove.
        crate::modpacks::pack_update::hook(&live, "cleanup", || panic!("the process ends here"));
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        let updating = state.clone();
        let ended = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || {
                let stage = stage_pack_update(&updating, &registered).unwrap();
                let expected = c10_change_stage(stage.path());
                commit_pack_update(&updating, stage, &registered, &registered, &expected).map(|_| ())
            })
            .await
        });
        assert!(ended.is_err(), "the update was cut off while it cleaned up");
        require_no_pending_restore(&state, "test").unwrap();
        assert!(!others().is_empty(), "the old folder is still there");
        crate::modpacks::cleanup_stale_pack_staging(&state);
        assert_eq!(others(), Vec::<String>::new());
        assert_eq!(fs::read(live.join("mods/a.jar")).unwrap(), b"changed jar");
    }

    /// A change written to the registration after the crash and before the
    /// recovery: a rename and a launch time, plus play time when given.
    fn edit_after_crash(state: &LauncherState, played: u64) {
        state
            .update(|data| {
                let value = &mut data.instances[0];
                value.name = "renamed after the crash".into();
                value.last_played = Some("2026-11-22T08:00:00Z".into());
                value.total_play_time += played;
                Ok(())
            })
            .unwrap();
    }

    fn version_of(value: &Instance) -> [&str; 3] {
        [&value.version_id, &value.loader, &value.loader_version]
    }

    /// A restore of an archive from another version, interrupted after the
    /// archive's files were published. `switched` says whether the archived
    /// registration was written before the crash.
    fn backup_intent_after_crash(
        prefix: &str,
        switched: bool,
    ) -> (StagingDirectory, LauncherState, RestorePaths, RestoreIntent, BackupManifest, BackupManifest) {
        let root = fixture_folder(prefix);
        let live = root.path().join("game").join("instances").join("test");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        let token = Uuid::new_v4();
        let paths = RestorePaths::new(&live, token).unwrap();
        let mut before = backup_manifest("test", &live, place(&paths.previous, b"original files"));
        before.instance.name = "title before the restore".into();
        before.instance.notes = "notes before the restore".into();
        before.instance.total_play_time = 600;
        before.instance.last_played = Some("2026-11-01T10:00:00Z".into());
        let mut after = backup_manifest("test", &live, place(&paths.live, b"selected restored files"));
        after.instance.name = "archived title".into();
        after.instance.notes = "archived notes".into();
        after.instance.version_id = "1.19.2".into();
        after.instance.loader = "forge".into();
        after.instance.loader_version = "43.3.0".into();
        after.instance.total_play_time = 120;
        after.instance.last_played = Some("2026-10-01T10:00:00Z".into());
        let registered = if switched { &after.instance } else { &before.instance };
        let state = fixture_state(root.path(), registered);
        let folder = backup_folder(&state, "test").unwrap();
        fs::create_dir_all(&folder).unwrap();
        let (original, selected) = (Uuid::new_v4(), Uuid::new_v4());
        write_backup_manifest(&folder, original, &before);
        write_backup_manifest(&folder, selected, &after);
        let intent = RestoreIntent {
            token,
            kind: RestoreKind::Backup,
            before: before.instance.clone(),
            after: after.instance.clone(),
            original: Some(identify_archive(original, &before).unwrap()),
            selected: identify_archive(selected, &after).unwrap(),
        };
        write_intent(&folder, &intent).unwrap();
        (root, state, paths, intent, before, after)
    }

    #[test]
    fn interrupted_instances_list_survives_bad_intents_and_a_busy_operation() {
        let (_root, state, _paths, mut intent, _, _) = backup_intent_after_crash("list-swaps", false);
        let _busy = state.operation.try_lock().unwrap();
        let folder = |id| {
            let path = backup_folder(&state, id).unwrap();
            fs::create_dir_all(&path).unwrap();
            path
        };
        fs::write(folder("broken").join(RESTORE_INTENT), b"unfinished").unwrap();
        write_intent(&folder("wrong-owner"), &intent).unwrap();
        intent.kind = RestoreKind::PackUpdate;
        intent.before.id = "gone".into();
        intent.after.id = "gone".into();
        intent.before.name = "Old title".into();
        write_intent(&folder("gone"), &intent).unwrap();
        for (hidden, marked) in [(false, false), (true, false), (false, true)] {
            state.update(|data| {
                data.instances[0].name = "Renamed".into();
                data.instances[0].hidden = hidden;
                data.instances[0].folder_missing_since = marked.then(String::new);
                Ok(())
            }).unwrap();
            let mut rows = interrupted_instances(&state).unwrap();
            rows.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
            assert_eq!(serde_json::to_value(rows).unwrap(), json!([
                {"instanceId":"gone", "name":"Old title", "kind":"packUpdate", "missing":true},
                {"instanceId":"test", "name":"Renamed", "kind":"backup", "missing":(hidden || marked)}
            ]));
        }
        assert_eq!(fs::read(folder("broken").join(RESTORE_INTENT)).unwrap(), b"unfinished");
    }

    #[cfg(windows)]
    #[test]
    fn case_rename_keeps_a_published_update_recoverable() {
        let (holder, old, mut record, state) = c10_setup("renamed-version");
        let game = holder.path().join("game");
        let live = game.join("versions/Pack");
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        fs::rename(old, &live).unwrap();
        fs::write(live.join("Pack.json"), br#"{"id":"Pack"}"#).unwrap();
        record.version_id = "Pack".into();
        record.kind = "version".into();
        record.isolated = true;
        record.loader = "vanilla".into();
        record.game_folder = game.display().to_string();
        record.game_directory = live.display().to_string();
        state.update(|data| {
            data.instances[0] = record.clone();
            Ok(())
        }).unwrap();
        blocking(&runtime(), move || {
            let (stage, _) = c10_prepare_intent(&state, &record);
            fs::rename(&live, &stage.paths.previous).unwrap();
            fs::rename(stage.path(), &live).unwrap();
            drop(stage);
            fs::rename(&live, live.with_file_name("pack")).unwrap();
            sync_version_instances(&state).unwrap();
            assert_eq!(interrupted_instances(&state).unwrap().len(), 1);
            recover_restore_inner(&state, &record.id).unwrap();
            assert!(interrupted_instances(&state).unwrap().is_empty());
        });
    }

    #[test]
    fn pending_pack_update_survives_expiry_and_recovers_a_parked_folder() {
        let (_root, old, mut record, state) = c10_setup("parked-version");
        let game = _root.path().join("game");
        let live = game.join("versions").join(&record.version_id);
        fs::create_dir_all(live.parent().unwrap()).unwrap();
        fs::rename(old, &live).unwrap();
        fs::write(live.join("1.20.1.json"), br#"{"id":"1.20.1"}"#).unwrap();
        record.kind = "version".into();
        record.isolated = true;
        record.loader = "vanilla".into();
        record.game_folder = game.display().to_string();
        record.game_directory = live.display().to_string();
        state.update(|data| {
            data.instances[0] = record.clone();
            Ok(())
        }).unwrap();
        blocking(&runtime(), move || {
            let (stage, _) = c10_prepare_intent(&state, &record);
            fs::rename(&live, &stage.paths.previous).unwrap();
            assert!(interrupted_instances(&state).unwrap().is_empty(), "the update is still at work");
            drop(stage);
            state.update(|data| {
                let old = chrono::Utc::now() - chrono::Duration::days(31);
                data.instances[0].folder_missing_since = Some(old.to_rfc3339());
                Ok(())
            }).unwrap();
            sync_version_instances(&state).unwrap();
            assert!(instance(&state.snapshot().unwrap(), &record.id).is_ok(), "pending record expired");
            assert!(interrupted_instances(&state).unwrap()[0].missing);
            recover_restore_inner(&state, &record.id).unwrap();
            assert_eq!(fs::read(live.join("mods/a.jar")).unwrap(), b"old jar");
            assert!(interrupted_instances(&state).unwrap().is_empty());
            sync_version_instances(&state).unwrap();
            assert_eq!(visible_instances(&state.snapshot().unwrap())[0].id, record.id);
        });
    }

    #[test]
    fn expired_registration_recovers_only_from_the_matching_backup() {
        let (_root, state, paths, mut intent, before, _) = backup_intent_after_crash("expired-restore", false);
        fs::rename(&paths.live, &paths.stage).unwrap();
        state.update(|data| {
            data.instances.clear();
            Ok(())
        }).unwrap();
        let folder = backup_folder(&state, "test").unwrap();
        clear_intent(&folder).unwrap();
        intent.before.notes = "changed since backup".into();
        write_intent(&folder, &intent).unwrap();
        assert!(recover_restore_inner(&state, "test").is_err());
        assert!(state.snapshot().unwrap().instances.is_empty());
        assert!(!paths.live.exists());
        clear_intent(&folder).unwrap();
        intent.before = before.instance.clone();
        write_intent(&folder, &intent).unwrap();
        recover_restore_inner(&state, "test").unwrap();
        assert_eq!(collect_files(&paths.live).unwrap(), before.files);
        assert!(same_instance(&state.snapshot().unwrap().instances[0], &before.instance).unwrap());
        assert!(interrupted_instances(&state).unwrap().is_empty());
    }

    #[test]
    fn a_rename_and_launch_time_after_a_crash_survive_backup_recovery() {
        for switched in [false, true] {
            let label = if switched { "registry switched" } else { "registry not switched" };
            let (_root, state, paths, intent, before, after) =
                backup_intent_after_crash("rename-after-crash-backup", switched);
            edit_after_crash(&state, 0);
            let folder = backup_folder(&state, "test").unwrap();
            let current = instance(&state.snapshot().unwrap(), "test").unwrap();
            let paths = intent_paths(&intent, &current, &paths.live).unwrap();
            let recovered = recover_with_state(&state, &folder, &intent, &paths, Some(&current))
                .unwrap_or_else(|error| panic!("{label}: {error}"));
            let registered = state.snapshot().unwrap().instances[0].clone();
            assert!(same_instance(&recovered.instance, &registered).unwrap(), "{label}");
            assert_eq!(registered.name, "renamed after the crash", "{label}: the rename stays");
            assert_eq!(
                registered.last_played.as_deref(),
                Some("2026-11-22T08:00:00Z"),
                "{label}: the launch time stays"
            );
            // What the restore wrote and nobody changed since is undone.
            assert_eq!(version_of(&registered), version_of(&before.instance), "{label}");
            assert_eq!(registered.notes, before.instance.notes, "{label}");
            assert_eq!(registered.total_play_time, before.instance.total_play_time, "{label}");
            assert_eq!(collect_files(&paths.live).unwrap(), before.files, "{label}: original files live");
            assert_eq!(preserved_files(&paths.stage), after.files, "{label}: restored copy kept");
            assert!(read_intent(&folder).unwrap().is_none(), "{label}: no intent remains");
            assert!(pack_update_target(&state, &registered).is_ok(), "{label}: nothing refuses any more");
        }
    }

    #[test]
    fn a_rename_and_launch_time_after_a_crash_survive_pack_update_recovery() {
        let runtime = tokio::runtime::Builder::new_multi_thread().build().unwrap();
        for layout in ["intentOnly", "registrySwitched"] {
            let (_fixture, live, registered, state) =
                c10_setup(&format!("rename-after-crash-pack-{layout}"));
            let original = collect_files(&live).unwrap();
            runtime.block_on(async move {
                tokio::task::spawn_blocking(move || {
                    // A pack update writes only what its files depend on.
                    let mut after = registered.clone();
                    after.version_id = "1.20.4".into();
                    after.loader = "fabric".into();
                    after.loader_version = "0.16.9".into();
                    let (stage, intent) = c10_prepare_intent_with(&state, &registered, after);
                    let folder = stage.folder.clone();
                    if layout == "registrySwitched" {
                        fs::rename(&live, &stage.paths.previous).unwrap();
                        fs::rename(stage.path(), &live).unwrap();
                        replace_registered_instance(&state, &registered, &intent.after).unwrap();
                    }
                    edit_after_crash(&state, 90);
                    let current = instance(&state.snapshot().unwrap(), "test").unwrap();
                    let recovered =
                        recover_with_state(&state, &folder, &intent, &stage.paths, Some(&current))
                            .unwrap_or_else(|error| panic!("{layout}: {error}"));
                    let now = state.snapshot().unwrap().instances[0].clone();
                    assert!(same_instance(&recovered.instance, &now).unwrap(), "{layout}");
                    assert_eq!(now.name, "renamed after the crash", "{layout}: the rename stays");
                    assert_eq!(now.last_played.as_deref(), Some("2026-11-22T08:00:00Z"), "{layout}");
                    assert_eq!(now.total_play_time, registered.total_play_time + 90, "{layout}: play time stays");
                    assert_eq!(version_of(&now), version_of(&registered), "{layout}: the old version is back");
                    assert_eq!(collect_files(&live).unwrap(), original, "{layout}: original files live");
                    assert!(read_intent(&folder).unwrap().is_none(), "{layout}: no intent remains");
                    assert!(c10_pack_manifests(&folder).is_empty(), "{layout}: no manifest remains");
                    assert!(pack_update_target(&state, &now).is_ok(), "{layout}: a new update is allowed");
                })
                .await
                .unwrap()
            });
        }
    }

    #[test]
    fn recovery_still_refuses_a_registration_for_other_files() {
        let (_root, state, paths, intent, _before, _after) =
            backup_intent_after_crash("other-files-after-crash", true);
        state
            .update(|data| {
                data.instances[0].version_id = "1.21.1".into();
                Ok(())
            })
            .unwrap();
        let folder = backup_folder(&state, "test").unwrap();
        let current = instance(&state.snapshot().unwrap(), "test").unwrap();
        let live_files = collect_files(&paths.live).unwrap();
        let error = recover_with_state(&state, &folder, &intent, &paths, Some(&current))
            .err()
            .expect("a version that neither side of the swap has is refused");
        assert!(error.contains("实例已改变"), "{error}");
        assert_eq!(collect_files(&paths.live).unwrap(), live_files, "nothing moved");
        assert!(read_intent(&folder).unwrap().is_some(), "the intent is kept");
    }

    #[test]
    fn a_pending_restore_refuses_launch_and_edits_but_not_its_recovery() {
        let (_fixture, _live, registered, state) = c10_setup("pending-refusal");
        require_no_pending_restore(&state, "test").expect("nothing is pending yet");
        let folder = backup_folder(&state, "test").unwrap();
        fs::create_dir_all(&folder).unwrap();
        let intent = RestoreIntent {
            token: Uuid::new_v4(),
            kind: RestoreKind::PackUpdate,
            before: registered.clone(),
            after: registered.clone(),
            original: None,
            selected: RestoreIdentity { id: Uuid::new_v4(), manifest_sha256: "pending".into() },
        };
        write_intent(&folder, &intent).unwrap();
        let code = |error: String| crate::errors::expected(error).code;
        assert_eq!(code(require_no_pending_restore(&state, "test").unwrap_err()), "instance.restorePending");
        // Every resource writer (install, update, rollback, toggle) checks here.
        let content =
            crate::resources::require_resource_stopped(&state, &registered.version_id, Some("test")).unwrap_err();
        assert_eq!(content.code, "instance.restorePending", "content changes");
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let launch = runtime.block_on(async {
            let task = state.control.reserve_launch(&registered.version_id, Some("test".into())).unwrap();
            crate::minecraft::with_launch_preparation(&state, &task, &registered.version_id, Some("test"), |_| async {
                Err::<(), _>("the launch was prepared".to_owned())
            })
            .await
            .unwrap_err()
        });
        assert_eq!(code(launch), "instance.restorePending", "launch");
        assert!(
            same_instance(&state.snapshot().unwrap().instances[0], &registered).unwrap(),
            "no launch time was written"
        );
        // Recovery, and the report that it is needed, are not blocked by it.
        assert!(restore_target(&state, &registered).is_ok(), "recovery can still run");
        assert_eq!(pack_update_target(&state, &registered).unwrap_err().code, "backup.restoreRecoveryRequired");
        // An unreadable record still counts as pending.
        fs::write(folder.join(RESTORE_INTENT), b"not a restore record").unwrap();
        assert_eq!(code(require_no_pending_restore(&state, "test").unwrap_err()), "instance.restorePending");

        // Edits made through a window run the same check after taking the
        // lock and before they write. A loader switch runs it in its plan.
        let pending = "require_no_pending_restore(";
        for (source, function, lock, guard, write) in [
            (include_str!("instances.rs"), "pub async fn update_instance(", "let _operation = state.operation.lock().await;", pending, "save_instance_changes("),
            (include_str!("instances.rs"), "pub async fn change_instance_loader(", "let _operation = state", "plan_loader_switch(", "switch_instance_loader("),
            (include_str!("instances.rs"), "pub(crate) async fn change_instance_loader_for_state(", "let _operation = state", "plan_loader_switch(", "switch_instance_loader("),
            (include_str!("instances.rs"), "pub(crate) fn plan_loader_switch(", "normalize_target_loader(", pending, "Ok(LoaderSwitchPlan {"),
            (include_str!("commands.rs"), "pub(crate) fn set_instance_isolation_inner(", "let _guard = state", pending, "state.update(|data| {"),
            (include_str!("content.rs"), "pub async fn import_world(", "let _guard = state.operation.lock().await;", "stopped_game_root(", "tokio::task::spawn_blocking"),
            (include_str!("content.rs"), "pub async fn import_local_resources(", "let _guard = state.operation.lock().await;", "stopped_game_root(", "tokio::task::spawn_blocking"),
            (include_str!("resources.rs"), "fn recover_resource_update_inner(", "let data = state.snapshot()?;", pending, "resource_transactions::recover_one("),
        ] {
            let (_, body) = source.split_once(function).unwrap();
            let (body, _) = body.split_once("\n}").unwrap();
            let body = crate::storage::executable_source(body);
            let lock = body.find(lock).expect(function);
            let guard = lock + body[lock..].find(guard).expect(function);
            let write = body.find(write).expect(function);
            assert!(guard < write, "{function}");
        }
    }

    #[test]
    fn u5_change_instance_loader_resolves_base_version_and_preserves_instance_data() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/instance-tests")
            .join(format!("loader-switch-{}", Uuid::new_v4()));
        let game_dir = root.join("game");
        let inst_dir = game_dir.join("instances/survival");
        fs::create_dir_all(game_dir.join("versions/1.21.1")).unwrap();
        fs::create_dir_all(game_dir.join("versions/fabric-loader-0.16.9-1.21.1")).unwrap();
        fs::create_dir_all(inst_dir.join("saves/world")).unwrap();
        fs::write(inst_dir.join("saves/world/level.dat"), b"world").unwrap();
        fs::write(
            game_dir.join("versions/1.21.1/1.21.1.json"),
            r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#,
        )
        .unwrap();
        fs::write(
            game_dir.join("versions/fabric-loader-0.16.9-1.21.1/fabric-loader-0.16.9-1.21.1.json"),
            r#"{"id":"fabric-loader-0.16.9-1.21.1","inheritsFrom":"1.21.1","launcherMetadata":{"loader":"fabric"},"libraries":[]}"#,
        )
        .unwrap();
        let mut persisted = Persisted::default();
        persisted.config.game_directory = game_dir.to_string_lossy().into_owned();
        let state = LauncherState::test_fixture(root.join("data"), persisted, crate::storage::test_client());
        let mut initial = build_instance("Survival", "fabric-loader-0.16.9-1.21.1", &inst_dir, "fabric", "0.16.9").unwrap();
        initial.notes = "Keep my notes".into();
        initial.max_memory_mb = Some(4096);
        let registered = register(&state, initial).unwrap();

        assert_eq!(resolve_instance_game_version(&state, &registered).unwrap(), "1.21.1");

        let (switched, _) = apply_instance_loader_update(
            &state,
            &registered.id,
            "1.21.1-forge-52.0.10",
            "forge",
            "52.0.10",
            &crate::commands::LoaderParents::default(),
        )
        .unwrap();
        assert_eq!(switched.version_id, "1.21.1-forge-52.0.10");
        assert_eq!(switched.loader, "forge");
        assert_eq!(switched.loader_version, "52.0.10");
        assert_eq!(switched.notes, "Keep my notes");
        assert_eq!(switched.max_memory_mb, Some(4096));
        assert_eq!(switched.game_directory, registered.game_directory);
        assert!(inst_dir.join("saves/world/level.dat").is_file());

        let (vanilla, _) = apply_instance_loader_update(&state, &registered.id, "1.21.1", "vanilla", "", &crate::commands::LoaderParents::default()).unwrap();
        assert_eq!(vanilla.version_id, "1.21.1");
        assert_eq!(vanilla.loader, "vanilla");
        assert_eq!(vanilla.loader_version, "");
        assert_eq!(resolve_instance_game_version(&state, &vanilla).unwrap(), "1.21.1");

        assert!(apply_instance_loader_update(&state, &registered.id, "1.21.1", "unknown", "1.0", &crate::commands::LoaderParents::default()).is_err());

        drop(state);
        fs::remove_dir_all(&root).unwrap();
    }

    fn named_pack_fixture() -> (StagingDirectory, LauncherState, Instance) {
        let holder = fixture_folder("named-pack");
        let root = holder.path().join("game");
        let directory = root.join("versions/Pack");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"1.21.1"}"#).unwrap();
        let pack = build_version_instance("Pack", "Pack", &directory, &root.to_string_lossy(), "vanilla", "").unwrap();
        let state = fixture_state(holder.path(), &pack);
        (holder, state, pack)
    }

    #[test]
    fn bookmark_writes_resolve_the_instance_before_checking_restore() {
        let (_holder, state, pack) = named_pack_fixture();
        let runtime = runtime();
        let save = |id| runtime.block_on(crate::servers::save_server_for_state(
            &state, "Pack", id, "Test".into(), "test.example.invalid".into(), false,
        ));
        let file = Path::new(&pack.game_directory).join("servers.dat");
        let folder = backup_folder(&state, &pack.id).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(RESTORE_INTENT), b"pending").unwrap();
        for id in [None, Some(pack.id.as_str())] {
            assert_eq!(save(id).unwrap_err(), crate::errors::RESTORE_PENDING);
        }
        assert!(!file.exists());
    }

    #[test]
    fn bookmark_writes_resolve_the_running_game_by_directory_or_instance() {
        let (_holder, state, pack) = named_pack_fixture();
        let root = Path::new(&pack.game_directory);
        for (directory, id) in [(root, "another"), (root.parent().unwrap(), pack.id.as_str())] {
            state.games.fixture_running_directory(directory, Some(id));
            let error = runtime().block_on(crate::servers::save_server_for_state(
                &state, "Pack", None, "Test".into(), "test.example.invalid".into(), false,
            )).unwrap_err();
            assert_eq!(crate::errors::expected(error).code, "instance.running");
            assert!(!root.join("servers.dat").exists());
        }
    }

    #[test]
    fn version_only_content_writes_refuse_a_pending_restore() {
        let (_holder, state, pack) = named_pack_fixture();
        let state = Arc::new(state);
        let folder = backup_folder(&state, &pack.id).unwrap();
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(RESTORE_INTENT), b"pending").unwrap();
        runtime().block_on(async {
            let result = crate::content::toggle_world_datapack_for_state(
                &state, "Pack".into(), None, "World".into(), "pack.zip".into(),
            ).await;
            assert_eq!(result.unwrap_err(), crate::errors::RESTORE_PENDING);
            // Looking at the worlds changes nothing.
            assert!(crate::content::list_worlds_for_state(&state, "Pack".into(), None).await.is_ok());
        });
    }

    #[test]
    fn a_loader_switch_refuses_a_pack_in_an_inactive_game_folder() {
        let (holder, state, pack) = named_pack_fixture();
        let other = holder.path().join("other");
        fs::create_dir_all(other.join("versions/Pack")).unwrap();
        fs::write(other.join("versions/Pack/Pack.json"), br#"{"id":"Pack","inheritsFrom":"1.20.1"}"#).unwrap();
        fs::create_dir_all(other.join("versions/1.20.1")).unwrap();
        fs::write(other.join("versions/1.20.1/1.20.1.json"), br#"{"id":"1.20.1"}"#).unwrap();
        state.update(|data| {
            data.config.normalize_game_folders();
            data.config.game_directory = other.display().to_string();
            data.config.normalize_game_folders();
            Ok(())
        }).unwrap();

        match plan_loader_switch(&state, &pack.id, "vanilla", None) {
            Ok(plan) => panic!("planned an install of {} in the wrong folder", plan.game_version),
            Err(error) => {
                assert_eq!(error.code, "download.retryOtherFolder");
                assert_eq!(error.params["path"], pack.game_folder);
            }
        }
        assert!(backup_files(&state, &pack.id).is_empty());
    }

    #[test]
    fn restoring_vanilla_clears_omitted_fields_and_releases_the_loader_parent() {
        let (_holder, state, pack) = named_pack_fixture();
        blocking(&runtime(), move || {
            let vanilla = backup_inner(&state, &pack).unwrap();
            state.update(|data| {
                let named = &mut data.instances[0];
                named.loader = "fabric".into();
                named.loader_version = "0.16".into();
                named.derived_from = Some("installer".into());
                named.issue = Some("loaderDamaged".into());
                data.instances.push(Instance {
                    id: "parent".into(), version_id: "installer".into(), kind: "version".into(),
                    game_folder: pack.game_folder.clone(), hidden: true, ..Default::default()
                });
                Ok(())
            }).unwrap();

            let restored = restore_inner(&state, &pack.id, &vanilla.id).unwrap();
            let saved = current(&state, &pack.id);
            assert_eq!(saved.derived_from, None);
            assert_eq!(saved.issue, None);
            assert!(!current(&state, "parent").hidden);

            let previous = restored.previous_backup.unwrap();
            restore_inner(&state, &pack.id, &previous.id).unwrap();
            assert_eq!(current(&state, &pack.id).derived_from.as_deref(), Some("installer"));
            assert!(current(&state, "parent").hidden);
        });
    }

    #[test]
    fn pack_update_recovery_returns_the_hidden_parent_to_the_original_loader() {
        let (_holder, state, mut pack) = named_pack_fixture();
        blocking(&runtime(), move || {
            pack.derived_from = Some("old".into());
            state.update(|data| {
                data.instances[0] = pack.clone();
                for name in ["old", "new"] {
                    data.instances.push(Instance {
                        id: name.into(), version_id: name.into(), kind: "version".into(),
                        game_folder: pack.game_folder.clone(), hidden: name == "old", ..Default::default()
                    });
                }
                Ok(())
            }).unwrap();
            let mut after = pack.clone();
            after.derived_from = Some("new".into());
            after.loader_version = "0.16".into();
            let stage = stage_pack_update(&state, &pack).unwrap();
            fs::write(stage.path().join("Pack.json"), br#"{"id":"Pack","inheritsFrom":"new"}"#).unwrap();
            let expected = collect_files(stage.path()).unwrap();
            let error = commit_pack_update_using(
                &state, stage, &pack, &after, &expected, rename_owned_directory,
                |state, _, after| {
                    state.update(|data| {
                        data.instances[0] = after.clone();
                        data.instances[1].hidden = false;
                        data.instances[2].hidden = true;
                        Ok(())
                    })?;
                    Err("interrupted after registration".into())
                },
            ).err().unwrap();
            assert_eq!(error.code, "backup.restoreRolledBack");
            assert_eq!(current(&state, &pack.id).derived_from, pack.derived_from);
            assert!(current(&state, "old").hidden);
            assert!(!current(&state, "new").hidden);
        });
    }

    #[test]
    fn a_loader_switch_never_rewrites_a_shared_version_profile() {
        let holder = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/instance-tests")
                .join(format!("shared-profile-{}", Uuid::new_v4())),
        )
        .unwrap();
        let root = holder.path().join("game");
        let fabric = json!({
            "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" },
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
        });
        for (id, metadata) in [
            ("1.21.1", json!({
                "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main",
                "libraries": [], "arguments": { "game": ["--username", "${auth_player_name}"] }
            })),
            ("fabric-loader-0.16.9-1.21.1", fabric.clone()),
            // Another launcher's folder named like an official version.
            ("1.20.1", json!({ "id": "1.20.1", "inheritsFrom": "1.21.1" })),
            ("Survival", json!({ "id": "Survival", "inheritsFrom": "1.21.1" })),
            ("Survival-Child", json!({ "id": "Survival-Child", "inheritsFrom": "Survival" })),
            ("Lonely", json!({ "id": "Lonely", "inheritsFrom": "1.21.1" })),
        ] {
            let directory = root.join("versions").join(id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{id}.json")), serde_json::to_vec_pretty(&metadata).unwrap()).unwrap();
        }
        fs::write(root.join("versions/1.21.1/1.21.1.jar"), b"client jar").unwrap();
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            download_source: "official".into(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = Arc::new(LauncherState::test_fixture(
            holder.path().join("data"),
            Persisted {
                config,
                instances: vec![Instance {
                    // A legacy managed instance that launches through the loader folder.
                    id: "legacy".into(),
                    name: "Legacy".into(),
                    version_id: "fabric-loader-0.16.9-1.21.1".into(),
                    game_directory: root.join("instances/legacy").to_string_lossy().into_owned(),
                    kind: "managed".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            crate::storage::test_client(),
        ));
        fs::write(
            state.data_dir.join("version-manifest-mojang.json"),
            serde_json::to_vec(&json!({
                "latest": { "release": "1.21.1", "snapshot": "1.21.1" },
                "versions": [
                    { "id": "1.21.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/a/1.21.1.json", "sha1": "a".repeat(40) },
                    { "id": "1.20.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/b/1.20.1.json", "sha1": "b".repeat(40) }
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        // The scan gives every folder its own isolated version instance.
        sync_version_instances(&state).unwrap();
        state
            .update(|data| {
                for record in data.instances.iter_mut().filter(|record| record.is_version_folder()) {
                    record.isolated = true;
                    record.game_directory = root.join("versions").join(&record.version_id).to_string_lossy().into_owned();
                }
                Ok(())
            })
            .unwrap();
        let id_of = |version: &str| {
            state
                .snapshot()
                .unwrap()
                .instances
                .into_iter()
                .find(|record| record.is_version_folder() && record.version_id == version)
                .unwrap()
                .id
        };
        let profiles = || {
            ["1.21.1", "fabric-loader-0.16.9-1.21.1", "1.20.1", "Survival"]
                .map(|id| fs::read(root.join(format!("versions/{id}/{id}.json"))).unwrap())
        };
        let before = profiles();
        let records = state.snapshot().unwrap().instances;

        // The official profile, an official name, a loader folder a managed
        // instance launches through and a folder another profile inherits from
        // are all refused before any backup or install.
        for version in ["1.21.1", "1.20.1", "fabric-loader-0.16.9-1.21.1", "Survival"] {
            let error = plan_loader_switch(&state, &id_of(version), "forge", None).err().unwrap();
            assert_eq!(error.code, "instance.loaderSwitchShared", "{version}");
        }
        // The rewrite refuses as well; an OptiFine import reaches it only after
        // its install.
        let rewrite = apply_instance_loader_update(
            &state,
            &id_of("1.21.1"),
            "fabric-loader-0.16.9-1.21.1",
            "fabric",
            "0.16.9",
            &crate::commands::LoaderParents::default(),
        )
        .unwrap_err();
        assert_eq!(crate::errors::expected(rewrite).code, "instance.loaderSwitchShared");
        assert_eq!(profiles(), before, "no shared profile was rewritten");
        let snapshot = state.snapshot().unwrap();
        assert!(!snapshot
            .owned_profiles
            .contains_key(&owned_profile_key(&root.join("versions/1.21.1/1.21.1.json"))));
        assert_eq!(serde_json::to_value(&snapshot.instances).unwrap(), serde_json::to_value(&records).unwrap());
        assert!(backup_files(&state, &id_of("1.21.1")).is_empty(), "no backup was taken");

        // An instance's own profile still switches.
        assert!(plan_loader_switch(&state, &id_of("Lonely"), "forge", None).is_ok());
        let (switched, _) = apply_instance_loader_update(
            &state,
            &id_of("Lonely"),
            "fabric-loader-0.16.9-1.21.1",
            "fabric",
            "0.16.9",
            &crate::commands::LoaderParents::default(),
        )
        .unwrap();
        assert_eq!(switched.loader, "fabric");
        let lonely: Value =
            serde_json::from_slice(&fs::read(root.join("versions/Lonely/Lonely.json")).unwrap()).unwrap();
        assert_eq!(lonely["inheritsFrom"], "1.21.1");
        assert_eq!(lonely["mainClass"], fabric["mainClass"]);
    }

    #[test]
    fn a_loader_switch_hides_the_loader_folder_it_created_and_releases_the_old_one() {
        const FABRIC: &str = "fabric-loader-0.16.9-1.21.1";
        const FORGE: &str = "1.21.1-forge-52.0.10";
        let holder = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/instance-tests")
                .join(format!("switch-parent-{}", Uuid::new_v4())),
        )
        .unwrap();
        let root = holder.path().join("game");
        let write = |id: &str, metadata: Value| {
            let directory = root.join("versions").join(id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
        };
        write("1.21.1", json!({ "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main" }));
        write(FABRIC, json!({
            "id": FABRIC, "inheritsFrom": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
        }));
        write("Survival", json!({ "id": "Survival", "inheritsFrom": "1.21.1" }));
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let game_folder = config.game_directory.clone();
        // Survival was created with Fabric, which hid the loader folder.
        let survival = Instance {
            loader: "fabric".into(),
            loader_version: "0.16.9".into(),
            derived_from: Some(FABRIC.into()),
            ..build_version_instance("Survival", "Survival", &root.join("versions/Survival"), &game_folder, "fabric", "0.16.9").unwrap()
        };
        let state = Arc::new(LauncherState::test_fixture(
            holder.path().join("data"),
            Persisted { config, instances: vec![survival.clone()], ..Default::default() },
            crate::storage::test_client(),
        ));
        let visible = || {
            sync_version_instances(&state).unwrap();
            let mut versions: Vec<String> =
                visible_instances(&state.snapshot().unwrap()).into_iter().map(|record| record.version_id).collect();
            versions.sort();
            versions
        };
        assert_eq!(visible(), ["1.21.1", "Survival"]);
        let runtime = runtime();
        let switch = |loader: &'static str, version: &'static str, installed: &'static str| {
            let current = instance(&state.snapshot().unwrap(), &survival.id).unwrap();
            let install_root = root.clone();
            runtime
                .block_on(run_loader_switch(&state, &current, LoaderSwitchBackup::SkippedByUser, loader, version, async move {
                    // The install creates its loader folder only when missing.
                    let directory = install_root.join("versions").join(installed);
                    if !directory.exists() {
                        fs::create_dir_all(&directory).unwrap();
                        fs::write(
                            directory.join(format!("{installed}.json")),
                            json!({ "id": installed, "inheritsFrom": "1.21.1", "mainClass": "net.minecraftforge.bootstrap.ForgeBootstrap" }).to_string(),
                        )
                        .unwrap();
                    }
                    Ok::<_, String>((installed.to_owned(), loader.to_owned(), version.to_owned()))
                }))
                .unwrap()
                .instance
        };

        // Switching to Forge installs its folder: it is hidden behind
        // Survival, and the Fabric folder Survival no longer uses is shown.
        let forge = switch("forge", "52.0.10", FORGE);
        assert_eq!(forge.derived_from.as_deref(), Some(FORGE));
        assert_eq!(visible(), ["1.21.1", "Survival", FABRIC]);
        // Reinstalling the same Forge keeps that link.
        let again = switch("forge", "52.0.10", FORGE);
        assert_eq!(again.derived_from.as_deref(), Some(FORGE));
        assert_eq!(visible(), ["1.21.1", "Survival", FABRIC]);
        // Back to the Fabric folder that is already there: nothing new is
        // hidden and the Forge folder is shown again.
        let fabric = switch("fabric", "0.16.9", FABRIC);
        assert_eq!(fabric.derived_from, None);
        assert_eq!(visible(), ["1.21.1", FORGE, "Survival", FABRIC]);
    }

    /// A registered Fabric 1.21.1 instance with a world and a mod, in a state
    /// whose game directory and data directory both live in the fixture.
    fn loader_switch_fixture(prefix: &str) -> (StagingDirectory, Arc<LauncherState>, Instance) {
        let root = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/instance-tests")
                .join(format!("{prefix}-{}", Uuid::new_v4())),
        )
        .unwrap();
        let game_dir = root.path().join("game");
        let inst_dir = game_dir.join("instances/survival");
        fs::create_dir_all(game_dir.join("versions/1.21.1")).unwrap();
        fs::create_dir_all(game_dir.join("versions/fabric-loader-0.16.9-1.21.1")).unwrap();
        fs::write(
            game_dir.join("versions/1.21.1/1.21.1.json"),
            r#"{"id":"1.21.1","mainClass":"net.minecraft.client.main.Main","libraries":[]}"#,
        )
        .unwrap();
        fs::write(
            game_dir.join("versions/fabric-loader-0.16.9-1.21.1/fabric-loader-0.16.9-1.21.1.json"),
            r#"{"id":"fabric-loader-0.16.9-1.21.1","inheritsFrom":"1.21.1","launcherMetadata":{"loader":"fabric"},"libraries":[]}"#,
        )
        .unwrap();
        fs::create_dir_all(inst_dir.join("saves/world")).unwrap();
        fs::create_dir_all(inst_dir.join("mods")).unwrap();
        fs::write(inst_dir.join("saves/world/level.dat"), b"world").unwrap();
        fs::write(inst_dir.join("mods/create.jar"), b"mod").unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            root.path().join("data"),
            Persisted {
                config: crate::models::Config {
                    game_directory: game_dir.to_string_lossy().into_owned(),
                    download_source: "official".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            crate::storage::test_client(),
        ));
        let registered = register(
            &state,
            build_instance(
                "Survival",
                "fabric-loader-0.16.9-1.21.1",
                &inst_dir,
                "fabric",
                "0.16.9",
            )
            .unwrap(),
        )
        .unwrap();
        (root, state, registered)
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn forge_install() -> Result<(String, String, String), String> {
        Ok(("1.21.1-forge-52.0.10".into(), "forge".into(), "52.0.10".into()))
    }

    /// The install the fixture's instance starts with.
    fn fabric_install() -> Result<(String, String, String), String> {
        Ok(("fabric-loader-0.16.9-1.21.1".into(), "fabric".into(), "0.16.9".into()))
    }

    /// An install that changes the loader of `before`, Fabric and Forge in turn.
    fn other_install(before: &Instance) -> Result<(String, String, String), String> {
        if before.loader == "forge" {
            fabric_install()
        } else {
            forge_install()
        }
    }

    /// An automatic pre-switch backup of `value` dated `created_at`, as one
    /// written while the clock read that time. Returns its file name.
    fn dated_switch_backup(state: &LauncherState, value: &Instance, created_at: &str) -> String {
        let id = Uuid::new_v4().to_string();
        let folder = backup_folder(state, &value.id).unwrap();
        fs::create_dir_all(&folder).unwrap();
        let manifest = serde_json::to_vec(&BackupManifest {
            format_version: 1,
            instance: value.clone(),
            created_at: created_at.into(),
            files: Vec::new(),
            dependencies: BTreeMap::new(),
            loader_switch: true,
        })
        .unwrap();
        let name = format!("{id}.zip");
        let mut zip = ZipWriter::new(fs::File::create(folder.join(&name)).unwrap());
        zip.start_file("launcher-backup.json", backup_file_options(manifest.len() as u64))
            .unwrap();
        zip.write_all(&manifest).unwrap();
        zip.finish().unwrap();
        name
    }

    fn current(state: &LauncherState, id: &str) -> Instance {
        instance(&state.snapshot().unwrap(), id).unwrap()
    }

    /// Every file in the instance's backup folder, sorted.
    fn backup_files(state: &LauncherState, instance_id: &str) -> Vec<String> {
        let folder = backup_folder(state, instance_id).unwrap();
        let mut names = fs::read_dir(folder)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.file_name().to_string_lossy().into_owned())
                    // Antivirus scanners back a freshly written backup up as an
                    // upper-case `.tmp` copy; it is not a launcher backup.
                    .filter(|name| !crate::parts::scanner_copy(name))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    /// Leaves the fixture's world as another session would, so that no earlier
    /// backup holds the same files.
    fn played(root: &StagingDirectory, session: u8) {
        fs::write(root.path().join("game/instances/survival/saves/world/level.dat"), [session; 5]).unwrap();
    }

    fn blocking<T: Send + 'static>(
        runtime: &tokio::runtime::Runtime,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        runtime.block_on(async { tokio::task::spawn_blocking(work).await.unwrap() })
    }

    #[test]
    fn failed_loader_commit_restores_the_profile_and_ownership() {
        let (_holder, root, _, state) = conversion_fixture("switch", "1.21.1");
        let state = Arc::new(state);
        let worker = state.clone();
        let runtime = runtime();
        let registered = blocking(&runtime, move || {
            convert_managed_instance_inner(&worker, "switch", Some("Survival")).unwrap()
        });
        let path = root.join("versions/Survival/Survival.json");
        let original = br#"{ "id":"Survival","inheritsFrom":"1.21.1","custom":true }"#;
        fs::write(&path, original).unwrap();
        remember_owned_profile(&state, &path, original).unwrap();
        let before = state.snapshot().unwrap().owned_profiles;
        let backup = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
        fs::write(state.data_dir.join("state.json"), b"changed").unwrap();
        let result = runtime.block_on(record_loader_change(&state, &registered, Some(backup),
            &crate::commands::LoaderParents::default(), Ok(("1.21.1".into(), "vanilla".into(), String::new()))));
        assert!(result.is_err());
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(state.snapshot().unwrap().owned_profiles, before);
    }

    #[test]
    fn backup_counts_the_manifest_in_entry_and_expansion_limits() {
        let fixture = fixture_folder("archive-limits");
        let output = fixture.path().join("backup.zip");
        let mut record = FileRecord { relative: "data".into(), size: 0, sha256: String::new() };
        let write = |files: &[FileRecord]| {
            write_archive_controlled(fixture.path(), &output, files, "launcher-backup.json", b"{}", None)
        };
        assert_eq!(write(&vec![record.clone(); 100_000]).unwrap_err(), "ZIP 文件数量超过限制");
        assert_eq!(write(&[record.clone()]).unwrap_err(), BACKUP_CHANGED, "the file went before it was read");
        record.size = 32 * 1024 * 1024 * 1024;
        assert_eq!(write(&[record]).unwrap_err(), "ZIP 解压大小超过限制");
        assert!(!output.exists());
    }

    #[test]
    fn failed_loader_rollback_keeps_the_backup_and_the_external_edit() {
        let (_holder, root, _, state) = conversion_fixture("switch", "1.21.1");
        let state = Arc::new(state);
        let worker = state.clone();
        let runtime = runtime();
        let registered = blocking(&runtime, move || {
            convert_managed_instance_inner(&worker, "switch", Some("Survival")).unwrap()
        });
        let backup = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
        let saved = backup.path.clone();
        let failed = crate::commands::rewrite_version_folder_profile_with(
            &state, &registered, "1.21.1", "vanilla", |_, _, _| Ok(()), |path, _| {
                fs::write(path, b"external edit").unwrap();
                Err("state write failed".to_owned())
            },
        );
        let error = runtime.block_on(record_loader_change(&state, &registered, Some(backup),
            &crate::commands::LoaderParents::default(), failed)).unwrap_err();
        assert!(error.contains(&saved));
        assert!(Path::new(&saved).is_file());
        assert_eq!(fs::read(root.join("versions/Survival/Survival.json")).unwrap(), b"external edit");
    }

    #[test]
    fn unreadable_backup_manifest_is_not_published() {
        let (_fixture, _live, mut registered, state) = c10_setup("manifest-limit");
        registered.name = "x".repeat(16 * 1024 * 1024);
        blocking(&runtime(), move || {
            let result = backup_inner(&state, &registered);
            assert_eq!(result.unwrap_err(), "备份清单过大");
            let folder = backup_folder(&state, &registered.id).unwrap();
            assert_eq!(crate::parts::file_count(folder), 0);
        });
    }

    #[test]
    fn portable_export_requires_dependencies_but_automatic_backup_still_works() {
        let (root, state, instance) = loader_switch_fixture("missing-parent");
        fs::remove_file(root.path().join("game/versions/1.21.1/1.21.1.json")).unwrap();
        let output = root.path().join("Pack.zip");
        let runtime = runtime();
        let backup = runtime.block_on(backup_before_loader_change(&state, &instance)).unwrap();
        assert!(read_backup(Path::new(&backup.path)).unwrap().loader_switch);
        let path = output.to_string_lossy().into_owned();
        let error = runtime.block_on(async move {
            tokio::task::spawn_blocking(move || export_zip_inner(&state, &instance.id, &path))
                .await.unwrap().unwrap_err()
        });
        assert!(error.contains("依赖"), "{error}");
        assert_eq!(crate::errors::expected(error).code, "instance.exportDependenciesUnknown");
        assert!(!output.exists());
    }

    #[test]
    fn u7_loader_switch_backup_records_the_old_loader_before_the_metadata_changes() {
        let (_root, state, registered) = loader_switch_fixture("loader-switch-backup");
        let runtime = runtime();
        let backup = runtime
            .block_on(backup_before_loader_change(&state, &registered))
            .unwrap();
        // The backup is complete while the registration still names the old
        // loader: nothing has been installed or recorded yet.
        assert_eq!(current(&state, &registered.id).version_id, "fabric-loader-0.16.9-1.21.1");
        let manifest = read_backup(Path::new(&backup.path)).unwrap();
        assert!(manifest.loader_switch, "marked as an automatic pre-switch backup");
        assert!(backup.loader_switch);
        assert!(backup_entry(Path::new(&backup.path), &backup.id, backup.size, &manifest).loader_switch);
        assert_eq!(manifest.instance.version_id, "fabric-loader-0.16.9-1.21.1");
        assert_eq!(manifest.instance.loader, "fabric");
        for file in ["saves/world/level.dat", "mods/create.jar"] {
            assert!(manifest.files.iter().any(|record| record.relative == file), "{file}");
        }

        let change = runtime
            .block_on(record_loader_change(&state, &registered, Some(backup.clone()), &crate::commands::LoaderParents::default(), forge_install()))
            .unwrap();
        assert_eq!(change.instance.version_id, "1.21.1-forge-52.0.10");
        assert_eq!(change.instance.loader, "forge");
        assert_eq!(change.backup_id.as_deref(), Some(backup.id.as_str()));
        assert!(Path::new(&backup.path).is_file(), "a recorded switch keeps its backup");
        assert_eq!(current(&state, &registered.id).version_id, "1.21.1-forge-52.0.10");

        // Other backups are not marked, so pruning never counts them.
        let (state2, value) = (state.clone(), current(&state, &registered.id));
        let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();
        assert!(!read_backup(Path::new(&manual.path)).unwrap().loader_switch);
    }

    #[test]
    fn u7_a_switch_that_does_not_happen_removes_its_unused_backup() {
        let (_root, state, registered) = loader_switch_fixture("loader-switch-failed-install");
        let runtime = runtime();
        let backup = runtime
            .block_on(backup_before_loader_change(&state, &registered))
            .unwrap();
        // Kaspersky's System Watcher can leave an upper-case `.tmp` copy of the
        // freshly written archive next to it. The folder check must not read
        // that copy as a second launcher backup.
        let folder = backup_folder(&state, &registered.id).unwrap();
        fs::write(folder.join(format!("{}.tmp", backup.id.to_uppercase())), b"scanner copy").unwrap();
        let error = runtime
            .block_on(record_loader_change(
                &state,
                &registered,
                Some(backup.clone()),
                &crate::commands::LoaderParents::default(),
                Err("加载器安装失败".into()),
            ))
            .unwrap_err();
        assert_eq!(error, "加载器安装失败");
        let unchanged = current(&state, &registered.id);
        assert_eq!(unchanged.version_id, "fabric-loader-0.16.9-1.21.1");
        assert_eq!(unchanged.loader, "fabric");
        assert_eq!(unchanged.loader_version, "0.16.9");
        assert!(!Path::new(&backup.path).exists(), "the instance is as the backup recorded it");
        assert!(backup_files(&state, &registered.id).is_empty());

        // A switch without a backup (same loader, or skipped by the user) is
        // recorded with no backup id.
        let change = runtime
            .block_on(record_loader_change(&state, &registered, None, &crate::commands::LoaderParents::default(), forge_install()))
            .unwrap();
        assert_eq!(change.backup_id, None);
        assert_eq!(change.instance.loader, "forge");
    }

    #[cfg(windows)]
    #[test]
    fn u7_discarding_a_backup_retries_a_transient_scanner_handle() {
        use std::os::windows::fs::OpenOptionsExt;
        let (_root, state, registered) = loader_switch_fixture("loader-switch-discard-retry");
        let runtime = runtime();
        let backup = runtime
            .block_on(backup_before_loader_change(&state, &registered))
            .unwrap();
        // A scanner (or a virus checker) can briefly hold the freshly written
        // archive without sharing delete. Releasing it a few milliseconds later
        // must not leave the unused backup behind.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1)
            .open(&backup.path)
            .unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(15));
            drop(held);
        });
        discard_backup(&state, &backup).unwrap();
        assert!(!Path::new(&backup.path).exists());
        assert!(backup_files(&state, &registered.id).is_empty());
    }

    #[test]
    fn a_loader_switch_reuses_an_intact_backup_of_the_same_files() {
        let (root, state, registered) = loader_switch_fixture("loader-switch-reuse");
        let runtime = runtime();
        let (state2, value) = (state.clone(), registered.clone());
        let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();
        let zip = |backup: &InstanceBackup| format!("{}.zip", backup.id);

        // A switch that turns out to change nothing must not take the player's own backup with it.
        let change = runtime
            .block_on(run_loader_switch(&state, &registered, LoaderSwitchBackup::Required, "fabric", "latest", async { fabric_install() }))
            .unwrap();
        assert_eq!(change.backup_id, None);
        assert_eq!(backup_files(&state, &registered.id), [zip(&manual)]);

        // The drive needs no room for a second copy.
        let (state2, value) = (state.clone(), registered.clone());
        let same = blocking(&runtime, move || loader_switch_backup(&state2, &value, &|_| Some(0))).unwrap();
        assert_eq!(same.id, manual.id);

        // One changed byte anywhere needs a backup of its own.
        let world = root.path().join("game/instances/survival/saves/world/level.dat");
        fs::write(&world, b"World").unwrap();
        let changed = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
        assert_ne!(changed.id, manual.id);
        fs::write(&world, b"world").unwrap();

        // So does a changed registration, which a restore would bring back.
        let mut renamed = registered.clone();
        renamed.loader_version = "0.16.8".into();
        let other = runtime.block_on(backup_before_loader_change(&state, &renamed)).unwrap();
        assert!(![&manual.id, &changed.id].contains(&&other.id));

        // And a damaged archive, whose list of files still reads well.
        let mut bytes = fs::read(&manual.path).unwrap();
        let name = b"saves/world/level.dat";
        let at = bytes.windows(name.len()).position(|part| part == name).unwrap() + name.len();
        bytes[at] ^= 0xff;
        fs::write(&manual.path, bytes).unwrap();
        assert!(read_backup(Path::new(&manual.path)).is_ok());
        let fresh = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
        assert_ne!(fresh.id, manual.id);

        let change = runtime
            .block_on(run_loader_switch(&state, &registered, LoaderSwitchBackup::Required, "forge", "52.0.10", async { forge_install() }))
            .unwrap();
        assert_eq!(change.backup_id, Some(fresh.id));
    }

    #[test]
    fn a_reused_backup_is_one_a_restore_would_take() {
        let (root, state, registered) = loader_switch_fixture("loader-switch-reuse-checks");
        let runtime = runtime();
        let (state2, value) = (state.clone(), registered.clone());
        let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();

        // The instance changed while the archive was being checked.
        let source = root.path().join("game/instances/survival");
        let folder = Path::new(&manual.path).parent().unwrap().to_path_buf();
        let files = collect_instance_files_controlled(&source, None).unwrap();
        let reusable = || {
            let (state, value, folder, source, files) =
                (state.clone(), registered.clone(), folder.clone(), source.clone(), files.clone());
            blocking(&runtime, move || {
                let dependencies = crate::modpacks::instance_dependencies(&state, &value).unwrap_or_default();
                reusable_backup(&state, &value, &folder, &source, &files, &dependencies)
            })
        };
        played(&root, 1);
        assert_eq!(reusable().unwrap_err(), BACKUP_CHANGED);
        fs::write(source.join("saves/world/level.dat"), b"world").unwrap();
        assert_eq!(reusable().unwrap().unwrap().id, manual.id);

        // A file the list does not name makes a restore refuse the archive.
        let archive = fs::OpenOptions::new().read(true).write(true).open(&manual.path).unwrap();
        let mut zip = ZipWriter::new_append(archive).unwrap();
        zip.start_file("extra.txt", backup_file_options(5)).unwrap();
        zip.write_all(b"extra").unwrap();
        zip.finish().unwrap();
        let fresh = runtime.block_on(backup_before_loader_change(&state, &registered)).unwrap();
        assert_ne!(fresh.id, manual.id);
    }

    /// A power cut can leave a file full of zeros. It must not stand in the way of a backup.
    #[test]
    fn a_backup_takes_files_that_compress_to_almost_nothing() {
        let (root, state, registered) = loader_switch_fixture("backup-blank-files");
        let runtime = runtime();
        let source = root.path().join("game/instances/survival");
        let blank = vec![0u8; 5 * 1024 * 1024];
        let repeated = b"voxel ".repeat(500_000);
        fs::create_dir_all(source.join("small")).unwrap();
        fs::write(source.join("blank.dat"), &blank).unwrap();
        fs::write(source.join("repeated.log"), &repeated).unwrap();
        // Each of these is below the size that is looked at alone; together they are not.
        for index in 0..12 {
            fs::write(source.join(format!("small/{index}.dat")), &blank[..1024 * 1024]).unwrap();
        }
        let (state2, value) = (state.clone(), registered.clone());
        let backup = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();

        for name in ["blank.dat", "repeated.log", "small/3.dat"] {
            fs::remove_file(source.join(name)).unwrap();
        }
        let (state2, id, backup_id) = (state.clone(), registered.id.clone(), backup.id.clone());
        blocking(&runtime, move || restore_inner(&state2, &id, &backup_id)).unwrap();
        assert_eq!(fs::read(source.join("blank.dat")).unwrap(), blank);
        assert_eq!(fs::read(source.join("repeated.log")).unwrap(), repeated);
        assert_eq!(fs::read(source.join("small/3.dat")).unwrap(), &blank[..1024 * 1024]);
    }

    #[test]
    fn u7_only_the_newest_two_loader_switch_backups_are_kept() {
        let (root, state, registered) = loader_switch_fixture("loader-switch-prune");
        let runtime = runtime();
        let (state2, value) = (state.clone(), registered.clone());
        let manual = blocking(&runtime, move || backup_inner(&state2, &value)).unwrap();
        let mut switches = Vec::new();
        for round in 0..3 {
            played(&root, round);
            let before = current(&state, &registered.id);
            let backup = runtime
                .block_on(backup_before_loader_change(&state, &before))
                .unwrap();
            switches.push(format!("{}.zip", backup.id));
            let change = runtime
                .block_on(record_loader_change(&state, &before, Some(backup), &crate::commands::LoaderParents::default(), other_install(&before)))
                .unwrap();
            assert_ne!(change.instance.loader, before.loader, "each switch changes the loader");
        }
        let mut expected = vec![
            format!("{}.zip", manual.id),
            switches[1].clone(),
            switches[2].clone(),
        ];
        expected.sort();
        assert_eq!(
            backup_files(&state, &registered.id),
            expected,
            "the oldest pre-switch backup is removed, the manual backup is kept"
        );

        // Nothing is pruned while a restore record exists: it names backups.
        let folder = backup_folder(&state, &registered.id).unwrap();
        fs::write(folder.join(RESTORE_INTENT), b"not a restore record").unwrap();
        played(&root, 3);
        let before = current(&state, &registered.id);
        let backup = runtime
            .block_on(backup_before_loader_change(&state, &before))
            .unwrap();
        runtime
            .block_on(record_loader_change(&state, &before, Some(backup), &crate::commands::LoaderParents::default(), other_install(&before)))
            .unwrap();
        let zips = backup_files(&state, &registered.id)
            .into_iter()
            .filter(|name| name.ends_with(".zip"))
            .count();
        assert_eq!(zips, 4);
        fs::remove_file(folder.join(RESTORE_INTENT)).unwrap();
    }

    #[test]
    fn u7_a_switch_that_changes_nothing_keeps_every_earlier_backup() {
        let (root, state, registered) = loader_switch_fixture("loader-switch-no-op");
        let runtime = runtime();
        // Two real switches, Fabric to Forge and back, leave two restore points.
        let mut kept = Vec::new();
        for round in 0..2 {
            played(&root, round);
            let before = current(&state, &registered.id);
            let target = if before.loader == "forge" { "fabric" } else { "forge" };
            let change = runtime
                .block_on(run_loader_switch(
                    &state,
                    &before,
                    LoaderSwitchBackup::Required,
                    target,
                    "",
                    async { other_install(&before) },
                ))
                .unwrap();
            let backup_id = change.backup_id.expect("a real switch names its backup");
            kept.push(format!("{backup_id}.zip"));
        }
        kept.sort();
        let fabric = current(&state, &registered.id);
        assert_eq!(installed_loader(&fabric), ("fabric-loader-0.16.9-1.21.1", "fabric".into(), "0.16.9"));
        assert_eq!(backup_files(&state, &registered.id), kept);

        // Asking for the newest Fabric without a version, or for "latest", as
        // the assistant and MCP may, backs up first, since it may resolve to
        // another build. Here it resolves to the build the instance has.
        played(&root, 2);
        for requested in ["", "latest"] {
            let change = runtime
                .block_on(run_loader_switch(
                    &state,
                    &fabric,
                    LoaderSwitchBackup::Required,
                    "fabric",
                    requested,
                    async {
                        assert_eq!(backup_files(&state, &registered.id).len(), 3, "backed up first");
                        fabric_install()
                    },
                ))
                .unwrap();
            assert_eq!(change.backup_id, None, "{requested:?}: no backup is reported");
            assert_eq!(installed_loader(&change.instance), installed_loader(&fabric));
            assert_eq!(
                backup_files(&state, &registered.id),
                kept,
                "{requested:?}: its backup is removed and no earlier one is pruned"
            );
        }
    }

    #[test]
    fn u7_pruning_keeps_the_backup_the_switch_just_took() {
        let (_root, state, registered) = loader_switch_fixture("loader-switch-clock");
        let runtime = runtime();
        // Two pre-switch backups written while the clock was ahead, so the one
        // this switch takes is dated before both.
        let _older = dated_switch_backup(&state, &registered, "2999-01-01T00:00:00+00:00");
        let newer = dated_switch_backup(&state, &registered, "2999-01-02T00:00:00+00:00");
        let change = runtime
            .block_on(run_loader_switch(
                &state,
                &registered,
                LoaderSwitchBackup::Required,
                "forge",
                "52.0.10",
                async { forge_install() },
            ))
            .unwrap();
        let taken = format!("{}.zip", change.backup_id.expect("the switch names its backup"));
        let folder = backup_folder(&state, &registered.id).unwrap();
        let manifest = read_backup(&folder.join(&taken)).expect("the reported backup exists");
        assert_eq!(installed_loader(&manifest.instance), installed_loader(&registered));
        let mut expected = vec![taken, newer];
        expected.sort();
        assert_eq!(
            backup_files(&state, &registered.id),
            expected,
            "the new backup and the newest other one are kept"
        );

        // Nothing is pruned for a backup that is not among them.
        dated_switch_backup(&state, &registered, "2999-01-03T00:00:00+00:00");
        let unknown = Uuid::new_v4().to_string();
        assert_eq!(prune_loader_switch_backups(&state, &registered.id, &unknown), Ok(0));
        assert_eq!(backup_files(&state, &registered.id).len(), 3);
    }

    #[test]
    fn u7_a_refused_pre_switch_backup_names_its_reason_and_keeps_nothing() {
        let (root, state, registered) = loader_switch_fixture("loader-switch-refused");
        let runtime = runtime();

        // Too little free space on the backup drive: refused before the
        // archive is written.
        let (state2, value) = (state.clone(), registered.clone());
        let error = blocking(&runtime, move || loader_switch_backup(&state2, &value, &|_| Some(0)))
            .unwrap_err();
        let error = crate::errors::expected(loader_backup_error(error));
        assert_eq!(error.code, "loader.switchBackupNoSpace");
        assert!(error.params["needed"].as_u64().unwrap() >= BACKUP_SPACE_RESERVE / MIB);
        assert_eq!(error.params["available"], 0);
        assert!(backup_files(&state, &registered.id).is_empty(), "no archive or partial file");
        let (state2, value) = (state.clone(), registered.clone());
        let fits = blocking(&runtime, move || {
            loader_switch_backup(&state2, &value, &|_| Some(u64::MAX))
        })
        .unwrap();
        fs::remove_file(&fits.path).unwrap();

        // A Cancel pressed while the backup runs is the user's Cancel.
        let task = state
            .control
            .begin_with_display("loader", "1.21.1", "更换实例加载器 Survival", "Survival")
            .unwrap();
        state.control.cancel(&task);
        let error = runtime
            .block_on(backup_before_loader_change(&state, &registered))
            .unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "download.cancelled");
        state.control.finish(&task, Some(crate::downloads::CANCELLED));
        assert!(backup_files(&state, &registered.id).is_empty());

        // A directory junction inside the instance, as used to share saves
        // or mods, cannot be backed up, and the error says so.
        #[cfg(windows)]
        {
            let outside = root.path().join("shared-saves");
            fs::create_dir_all(&outside).unwrap();
            let linked = Path::new(&registered.game_directory).join("shared");
            let output = std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(linked.to_string_lossy().replace('/', r"\"))
                .arg(outside.to_string_lossy().replace('/', r"\"))
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let error = runtime.block_on(backup_before_loader_change(&state, &registered));
            let _ = fs::remove_dir(&linked);
            assert_eq!(
                crate::errors::expected(error.unwrap_err()).code,
                "loader.switchBackupLinks"
            );
            assert!(backup_files(&state, &registered.id).is_empty());
        }
    }

    #[test]
    fn u7_backup_space_estimate_and_free_space_check() {
        let files = [
            FileRecord { relative: "saves/world/level.dat".into(), size: 100 * MIB, sha256: String::new() },
            FileRecord { relative: "mods/create.jar".into(), size: 20 * MIB, sha256: String::new() },
        ];
        let needed = backup_space_needed(&files, 4096);
        assert!(needed >= 120 * MIB + BACKUP_SPACE_RESERVE, "content plus the reserve");
        assert!(needed < 130 * MIB + BACKUP_SPACE_RESERVE, "a bounded overhead");
        assert!(require_backup_space(needed, None).is_ok(), "an unknown free space does not refuse");
        assert!(require_backup_space(needed, Some(needed)).is_ok());
        let refused = require_backup_space(needed, Some(needed - 1)).unwrap_err();
        assert_eq!(
            backup_space_shortfall(&refused),
            Some((needed.div_ceil(MIB), (needed - 1) / MIB))
        );
        #[cfg(windows)]
        assert!(available_space(Path::new(env!("CARGO_MANIFEST_DIR"))).is_some_and(|free| free > 0));
        // The automatic backup reads the real free space; the manual one, which
        // the user asked for, does not refuse on an estimate.
        let source = crate::storage::executable_source(include_str!("instances.rs"));
        let body = |name: &str| {
            let (_, rest) = source.split_once(name).expect(name);
            rest.split_once("\n}").expect(name).0.to_owned()
        };
        assert!(body("async fn backup_before_loader_change(")
            .contains("loader_switch_backup(&state, &value, &available_space)"));
        assert!(body("fn loader_switch_backup(").contains("write_backup(state, value, true, free_space)"));
        assert!(body("pub(crate) fn backup_inner(").contains("write_backup(state, value, false, &|_| None)"));
    }

    #[test]
    fn reinstalling_an_inherited_loader_keeps_the_child_profile() {
        let runtime = runtime();
        for (parent, loader, build, requested, recorded) in [
            ("1.20.4-OptiFine_HD_U_I7", "optifine", "HD_U_I7", "HD_U_I7", "HD_U_I7"),
            ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "0.15.11", "0.15.11"),
            ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "latest", "0.15.11"),
            ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "latest", ""),
        ] {
            let (_holder, root, _, state) = conversion_fixture("managed", "1.20.4");
            let state = Arc::new(state);
            let folder = root.join("versions/Custom");
            let path = folder.join("Custom.json");
            fs::create_dir_all(&folder).unwrap();
            fs::create_dir_all(root.join("versions").join(parent)).unwrap();
            fs::write(root.join(format!("versions/{parent}/{parent}.json")), json!({
                "id": parent, "inheritsFrom": "1.20.4", "mainClass": "loader.Main", "libraries": [],
                "launcherMetadata": { "loader": loader, "loaderVersion": build }
            }).to_string()).unwrap();
            let original = json!({
                "id": "Custom", "inheritsFrom": parent, "arguments": { "jvm": ["-Dcustom=true"] }
            }).to_string();
            fs::write(&path, &original).unwrap();
            let child = register(&state, build_version_instance(
                "Custom", "Custom", &folder, &root.to_string_lossy(), loader, recorded,
            ).unwrap()).unwrap();
            let change = runtime.block_on(run_loader_switch(
                &state, &child, LoaderSwitchBackup::Required, loader, requested, async {
                    if requested == build {
                        assert!(backup_files(&state, &child.id).is_empty());
                    }
                    Ok((parent.into(), loader.into(), build.into()))
                },
            )).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), original, "{loader} {requested}");
            assert_eq!(change.instance.loader_version, build);
            assert!(change.backup_id.is_none());
            assert!(backup_files(&state, &child.id).is_empty());
        }
    }

    /// `versions/<id>/<id>.json` in `root`.
    fn write_version(root: &Path, profile: &Value) -> PathBuf {
        let id = profile["id"].as_str().unwrap();
        let folder = root.join("versions").join(id);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(format!("{id}.json")), serde_json::to_vec_pretty(profile).unwrap()).unwrap();
        folder
    }

    #[test]
    fn reinstalling_an_embedded_loader_keeps_the_child_and_every_backup() {
        for (id, loader, build, library) in [
            ("1.20.4-OptiFine_HD_U_I7", "optifine", "HD_U_I7", "optifine:OptiFine:1.20.4_HD_U_I7"),
            ("fabric-loader-0.15.11-1.20.4", "fabric", "0.15.11", "net.fabricmc:fabric-loader:0.15.11"),
        ] {
            let (_holder, root, _, state) = conversion_fixture("managed", "1.20.4");
            let state = Arc::new(state);
            let installed = json!({
                "id": id, "inheritsFrom": "1.20.4", "mainClass": "loader.Main", "libraries": [{ "name": library }],
                "launcherMetadata": { "loader": loader, "loaderVersion": build }
            });
            write_version(&root, &installed);
            let mut own = installed.clone();
            own["id"] = "Custom".into();
            own["arguments"] = json!({ "jvm": ["-Dcustom=true"] });
            let folder = write_version(&root, &own);
            let path = folder.join("Custom.json");
            let original = fs::read(&path).unwrap();
            let child = register(&state, build_version_instance(
                "Custom", "Custom", &folder, &root.to_string_lossy(), loader, build,
            ).unwrap()).unwrap();
            for day in 1..=2 {
                dated_switch_backup(&state, &child, &format!("2026-01-0{day}T00:00:00+00:00"));
            }
            let kept = backup_files(&state, &child.id);
            let repair = |install: Value| runtime().block_on(run_loader_switch(
                &state, &child, LoaderSwitchBackup::Required, loader, build, async {
                    assert_eq!(backup_files(&state, &child.id), kept, "a repair takes no backup");
                    write_version(&root, &install);
                    Ok((id.into(), loader.into(), build.into()))
                },
            )).unwrap();
            for _ in 0..2 {
                assert!(repair(installed.clone()).backup_id.is_none());
                assert_eq!(fs::read(&path).unwrap(), original, "{loader}");
            }
            assert_eq!(backup_files(&state, &child.id), kept, "{loader}");

            // The loader's own files follow the repair, the player's options stay.
            let mut repaired = installed.clone();
            repaired["libraries"] = json!([{ "name": library, "sha1": "a" }, { "name": "loader:helper:1" }]);
            assert!(repair(repaired.clone()).backup_id.is_none());
            own["libraries"] = repaired["libraries"].clone();
            assert_eq!(serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(), own, "{loader}");
            assert_eq!(backup_files(&state, &child.id), kept, "{loader}");
        }
    }

    #[test]
    fn follow_c17_scan_repairs_the_build_inherited_from_a_replaced_parent() {
        let (_holder, root, _, state) = conversion_fixture("managed", "1.21.1");
        let state = Arc::new(state);
        let parent = |build: &str| json!({
            "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
            "libraries": [{ "name": format!("net.fabricmc:fabric-loader:{build}") }]
        });
        write_version(&root, &parent("0.15.11"));
        let folder = write_version(&root, &json!({ "id": "Custom", "inheritsFrom": "fabric-loader-0.16.9-1.21.1" }));
        let original = fs::read(folder.join("Custom.json")).unwrap();
        let child = register(&state, build_version_instance(
            "Custom", "Custom", &folder, &root.to_string_lossy(), "fabric", "0.15.11",
        ).unwrap()).unwrap();
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime().block_on(run_loader_switch(
                &state, &child, LoaderSwitchBackup::Required, "fabric", "0.16.9", async {
                    write_version(&root, &parent("0.16.9"));
                    panic!("exit before the installer returns");
                },
            ))
        }));
        assert!(interrupted.is_err());
        assert_eq!(current(&state, &child.id).loader_version, "0.15.11");
        assert_eq!(effective_loader(&child).unwrap().build, "0.16.9");
        sync_version_instances(&state).unwrap();
        assert_eq!(current(&state, &child.id).loader_version, "0.16.9");
        assert_eq!(fs::read(folder.join("Custom.json")).unwrap(), original);
        assert_eq!(backup_files(&state, &child.id).len(), 1);
    }

    #[test]
    fn a_parent_replaced_in_place_keeps_the_switch_backup() {
        let (_holder, root, _, state) = conversion_fixture("managed", "1.21.1");
        let state = Arc::new(state);
        let parent = |build: &str| json!({
            "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
            "libraries": [{ "name": format!("net.fabricmc:fabric-loader:{build}") }]
        });
        write_version(&root, &parent("0.15.11"));
        let folder = write_version(&root, &json!({ "id": "Custom", "inheritsFrom": "fabric-loader-0.16.9-1.21.1" }));
        let original = fs::read(folder.join("Custom.json")).unwrap();
        let child = register(&state, build_version_instance(
            "Custom", "Custom", &folder, &root.to_string_lossy(), "fabric", "0.15.11",
        ).unwrap()).unwrap();
        let change = runtime().block_on(run_loader_switch(
            &state, &child, LoaderSwitchBackup::Required, "fabric", "0.16.9", async {
                write_version(&root, &parent("0.16.9"));
                fabric_install()
            },
        )).unwrap();
        let backup = change.backup_id.expect("the instance runs another build now");
        assert_eq!(backup_files(&state, &child.id), [format!("{backup}.zip")]);
        assert_eq!(fs::read(folder.join("Custom.json")).unwrap(), original);
        assert_eq!(change.instance.loader_version, "0.16.9");
    }

    #[test]
    fn a_stale_loader_registration_cannot_discard_a_changed_child_backup() {
        let (_holder, root, _, state) = conversion_fixture("managed", "1.21.1");
        let state = Arc::new(state);
        let folder = root.join("versions/Custom");
        let path = folder.join("Custom.json");
        fs::create_dir_all(&folder).unwrap();
        fs::write(&path, br#"{"id":"Custom","inheritsFrom":"1.21.1","custom":true}"#).unwrap();
        let child = register(&state, build_version_instance(
            "Custom", "Custom", &folder, &root.to_string_lossy(), "fabric", "0.16.9",
        ).unwrap()).unwrap();
        let change = runtime().block_on(run_loader_switch(
            &state, &child, LoaderSwitchBackup::Required, "fabric", "0.16.9", async {
                let id = "fabric-loader-0.16.9-1.21.1";
                fs::create_dir_all(root.join("versions").join(id)).unwrap();
                fs::write(root.join(format!("versions/{id}/{id}.json")), json!({
                    "id": id, "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
                    "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
                }).to_string()).unwrap();
                fabric_install()
            },
        )).unwrap();
        let updated: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(updated["mainClass"], "loader.Main");
        let backup = change.backup_id.expect("replacing the child keeps its backup");
        assert_eq!(backup_files(&state, &child.id), [format!("{backup}.zip")]);
    }

    #[test]
    fn u7_reinstalling_the_same_loader_and_version_needs_no_backup() {
        let with = |loader: &str, version: &str| Instance {
            loader: loader.into(),
            loader_version: version.into(),
            ..Instance::default()
        };
        let fabric = with("fabric", "0.16.9");
        assert!(!loader_switch_needs_backup(&fabric, "fabric", "0.16.9"));
        assert!(!loader_switch_needs_backup(&fabric, " Fabric ", " 0.16.9 "));
        for (loader, version) in [
            ("fabric", "0.16.10"),
            ("fabric", "latest"),
            ("fabric", ""),
            ("forge", "0.16.9"),
            ("vanilla", ""),
        ] {
            assert!(loader_switch_needs_backup(&fabric, loader, version), "{loader} {version}");
        }
        let vanilla = with("", "");
        assert!(!loader_switch_needs_backup(&vanilla, "vanilla", ""));
        assert!(loader_switch_needs_backup(&vanilla, "optifine", "HD_U_I7"));
        let optifine = with("optifine", "HD_U_I7");
        assert!(!loader_switch_needs_backup(&optifine, "optifine", "HD_U_I7"));
        assert!(loader_switch_needs_backup(&optifine, "optifine", "HD_U_J1"));
    }

    #[test]
    fn a_switch_to_unsupported_forge_is_refused_before_backup() {
        let root = fixture_folder("loader-switch-unsupported");
        let directory = root.path().join("game/instances/survival");
        fs::create_dir_all(&directory).unwrap();
        for (game, build) in [("1.6.4", None), ("1.7.10", Some(" 10.13.0.1208 "))] {
            let current = build_instance("Survival", game, &directory, "vanilla", "").unwrap();
            let state = fixture_state(root.path(), &current);
            let Err(error) = plan_loader_switch(&state, &current.id, "Forge", build.map(str::to_owned)) else {
                panic!("unsupported Forge was accepted for {game}");
            };
            assert_eq!(error.code, "loader.buildUnsupported");
            assert!(backup_files(&state, &current.id).is_empty());
        }
    }

    #[test]
    fn u7_a_loader_switch_to_optifine_is_refused_before_it_starts() {
        let (_root, state, registered) = loader_switch_fixture("loader-switch-optifine");
        for loader in ["optifine", " OptiFine "] {
            let Err(error) = plan_loader_switch(&state, &registered.id, loader, Some("HD_U_I7".into())) else {
                panic!("{loader} was accepted");
            };
            assert_eq!(error.code, "loader.optifineOnlineUnavailable", "{loader}");
            // The assistant's entry point flattens the error to this text.
            assert_eq!(error.detail.as_deref(), Some(crate::loaders::OPTIFINE_ONLINE_UNAVAILABLE));
        }
        assert!(backup_files(&state, &registered.id).is_empty());
        let plan = plan_loader_switch(&state, &registered.id, "Forge", Some(" 52.0.10 ".into()))
            .map_err(|error| error.code)
            .unwrap();
        assert_eq!(plan.target_loader, "forge");
        assert_eq!(plan.game_version, "1.21.1");
        assert_eq!(plan.requested_version, "52.0.10");
    }

    #[test]
    fn u7_a_loader_switch_backs_up_before_its_install_starts() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_root, state, registered) = loader_switch_fixture("loader-switch-order");
        let runtime = runtime();

        // The install starts only once the backup is on disk, while the
        // registration still names the old loader.
        let started = AtomicBool::new(false);
        let change = runtime
            .block_on(run_loader_switch(
                &state,
                &registered,
                LoaderSwitchBackup::Required,
                "forge",
                "52.0.10",
                async {
                    started.store(true, Ordering::SeqCst);
                    let files = backup_files(&state, &registered.id);
                    assert!(files.len() == 1 && files[0].ends_with(".zip"), "{files:?}");
                    assert_eq!(current(&state, &registered.id).loader, "fabric");
                    forge_install()
                },
            ))
            .unwrap();
        assert!(started.load(Ordering::SeqCst));
        let backup_id = change.backup_id.expect("the switch names its backup");
        assert_eq!(backup_files(&state, &registered.id), vec![format!("{backup_id}.zip")]);
        assert_eq!(current(&state, &registered.id).version_id, "1.21.1-forge-52.0.10");

        // Reinstalling the loader and version it now has takes no backup.
        let forge = current(&state, &registered.id);
        let change = runtime
            .block_on(run_loader_switch(
                &state,
                &forge,
                LoaderSwitchBackup::Required,
                "forge",
                "52.0.10",
                async { forge_install() },
            ))
            .unwrap();
        assert_eq!(change.backup_id, None);
        assert_eq!(backup_files(&state, &registered.id).len(), 1);

        // A refused backup ends the switch before its install starts, so
        // nothing is downloaded or run, and the old loader stays recorded.
        let fabric = || Ok(("fabric-loader-0.16.9-1.21.1".to_owned(), "fabric".to_owned(), "0.16.9".to_owned()));
        let folder = backup_folder(&state, &registered.id).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        fs::write(&folder, b"not a directory").unwrap();
        let started = AtomicBool::new(false);
        let error = runtime
            .block_on(run_loader_switch(
                &state,
                &forge,
                LoaderSwitchBackup::Required,
                "fabric",
                "0.16.9",
                async {
                    started.store(true, Ordering::SeqCst);
                    fabric()
                },
            ))
            .unwrap_err();
        assert!(!started.load(Ordering::SeqCst), "the install never started");
        assert_eq!(crate::errors::expected(error).code, "loader.switchBackupFailed");
        assert_eq!(current(&state, &registered.id).loader, "forge");

        // The user's explicit second choice switches without one.
        let change = runtime
            .block_on(run_loader_switch(
                &state,
                &forge,
                LoaderSwitchBackup::SkippedByUser,
                "fabric",
                "0.16.9",
                async { fabric() },
            ))
            .unwrap();
        assert_eq!(change.backup_id, None);
        assert_eq!(change.instance.loader, "fabric");
        fs::remove_file(&folder).unwrap();

        // A Cancel pressed during the backup also ends it before the install.
        let task = state
            .control
            .begin_with_display("loader", "1.21.1", "更换实例加载器 Survival", "Survival")
            .unwrap();
        state.control.cancel(&task);
        let started = AtomicBool::new(false);
        let error = runtime
            .block_on(run_loader_switch(
                &state,
                &change.instance,
                LoaderSwitchBackup::Required,
                "forge",
                "52.0.10",
                async {
                    started.store(true, Ordering::SeqCst);
                    forge_install()
                },
            ))
            .unwrap_err();
        state.control.finish(&task, Some(crate::downloads::CANCELLED));
        assert!(!started.load(Ordering::SeqCst));
        assert_eq!(crate::errors::expected(error).code, "download.cancelled");
        assert_eq!(current(&state, &registered.id).loader, "fabric");
        assert!(backup_files(&state, &registered.id).is_empty());
    }

    #[test]
    fn u7_only_the_window_can_skip_the_backup() {
        assert_eq!(LoaderSwitchBackup::from_window(None), LoaderSwitchBackup::Required);
        assert_eq!(LoaderSwitchBackup::from_window(Some(false)), LoaderSwitchBackup::Required);
        assert_eq!(LoaderSwitchBackup::from_window(Some(true)), LoaderSwitchBackup::SkippedByUser);

        let source = crate::storage::executable_source(include_str!("instances.rs"));
        let (production, _) = source.split_once("#[cfg(test)]\nmod tests {").unwrap();
        let body = |name: &str| {
            let (_, rest) = production.split_once(name).expect(name);
            rest.split_once("\n}").expect(name).0.to_owned()
        };
        // The backup, the install and the metadata write happen in one place.
        // Its helpers are private, so no caller can record a switch without it.
        for (call, count) in [
            ("apply_instance_loader_update(", 2),
            ("record_loader_change(", 2),
            ("backup_before_loader_change(", 2),
            ("run_loader_switch(", 2),
        ] {
            assert_eq!(production.matches(call).count(), count, "{call}");
        }
        assert!(body("async fn record_loader_change(").contains("apply_instance_loader_update("));
        let run = body("pub(crate) async fn run_loader_switch(");
        let backup = run.find("backup_before_loader_change(state, current)").unwrap();
        assert!(backup < run.find("install.await").unwrap());
        let switch = body("async fn switch_instance_loader(");
        assert!(switch.contains("run_loader_switch(") && !switch.contains("install.await"));

        // The assistant and MCP entry point always takes the backup; only the
        // window's command passes the user's choice to skip it.
        let assistant = body("pub(crate) async fn change_instance_loader_for_state(");
        assert!(assistant.contains("switch_instance_loader(app, state, plan, LoaderSwitchBackup::Required)"));
        assert!(!assistant.contains("SkippedByUser") && !assistant.contains("from_window"));
        let window = body("pub async fn change_instance_loader(");
        assert!(window.contains("let backup = LoaderSwitchBackup::from_window(skip_backup);"));
        assert!(window.contains("switch_instance_loader(&app, state.inner(), plan, backup)"));
        assert!(body("pub(crate) fn plan_loader_switch(").contains("crate::loaders::refuse_online_optifine(&target_loader)?"));
    }

    #[test]
    fn u7_an_optifine_import_backs_up_through_the_same_switch() {
        // The OptiFine import into an instance hands its install, unstarted,
        // to the same switch, with the window's choice; only a new version
        // (no instance) awaits it directly.
        let loaders = crate::storage::executable_source(include_str!("loaders.rs"));
        let (_, import) = loaders.split_once("pub async fn install_optifine_installer(").unwrap();
        let (import, _) = import.split_once("\n}").unwrap();
        let switch = import.find("crate::instances::run_loader_switch(").unwrap();
        assert!(import[switch..].contains("crate::instances::LoaderSwitchBackup::from_window(skip_backup),"));
        let patch = import.find("install_optifine_from_jar(").unwrap();
        let no_instance = import.find("let Some(current) = current_instance.as_ref() else {").unwrap();
        let awaits = import.match_indices("install.await").map(|(at, _)| at).collect::<Vec<_>>();
        assert_eq!(awaits.len(), 2, "{awaits:?}");
        assert!(patch < no_instance && no_instance < awaits[0] && awaits[0] < switch && switch < awaits[1]);
    }

    fn conversion_fixture(name: &str, version: &str) -> (StagingDirectory, PathBuf, PathBuf, LauncherState) {
        let holder = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/conversion-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let root = holder.path().join("game");
        std::fs::create_dir_all(root.join("versions").join(version)).unwrap();
        std::fs::write(
            root.join("versions").join(version).join(format!("{version}.json")),
            json!({ "id": version, "type": "release", "mainClass": "net.minecraft.client.main.Main" }).to_string(),
        ).unwrap();
        std::fs::write(
            root.join("versions").join(version).join(format!("{version}.jar")),
            b"client jar",
        ).unwrap();
        let source = root.join("instances").join(name);
        std::fs::create_dir_all(source.join("mods")).unwrap();
        std::fs::create_dir_all(source.join("saves/World")).unwrap();
        std::fs::write(source.join("mods/sodium.jar"), b"mod").unwrap();
        std::fs::write(source.join("saves/World/level.dat"), b"level").unwrap();
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            Persisted {
                config,
                instances: vec![Instance {
                    id: name.into(),
                    name: "Legacy Pack".into(),
                    version_id: version.into(),
                    game_directory: source.to_string_lossy().into_owned(),
                    kind: "managed".into(),
                    loader: "vanilla".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        (holder, root, source, state)
    }

    fn conversion_journal(
        instance_id: &str,
        source: &Path,
        target: &Path,
        name: &str,
        phase: &str,
    ) -> ConversionJournal {
        ConversionJournal {
            instance_id: instance_id.into(),
            source: source.to_string_lossy().into_owned(),
            target: target.to_string_lossy().into_owned(),
            name: name.into(),
            game_version: "1.21.1".into(),
            installed_id: "1.21.1".into(),
            loader: "vanilla".into(),
            loader_version: String::new(),
            phase: phase.into(),
            backup_id: String::new(),
            game_folder: String::new(),
            validated: false,
            profile_sha256: None,
        }
    }

    #[test]
    fn c07_conversion_rechecks_the_destination_after_staging() {
        let (_holder, root, source, state) = conversion_fixture("legacy", "1.21.1");
        blocking(&runtime(), move || {
            let result = convert_managed_instance_using(&state, "legacy", Some("Pack"), |dir, name, bytes| {
                crate::commands::write_instance_profile_bytes(dir, name, bytes)?;
                let folder = backup_folder(&state, "other")?;
                fs::create_dir_all(&folder).unwrap();
                let parked = Instance {
                    id: "other".into(),
                    game_directory: root.join("versions/Pack").to_string_lossy().into_owned(),
                    ..Default::default()
                };
                write_intent(&folder, &RestoreIntent {
                    token: Uuid::new_v4(),
                    kind: RestoreKind::PackUpdate,
                    before: parked.clone(),
                    after: parked,
                    original: None,
                    selected: RestoreIdentity { id: Uuid::new_v4(), manifest_sha256: "0".repeat(64) },
                })
            });
            assert_eq!(result.unwrap_err(), crate::errors::RESTORE_PENDING);
            assert!(source.join("mods/sodium.jar").is_file());
            assert!(!root.join("versions/Pack").exists());
            assert!(read_conversion_journal(&state, "legacy").unwrap().is_none());
        });
    }

    #[test]
    fn conversion_partial_profile_never_blocks_the_original() {
        let (_holder, root, source, state) = conversion_fixture("partial", "1.21.1");
        blocking(&runtime(), move || {
            let error = convert_managed_instance_using(&state, "partial", Some("Pack"), |dir, name, bytes| {
                fs::write(dir.join(format!("{name}.json")), &bytes[..4]).unwrap();
                Err("disk full".into())
            }).unwrap_err();
            assert!(error.contains("disk full"));
            assert!(!root.join("versions/Pack/Pack.json").exists());
            recover_pending_conversions(&state);
            require_no_pending_restore(&state, "partial").unwrap();
            assert!(!root.join("versions/Pack").exists());
            assert!(source.join("saves/World/level.dat").is_file());
            convert_managed_instance_inner(&state, "partial", Some("Pack")).unwrap();
        });
    }

    #[test]
    fn conversion_rejects_reserved_source_entries_before_journaling() {
        blocking(&runtime(), move || {
            for reserved in ["pack.JSON", "Pack.jar", ".voxelight-client/Pack.jar", "Pack.json.backup-1327d38c-e5a9-4e36-a787-29e312364222"] {
                let (_holder, root, source, state) = conversion_fixture("conflict", "1.21.1");
                let path = source.join(reserved);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, b"user file").unwrap();
                let before = collect_files(&source).unwrap();
                let error = convert_managed_instance_inner(&state, "conflict", Some("Pack")).unwrap_err();
                assert!(error.contains(reserved), "{error}");
                let error = crate::errors::expected(error);
                assert_eq!(error.code, "instance.conversionConflict");
                assert_eq!(error.params["file"], reserved);
                assert!(read_conversion_journal(&state, "conflict").unwrap().is_none());
                assert!(!root.join("versions/Pack").exists());
                assert_eq!(collect_files(&source).unwrap(), before);
            }
        });
    }

    #[test]
    fn conversion_rejects_a_directory_named_like_the_generated_profile() {
        let (_holder, root, source, state) = conversion_fixture("directory", "1.21.1");
        fs::create_dir(source.join("Legacy Pack.json")).unwrap();
        blocking(&runtime(), move || {
            let error = convert_managed_instance_inner(&state, "directory", None).unwrap_err();
            assert!(error.contains("Legacy Pack.json"));
            assert!(read_conversion_journal(&state, "directory").unwrap().is_none());
            assert!(!root.join("versions/Legacy Pack").exists());
            assert!(source.join("mods/sodium.jar").is_file());
        });
    }

    #[test]
    fn conversion_recovery_takes_the_operation_lock_before_reading() {
        let (_holder, _, _, state) = conversion_fixture("busy", "1.21.1");
        fs::write(conversion_journal_path(&state, "busy").unwrap(), b"invalid").unwrap();
        let _guard = state.operation.try_lock().unwrap();
        assert_eq!(recover_conversion_inner(&state, "busy").unwrap_err(),
            "已有安装或启动准备任务运行，请等待完成");
    }

    #[test]
    fn stale_prepared_conversion_cannot_remove_a_registered_version() {
        let (_holder, root, source, state) = conversion_fixture("registered", "1.21.1");
        let target = root.join("versions/Converted");
        crate::commands::write_instance_profile(&state, &root, "Converted", "1.21.1", "1.21.1", "vanilla").unwrap();
        let journal = conversion_journal("registered", &source, &target, "Converted", "prepared");
        write_conversion_journal(&state, &journal).unwrap();
        state.update(|data| {
            let registered = &mut data.instances[0];
            registered.kind = "version".into();
            registered.version_id = journal.name.clone();
            registered.game_directory = journal.target.clone();
            registered.game_folder = root.to_string_lossy().into_owned();
            Ok(())
        }).unwrap();
        let _ = recover_conversion_inner(&state, "registered");
        assert!(target.join("Converted.json").is_file());
    }

    #[test]
    fn conversion_retry_finishes_the_original_move_before_choosing_a_name() {
        let (_holder, root, source, state) = conversion_fixture("retry", "1.21.1");
        let target = root.join("versions/First");
        fs::create_dir_all(source.join(".launcher-temp")).unwrap();
        fs::write(source.join(".launcher-temp/user"), b"keep").unwrap();
        crate::commands::write_instance_profile(&state, &root, "First", "1.21.1", "1.21.1", "vanilla").unwrap();
        fs::rename(source.join("saves"), target.join("saves")).unwrap();
        let mut journal = conversion_journal("retry", &source, &target, "First", "moving");
        journal.validated = true;
        write_conversion_journal(&state, &journal).unwrap();
        let state = Arc::new(state);
        let worker = state.clone();
        let recovered = blocking(&runtime(), move || convert_managed_instance_inner(&worker, "retry", None)).unwrap();
        assert_eq!(recovered.version_id, "First");
        assert!(target.join("saves/World/level.dat").is_file());
        assert!(target.join("mods/sodium.jar").is_file());
        assert_eq!(fs::read(target.join(".launcher-temp/user")).unwrap(), b"keep");
        assert!(read_conversion_journal(&state, "retry").unwrap().is_none());
    }

    #[test]
    fn a_taken_full_length_name_stays_within_the_folder_rules() {
        let (_holder, root, _source, state) = conversion_fixture("long", "1.21.1");
        let name = "a".repeat(64);
        fs::create_dir_all(root.join("versions").join(&name)).unwrap();
        let mut current = state.snapshot().unwrap().instances.remove(0);
        current.name = name.clone();
        let chosen = conversion_target_name(&root, &current, "1.21.1", None).unwrap();
        assert_eq!(chosen, format!("{}-2", "a".repeat(62)));
        assert!(crate::commands::validate_version_folder_name(&chosen).is_ok());
    }

    #[test]
    fn pending_operations_refuse_manual_backups_and_personal_exports() {
        let (_holder, root, source, state) = conversion_fixture("unfinished", "1.21.1");
        let state = Arc::new(state);
        let journal = conversion_journal("unfinished", &source, &root.join("versions/Pack"), "Pack", "moving");
        write_conversion_journal(&state, &journal).unwrap();
        let runtime = runtime();
        for pending in [crate::errors::CONVERSION_PENDING, crate::errors::RESTORE_PENDING] {
            let worker = state.clone();
            let output = root.join("export.zip");
            let manual = runtime.block_on(backup_instance_for_state(&state, "unfinished".into()));
            let export = blocking(&runtime, move || export_zip_inner(&worker, "unfinished", output.to_str().unwrap()));
            assert_eq!((manual.err(), export.err()), (Some(pending.into()), Some(pending.into())));
            assert!(!root.join("export.zip").exists());
            assert!(!backup_files(&state, "unfinished").iter().any(|name| name.ends_with(".zip")));
            clear_conversion_journal(&state, "unfinished").unwrap();
            let folder = backup_folder(&state, "unfinished").unwrap();
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(RESTORE_INTENT), b"unfinished").unwrap();
        }
    }

    #[test]
    fn pending_conversion_excludes_the_target_from_scans_and_registration() {
        let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
        let target = root.join("versions/First");
        crate::commands::write_instance_profile(&state, &root, "First", "1.21.1", "1.21.1", "vanilla").unwrap();
        let journal = conversion_journal("original", &source, &target, "First", "moving");
        write_conversion_journal(&state, &journal).unwrap();
        let report = sync_version_instances_reporting(&state).unwrap();
        assert!(!state.snapshot().unwrap().instances.iter().any(|item| item.version_id == "First"));
        assert!(!report.active_versions.iter().any(|item| item.id == "First"));
        assert!(report.active_versions.iter().any(|item| item.id == "1.21.1"));
        let alias = build_version_instance("First", "first", &target, root.to_str().unwrap(), "vanilla", "").unwrap();
        assert_eq!(register_version_instance(&state, alias).unwrap_err(), crate::errors::CONVERSION_PENDING);
    }

    #[test]
    fn pending_conversion_blocks_version_only_launch_and_resource_writes() {
        let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
        let journal = conversion_journal("original", &source, &root.join("versions/First"), "First", "prepared");
        write_conversion_journal(&state, &journal).unwrap();
        for isolated in [true, false] {
            state.update(|data| { data.config.version_isolation = isolated; Ok(()) }).unwrap();
            let launch = runtime().block_on(async {
                let task = state.control.reserve_launch("First", None).unwrap();
                crate::minecraft::with_launch_preparation(&state, &task, "First", None, |_| async { Ok(()) }).await
            });
            assert_eq!(launch.unwrap_err(), crate::errors::CONVERSION_PENDING);
            let write = crate::resources::require_resource_stopped(&state, "first", None).unwrap_err();
            assert_eq!(write.code, "instance.conversionPending");
        }
    }

    #[test]
    fn an_unreadable_conversion_record_blocks_only_its_own_instance() {
        let (_holder, _root, _source, state) = conversion_fixture("damaged", "1.21.1");
        let other = state.update(|data| {
            let mut other = data.instances[0].clone();
            other.id = "other".into();
            other.game_directory = format!("{}-other", other.game_directory);
            data.instances.push(other.clone());
            Ok(other)
        }).unwrap();
        fs::write(conversion_journal_path(&state, "damaged").unwrap(), b"{").unwrap();
        assert_eq!(require_no_pending_restore(&state, "damaged").unwrap_err(), crate::errors::CONVERSION_PENDING);
        require_no_pending_restore(&state, &other.id).unwrap();
        sync_version_instances(&state).unwrap();
    }

    #[test]
    fn a_complete_version_does_not_depend_on_the_jar_it_was_copied_from() {
        let (_holder, root, _source, _state) = conversion_fixture("complete", "1.21.1");
        let write = |name: &str, profile: Value| {
            fs::create_dir_all(root.join("versions").join(name)).unwrap();
            fs::write(root.join(format!("versions/{name}/{name}.json")), profile.to_string()).unwrap();
        };
        write("Complete", json!({
            "id": "Complete", "jar": "1.21.1", "clientVersion": "1.21.1", "mainClass": "loader.Main", "libraries": [],
            "assetIndex": { "id": "17" },
            "arguments": { "game": ["--username", "${auth_player_name}"] }
        }));
        write("Child", json!({ "id": "Child", "jar": "1.21.1" }));
        assert_eq!(version_dependants(&root, "1.21.1").unwrap(), ["Child"]);
    }

    #[cfg(windows)]
    #[test]
    fn a_linked_version_folder_counts_as_a_dependant() {
        let (holder, root, _source, _state) = conversion_fixture("linked", "1.21.1");
        let real = holder.path().join("elsewhere");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("Child.json"), br#"{"id":"Child","inheritsFrom":"1.21.1"}"#).unwrap();
        junction(&root.join("versions/Child"), &real);
        assert_eq!(version_dependants(&root, "1.21.1").unwrap(), ["Child"]);
    }

    #[test]
    fn pending_conversion_reserves_the_folder_before_publication() {
        let (_holder, root, source, state) = conversion_fixture("reserved", "1.21.1");
        let target = root.join("versions/First");
        let journal = conversion_journal("reserved", &source, &target, "First", "prepared");
        write_conversion_journal(&state, &journal).unwrap();
        let result = crate::commands::create_instance_from_version_impl(
            &state, Some("First".into()), "1.21.1".into(), None,
        );
        assert_eq!(result.unwrap_err(), crate::errors::CONVERSION_PENDING);
        assert!(!target.exists());
    }

    #[test]
    fn pending_conversion_blocks_version_only_world_changes() {
        let (_holder, root, source, state) = conversion_fixture("reserved", "1.21.1");
        let target = root.join("versions/First");
        let journal = conversion_journal("reserved", &source, &target, "First", "moving");
        write_conversion_journal(&state, &journal).unwrap();
        state.update(|data| { data.config.version_isolation = true; Ok(()) }).unwrap();
        let result = runtime().block_on(crate::content::toggle_world_datapack_for_state(
            &Arc::new(state), "First".into(), None, "World".into(), "file.zip".into(),
        ));
        assert_eq!(result.unwrap_err(), crate::errors::CONVERSION_PENDING);
    }

    #[test]
    fn pending_conversion_blocks_an_existing_alias_and_waits_for_its_game() {
        let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
        let target = root.join("versions/First");
        crate::commands::write_instance_profile(&state, &root, "First", "1.21.1", "1.21.1", "vanilla").unwrap();
        let mut journal = conversion_journal("original", &source, &target, "First", "moving");
        journal.validated = true;
        let alias = build_version_instance("First", "First", &target, root.to_str().unwrap(), "vanilla", "").unwrap();
        register_version_instance(&state, alias.clone()).unwrap();
        write_conversion_journal(&state, &journal).unwrap();
        assert_eq!(require_no_pending_restore(&state, &alias.id).unwrap_err(), crate::errors::CONVERSION_PENDING);
        state.games.fixture_running_directory(&target, Some(&alias.id));
        assert!(recover_conversion_inner(&state, "original").is_err());
        assert!(convert_managed_instance_inner(&state, "original", None).is_err());
        assert!(source.join("saves/World/level.dat").is_file());
    }

    #[test]
    fn pending_conversion_blocks_launch_edits_and_deletion() {
        let (_holder, root, source, state) = conversion_fixture("pending", "1.21.1");
        let journal = conversion_journal("pending", &source, &root.join("versions/First"), "First", "moving");
        write_conversion_journal(&state, &journal).unwrap();
        assert!(require_no_pending_restore(&state, "pending").is_err());
        assert!(crate::commands::delete_instance_inner(&state, "pending", true, true).is_err());
        assert!(source.join("saves/World/level.dat").exists());
    }

    #[test]
    fn legacy_conversion_preserves_an_unverified_jar() {
        let (_holder, root, source, state) = conversion_fixture("original", "1.21.1");
        let target = root.join("versions/First");
        crate::commands::write_instance_profile(&state, &root, "First", "1.21.1", "1.21.1", "vanilla").unwrap();
        let journal = conversion_journal("original", &source, &target, "First", "prepared");
        write_conversion_journal(&state, &journal).unwrap();
        fs::write(target.join("First.jar"), b"user copy").unwrap();
        recover_pending_conversions(&state);
        assert_eq!(fs::read(target.join("First.jar")).unwrap(), b"user copy");
        assert!(conversion_journal_path(&state, "original").unwrap().is_file());
        fs::remove_file(target.join("First.jar")).unwrap();
        recover_conversion_inner(&state, "original").unwrap();
        assert!(!target.exists());
    }

    #[test]
    fn prepared_conversion_recognizes_the_hash_before_ownership_is_saved() {
        let (_holder, root, source, state) = conversion_fixture("published", "1.21.1");
        let target = root.join("versions/First");
        let journal = conversion_journal("published", &source, &target, "First", "prepared");
        let bytes = serde_json::to_vec_pretty(&crate::commands::instance_profile_value(
            &root, "First", "1.21.1", "1.21.1", "vanilla").unwrap()).unwrap();
        let mut saved = serde_json::to_value(journal).unwrap();
        saved["profileSha256"] = json!(sha256_bytes(&bytes));
        fs::write(conversion_journal_path(&state, "published").unwrap(), saved.to_string()).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("First.json"), b"changed").unwrap();
        assert!(recover_conversion_inner(&state, "published").is_err());
        fs::write(target.join("First.json"), bytes).unwrap();
        fs::write(target.join("First.jar"), b"unrelated").unwrap();
        assert!(recover_conversion_inner(&state, "published").is_err());
        assert_eq!(fs::read(target.join("First.jar")).unwrap(), b"unrelated");
        fs::remove_file(target.join("First.jar")).unwrap();
        recover_conversion_inner(&state, "published").unwrap();
        assert!(!target.exists());
        assert!(source.join("saves/World/level.dat").is_file());
    }

    #[test]
    fn a_prepared_conversion_without_a_folder_only_clears_its_journal() {
        let (_holder, root, source, state) = conversion_fixture("prepared-empty", "1.21.1");
        let name = "Prepared Empty";
        let target = root.join("versions").join(name);
        let journal = conversion_journal("prepared-empty", &source, &target, name, "prepared");
        write_conversion_journal(&state, &journal).unwrap();
        let recovered = recover_conversion_inner(&state, "prepared-empty").unwrap();
        assert_eq!(recovered.kind, "managed");
        assert!(source.join("mods/sodium.jar").is_file());
        assert!(!target.exists());
        assert!(read_conversion_journal(&state, "prepared-empty").unwrap().is_none());

        // A crash after creating the folder but before writing its profile
        // leaves an empty folder; the prepared phase removes it.
        std::fs::create_dir_all(&target).unwrap();
        write_conversion_journal(&state, &journal).unwrap();
        let recovered = recover_conversion_inner(&state, "prepared-empty").unwrap();
        assert_eq!(recovered.kind, "managed");
        assert!(!target.exists());
        assert!(source.join("mods/sodium.jar").is_file());
        assert!(read_conversion_journal(&state, "prepared-empty").unwrap().is_none());
    }

    #[test]
    fn a_prepared_conversion_rolls_back_the_empty_folder_it_created() {
        let (_holder, root, source, state) = conversion_fixture("prepared-created", "1.21.1");
        let name = "Prepared Created";
        let target = root.join("versions").join(name);
        crate::commands::write_instance_profile(
            &state, &root, name, "1.21.1", "1.21.1", "vanilla",
        )
        .unwrap();
        assert!(target.join(format!("{name}.json")).is_file());
        let journal =
            conversion_journal("prepared-created", &source, &target, name, "prepared");
        write_conversion_journal(&state, &journal).unwrap();
        let recovered = recover_conversion_inner(&state, "prepared-created").unwrap();
        assert_eq!(recovered.kind, "managed", "the record never switched");
        assert!(!target.exists(), "the folder the prepared phase created is removed");
        assert!(source.join("mods/sodium.jar").is_file());
        assert!(read_conversion_journal(&state, "prepared-created").unwrap().is_none());
    }

    #[test]
    fn conversion_recovery_uses_the_journal_target_after_a_folder_switch() {
        let (holder, root, source, state) = conversion_fixture("switched", "1.21.1");
        let name = "Switched Pack";
        let target = root.join("versions").join(name);
        crate::commands::write_instance_profile(
            &state, &root, name, "1.21.1", "1.21.1", "vanilla",
        )
        .unwrap();
        std::fs::create_dir_all(target.join("mods")).unwrap();
        std::fs::rename(source.join("mods/sodium.jar"), target.join("mods/sodium.jar")).unwrap();
        // The user switches to another configured folder before the next start.
        let other = holder.path().join("other-game");
        std::fs::create_dir_all(other.join("versions")).unwrap();
        state
            .update(|data| {
                data.config.game_folders.push(crate::models::GameFolder {
                    path: other.to_string_lossy().into_owned(),
                    label: "Other".into(),
                    active: true,
                    ..Default::default()
                });
                data.config.game_directory = other.to_string_lossy().into_owned();
                data.config.normalize_game_folders();
                Ok(())
            })
            .unwrap();
        let journal = conversion_journal("switched", &source, &target, name, "moving");
        write_conversion_journal(&state, &journal).unwrap();
        let recovered = recover_conversion_inner(&state, "switched").unwrap();
        let expected_root = crate::instances::normalized_folder_identity(&root.to_string_lossy());
        assert_eq!(
            crate::instances::normalized_folder_identity(&recovered.game_folder),
            expected_root,
            "the record follows the journal target, not the now-active folder"
        );
        assert!(!source.exists());
        assert!(target.join("mods/sodium.jar").is_file());
        assert!(target.join("saves/World/level.dat").is_file());
        assert!(read_conversion_journal(&state, "switched").unwrap().is_none());
        assert_eq!(
            crate::instances::normalized_folder_identity(
                &state.snapshot().unwrap().config.game_directory
            ),
            crate::instances::normalized_folder_identity(&other.to_string_lossy()),
            "the active folder is untouched"
        );
    }

    #[test]
    fn conversion_recovery_refuses_a_foreign_folder_with_the_same_name() {
        let (_holder, root, source, state) = conversion_fixture("foreign", "1.21.1");
        let name = "Foreign Pack";
        let target = root.join("versions").join(name);
        std::fs::create_dir_all(&target).unwrap();
        let foreign = serde_json::json!({ "id": name, "inheritsFrom": "1.21.1" }).to_string();
        std::fs::write(target.join(format!("{name}.json")), &foreign).unwrap();
        let journal = conversion_journal("foreign", &source, &target, name, "moving");
        write_conversion_journal(&state, &journal).unwrap();
        let error = recover_conversion_inner(&state, "foreign").unwrap_err();
        assert!(error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX), "{error}");
        assert_eq!(
            std::fs::read_to_string(target.join(format!("{name}.json"))).unwrap(),
            foreign,
            "the foreign profile is untouched"
        );
        assert!(source.join("mods/sodium.jar").is_file());
        assert!(read_conversion_journal(&state, "foreign").unwrap().is_some());

        // Even a prepared journal may not delete a folder that is not ours.
        let mut prepared = journal.clone();
        prepared.phase = "prepared".into();
        write_conversion_journal(&state, &prepared).unwrap();
        let error = recover_conversion_inner(&state, "foreign").unwrap_err();
        assert!(error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX), "{error}");
        assert!(target.join(format!("{name}.json")).is_file());
        assert!(source.exists());
        assert!(read_conversion_journal(&state, "foreign").unwrap().is_some());
    }

    #[test]
    fn conversion_keeps_the_chain_to_a_complete_custom_base() {
        let (_holder, root, _, state) = conversion_fixture("managed", "Child");
        let write = |id: &str, profile: Value| {
            fs::create_dir_all(root.join("versions").join(id)).unwrap();
            fs::write(root.join(format!("versions/{id}/{id}.json")), profile.to_string()).unwrap();
        };
        write("CustomBase", json!({
            "id": "CustomBase", "clientVersion": "1.20.4", "mainClass": "loader.Main",
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.11" }],
            "arguments": { "game": ["--username", "${auth_player_name}"], "jvm": ["-Dbase=true"] }
        }));
        // The installed chain already uses all sixteen levels.
        let mut parent = "CustomBase".to_owned();
        for level in 1..=13 {
            let id = format!("Layer{level}");
            write(&id, json!({ "id": id, "inheritsFrom": parent }));
            parent = id;
        }
        write("Middle", json!({ "id": "Middle", "inheritsFrom": parent }));
        write("Child", json!({ "id": "Child", "inheritsFrom": "Middle", "arguments": { "jvm": ["-Dchild=true"] } }));
        assert_eq!(crate::resources::version_context(&root, "Child").unwrap().0, "CustomBase");
        state.update(|data| {
            data.instances[0].loader = "fabric".into();
            data.instances[0].loader_version = "0.15.11".into();
            Ok(())
        }).unwrap();
        blocking(&runtime(), move || convert_managed_instance_inner(&state, "managed", Some("Converted"))).unwrap();
        assert!(version_dependants(&root, "Middle").unwrap().contains(&"Converted".to_owned()));
        assert_eq!(crate::resources::version_context(&root, "Converted").unwrap().0, "CustomBase");
        assert_eq!(crate::resources::minecraft_context(&root, "Converted").unwrap().0, "1.20.4");
        let metadata = crate::minecraft::resolve_local_metadata(&root, "Converted").unwrap();
        assert_eq!(metadata["arguments"]["jvm"], json!(["-Dbase=true", "-Dchild=true"]));
    }

    #[test]
    fn a_managed_instance_converts_with_a_backup_and_moves_its_game_data() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (_holder, root, source, state) = conversion_fixture("managed", "1.21.1");
        let state = Arc::new(state);
        let converted = runtime.block_on(async {
            let worker = state.clone();
            tokio::task::spawn_blocking(move || {
                convert_managed_instance_inner(&worker, "managed", None)
            })
            .await
            .unwrap()
            .unwrap()
        });
        assert_eq!(converted.kind, "version");
        assert_eq!(converted.version_id, "Legacy Pack");
        assert!(converted.isolated);
        let target = root.join("versions/Legacy Pack");
        assert_eq!(
            crate::processes::canonical_game_directory(Path::new(&converted.game_directory)).unwrap(),
            crate::processes::canonical_game_directory(&target).unwrap()
        );
        assert!(!source.exists(), "the old managed folder is removed after the move");
        assert!(target.join("mods/sodium.jar").is_file());
        assert!(target.join("saves/World/level.dat").is_file());
        let profile: serde_json::Value =
            serde_json::from_slice(&std::fs::read(target.join("Legacy Pack.json")).unwrap()).unwrap();
        assert_eq!(profile["id"], "Legacy Pack");
        assert_eq!(profile["inheritsFrom"], "1.21.1");
        let backups = crate::parts::file_count(state.data_dir.join("instance-backups/managed"));
        assert_eq!(backups, 1, "a backup was written before the conversion");
        assert!(read_conversion_journal(&state, "managed").unwrap().is_none());
        assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    }

    #[test]
    fn the_backup_taken_before_a_conversion_is_not_restored_in_place() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (_holder, root, _source, state) = conversion_fixture("managed", "1.21.1");
        let state = Arc::new(state);
        let worker = state.clone();
        let converted = blocking(&runtime, move || convert_managed_instance_inner(&worker, "managed", None)).unwrap();
        let folder = backup_folder(&state, "managed").unwrap();
        let history = backup_history(&folder, "managed").unwrap();
        assert_eq!(history.backups.len(), 1);
        let conversion_backup = history.backups[0].id.clone();
        let target = root.join("versions/Legacy Pack");
        let profile = fs::read(target.join("Legacy Pack.json")).unwrap();
        let files = collect_files(&target).unwrap();

        let worker = state.clone();
        let error = blocking(&runtime, move || restore_inner(&worker, "managed", &conversion_backup).err().unwrap());
        assert_eq!(error.code, "backup.kindMismatch");
        let current = instance(&state.snapshot().unwrap(), "managed").unwrap();
        assert!(same_instance(&current, &converted).unwrap(), "the record is unchanged");
        assert_eq!(fs::read(target.join("Legacy Pack.json")).unwrap(), profile);
        assert_eq!(collect_files(&target).unwrap(), files, "the folder is unchanged");
        assert!(read_intent(&folder).unwrap().is_none(), "no restore was started");
        assert_eq!(backup_history(&folder, "managed").unwrap().backups.len(), 1, "no pre-restore backup");

        // A backup of the converted instance itself still restores in place.
        let (worker, record) = (state.clone(), current.clone());
        let own = blocking(&runtime, move || backup_inner(&worker, &record).unwrap());
        fs::write(target.join("mods/added.jar"), b"added later").unwrap();
        let worker = state.clone();
        let restored = blocking(&runtime, move || restore_inner(&worker, "managed", &own.id).ok().unwrap());
        assert_eq!((restored.instance.kind.as_str(), restored.instance.version_id.as_str()), ("version", "Legacy Pack"));
        assert!(!target.join("mods/added.jar").exists());
        assert_eq!(fs::read(target.join("Legacy Pack.json")).unwrap(), profile);
    }

    #[test]
    fn n5_conversion_keeps_the_configured_slash_variant_in_the_record() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (_holder, root, _source, state) = conversion_fixture("slash", "1.21.1");
        let configured = root.to_string_lossy().replace('\\', "/");
        state
            .update(|data| {
                data.config.game_directory = configured.clone();
                for folder in &mut data.config.game_folders {
                    folder.path = configured.clone();
                }
                data.config.normalize_game_folders();
                Ok(())
            })
            .unwrap();
        let state = Arc::new(state);
        let converted = runtime.block_on(async {
            let worker = state.clone();
            tokio::task::spawn_blocking(move || {
                convert_managed_instance_inner(&worker, "slash", None)
            })
            .await
            .unwrap()
            .unwrap()
        });
        assert_eq!(
            converted.game_folder, configured,
            "the record stores the exact configured spelling the scan compares"
        );
        sync_version_instances(&state).unwrap();
        let matches: Vec<_> = state
            .snapshot()
            .unwrap()
            .instances
            .into_iter()
            .filter(|instance| instance.version_id == "Legacy Pack")
            .collect();
        assert_eq!(matches.len(), 1, "the slash variant is the same game folder, not a duplicate");
        assert_eq!(matches[0].game_folder, configured);
    }

    /// A directory junction like the common `%APPDATA%\.minecraft` -> `D:\mc`.
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        let text = |path: &Path| path.to_string_lossy().replace('/', "\\");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &text(link), &text(target)])
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");
    }

    /// Configure the junction spelling as the only game folder, exactly as a
    /// user who picked `%APPDATA%\.minecraft` would have it.
    #[cfg(windows)]
    fn use_junction_spelling(holder: &StagingDirectory, root: &Path, state: &LauncherState) -> String {
        let link = holder.path().join("linked-minecraft");
        junction(&link, root);
        let spelling = link.to_string_lossy().replace('/', "\\");
        state
            .update(|data| {
                data.config.game_directory = spelling.clone();
                data.config.game_folders = vec![crate::models::GameFolder {
                    path: spelling.clone(),
                    label: String::new(),
                    active: true,
                    ..Default::default()
                }];
                data.config.normalize_game_folders();
                Ok(())
            })
            .unwrap();
        spelling
    }

    #[test]
    #[cfg(windows)]
    fn m3_a_junctioned_game_folder_converts_and_keeps_its_configured_spelling() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (holder, root, source, state) = conversion_fixture("junction", "1.21.1");
        let spelling = use_junction_spelling(&holder, &root, &state);
        let state = Arc::new(state);
        let converted = runtime.block_on(async {
            let worker = state.clone();
            tokio::task::spawn_blocking(move || convert_managed_instance_inner(&worker, "junction", None))
                .await
                .unwrap()
        })
        .unwrap();
        assert_eq!(converted.kind, "version");
        assert_eq!(converted.game_folder, spelling, "the record keeps the configured junction spelling");
        let target = root.join("versions/Legacy Pack");
        assert!(target.join("mods/sodium.jar").is_file());
        assert!(target.join("saves/World/level.dat").is_file());
        assert!(!source.exists());
        assert!(read_conversion_journal(&state, "junction").unwrap().is_none(), "nothing is left to retry");
        sync_version_instances(&state).unwrap();
        let snapshot = state.snapshot().unwrap();
        let records: Vec<_> = snapshot
            .instances
            .iter()
            .filter(|instance| instance.version_id == "Legacy Pack")
            .collect();
        assert_eq!(records.len(), 1, "the scan finds the converted record, not a second one");
        assert_eq!(records[0].id, "junction");
        assert!(crate::commands::active_folder_instances(&snapshot)
            .iter()
            .any(|instance| instance.id == "junction"));

        // A record that spells its own folder through the junction converts
        // too: only the configured root follows the link.
        let second = root.join("instances/second");
        std::fs::create_dir_all(second.join("saves/Other")).unwrap();
        std::fs::write(second.join("saves/Other/level.dat"), b"other level").unwrap();
        state
            .update(|data| {
                data.instances.push(Instance {
                    id: "second".into(),
                    name: "Second Pack".into(),
                    version_id: "1.21.1".into(),
                    game_directory: format!(r"{spelling}\instances\second"),
                    kind: "managed".into(),
                    loader: "vanilla".into(),
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
        let converted = runtime
            .block_on(async {
                let worker = state.clone();
                tokio::task::spawn_blocking(move || convert_managed_instance_inner(&worker, "second", None))
                    .await
                    .unwrap()
            })
            .unwrap();
        assert_eq!(converted.game_folder, spelling);
        assert!(root.join("versions/Second Pack/saves/Other/level.dat").is_file());
        assert!(!second.exists());
        assert!(read_conversion_journal(&state, "second").unwrap().is_none());
    }

    #[test]
    #[cfg(windows)]
    fn m3_an_earlier_half_done_junction_conversion_is_cleaned_up_once() {
        let (holder, root, source, state) = conversion_fixture("stuck", "1.21.1");
        let spelling = use_junction_spelling(&holder, &root, &state);
        // What an earlier version left: the profile and a "moving" journal
        // that names the junction, then a refused folder check before any
        // data moved. Its next scan registered the profile-only folder.
        let name = "Legacy Pack";
        let target = root.join("versions").join(name);
        crate::commands::write_instance_profile(&state, &root, name, "1.21.1", "1.21.1", "vanilla").unwrap();
        let mut journal = conversion_journal("stuck", &source, &target, name, "moving");
        journal.game_folder = spelling.clone();
        // Seed the placeholder an older scan had already registered.
        sync_version_instances(&state).unwrap();
        write_conversion_journal(&state, &journal).unwrap();
        sync_version_instances(&state).unwrap();
        assert!(!visible_instances(&state.snapshot().unwrap()).iter().any(|item| item.version_id == name));
        assert!(state
            .snapshot()
            .unwrap()
            .instances
            .iter()
            .any(|instance| instance.id != "stuck" && instance.version_id == name));

        recover_pending_conversions(&state);
        assert!(read_conversion_journal(&state, "stuck").unwrap().is_none(), "recovery stops retrying");
        assert!(!target.exists(), "the profile-only folder is removed");
        assert!(source.join("mods/sodium.jar").is_file(), "the game data never moved");
        let snapshot = state.snapshot().unwrap();
        assert!(
            !snapshot.instances.iter().any(|instance| instance.version_id == name),
            "the placeholder record is gone"
        );
        let managed = snapshot.instances.iter().find(|instance| instance.id == "stuck").unwrap();
        assert_eq!(managed.kind, "managed");
        // A second start has nothing left to do, and the conversion now works.
        recover_pending_conversions(&state);
        let state = Arc::new(state);
        let converted = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async {
                let worker = state.clone();
                tokio::task::spawn_blocking(move || convert_managed_instance_inner(&worker, "stuck", None))
                    .await
                    .unwrap()
            })
            .unwrap();
        assert_eq!(converted.game_folder, spelling);
        assert!(target.join("mods/sodium.jar").is_file());
    }

    #[test]
    fn n9_conversion_refuses_an_official_name_and_conversion_is_not_attempted() {
        let (_holder, root, source, state) = conversion_fixture("official", "1.21.1");
        let manifest = serde_json::json!({
            "latest": { "release": "1.19.4", "snapshot": "1.19.4" },
            "versions": [{
                "id": "1.19.4", "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/a/1.19.4.json",
                "sha1": "a".repeat(40)
            }]
        });
        std::fs::write(state.data_dir.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
        let error = convert_managed_instance_inner(&state, "official", Some("1.19.4")).unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "instance.officialVersionName");
        assert!(source.exists(), "nothing was moved");
        assert!(!root.join("versions/1.19.4").exists());
        assert!(read_conversion_journal(&state, "official").unwrap().is_none());
    }

    #[test]
    fn a_conversion_interrupted_mid_move_is_finished_from_its_journal() {
        let (_holder, root, source, state) = conversion_fixture("crashed", "1.21.1");
        let name = "Crash Pack";
        let target = root.join("versions").join(name);
        crate::commands::write_instance_profile(&state, &root, name, "1.21.1", "1.21.1", "vanilla").unwrap();
        std::fs::create_dir_all(target.join("mods")).unwrap();
        std::fs::rename(source.join("mods/sodium.jar"), target.join("mods/sodium.jar")).unwrap();
        let journal = ConversionJournal {
            instance_id: "crashed".into(),
            source: source.to_string_lossy().into_owned(),
            target: target.to_string_lossy().into_owned(),
            name: name.into(),
            game_version: "1.21.1".into(),
            installed_id: "1.21.1".into(),
            loader: "vanilla".into(),
            loader_version: String::new(),
            phase: "moving".into(),
            backup_id: String::new(),
            game_folder: root.to_string_lossy().into_owned(),
            validated: true,
            profile_sha256: None,
        };
        write_conversion_journal(&state, &journal).unwrap();
        let recovered = recover_conversion_inner(&state, "crashed").unwrap();
        assert_eq!(recovered.kind, "version");
        assert!(!source.exists());
        assert!(target.join("mods/sodium.jar").is_file());
        assert!(target.join("saves/World/level.dat").is_file());
        assert!(read_conversion_journal(&state, "crashed").unwrap().is_none());
        // Replaying the same recovery is harmless after the record was switched.
        write_conversion_journal(&state, &journal).unwrap();
        let again = recover_conversion_inner(&state, "crashed").unwrap();
        assert_eq!((again.kind.as_str(), again.version_id.as_str()), ("version", name));
        assert!(read_conversion_journal(&state, "crashed").unwrap().is_none());
    }

    #[test]
    fn conversion_refuses_folders_the_launcher_does_not_manage() {
        let (_holder, _root, _source, state) = conversion_fixture("external", "1.21.1");
        let external = _holder.path().join("external");
        std::fs::create_dir_all(&external).unwrap();
        state.update(|data| {
            data.instances[0].game_directory = external.to_string_lossy().into_owned();
            Ok(())
        }).unwrap();
        let error = convert_managed_instance_inner(&state, "external", None).unwrap_err();
        assert_eq!(error, crate::errors::INSTANCE_CONVERT_UNSUPPORTED);
        assert!(external.is_dir(), "the refused folder is untouched");
    }

    #[test]
    fn a_loader_switch_rewrites_a_version_folder_instance_profile() {
        let holder = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/conversion-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let root = holder.path().join("game");
        for (id, metadata) in [
            ("1.21.1", json!({ "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main" })),
            ("fabric-loader-0.16.9-1.21.1", json!({
                "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
            })),
        ] {
            let directory = root.join("versions").join(id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
        }
        fs::write(root.join("versions/1.21.1/1.21.1.jar"), b"jar").unwrap();
        let folder = root.join("versions/Survival");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Survival.json"), json!({ "id": "Survival", "inheritsFrom": "1.21.1" }).to_string()).unwrap();
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            Persisted {
                config,
                instances: vec![Instance {
                    id: "vx-survival".into(),
                    name: "Survival".into(),
                    version_id: "Survival".into(),
                    game_directory: folder.to_string_lossy().into_owned(),
                    kind: "version".into(),
                    game_folder: root.to_string_lossy().into_owned(),
                    isolated: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        let (switched, _) = apply_instance_loader_update(
            &state,
            "vx-survival",
            "fabric-loader-0.16.9-1.21.1",
            "fabric",
            "0.16.9",
            &crate::commands::LoaderParents::default(),
        )
        .unwrap();
        assert_eq!(switched.version_id, "Survival", "the folder name stays the instance id");
        assert_eq!(switched.loader, "fabric");
        let profile: serde_json::Value =
            serde_json::from_slice(&fs::read(folder.join("Survival.json")).unwrap()).unwrap();
        assert_eq!(profile["id"], "Survival");
        assert_eq!(profile["inheritsFrom"], "1.21.1");
        assert_eq!(profile["libraries"][0]["name"], "net.fabricmc:fabric-loader:0.16.9");
        assert!(crate::instances::profile_is_owned(
            &state.snapshot().unwrap(),
            &folder.join("Survival.json")
        ));
    }

    #[test]
    fn c17_a_loader_switch_cut_short_after_its_profile_write_is_recorded_at_the_next_start() {
        let holder = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/conversion-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let root = holder.path().join("game");
        for (id, metadata) in [
            ("1.21.1", json!({ "id": "1.21.1", "mainClass": "net.minecraft.client.main.Main" })),
            ("fabric-loader-0.16.9-1.21.1", json!({
                "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
            })),
        ] {
            let directory = root.join("versions").join(id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
        }
        let folder = root.join("versions/Survival");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("Survival.json"), json!({ "id": "Survival", "inheritsFrom": "1.21.1" }).to_string()).unwrap();
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            Persisted {
                config,
                instances: vec![Instance {
                    id: "vx-survival".into(),
                    name: "Survival".into(),
                    version_id: "Survival".into(),
                    game_directory: folder.to_string_lossy().into_owned(),
                    kind: "version".into(),
                    game_folder: root.to_string_lossy().into_owned(),
                    isolated: true,
                    loader: "quilt".into(),
                    loader_version: "0.26.0".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        // The launcher exits after the new profile is written, before the record.
        let switched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            apply_instance_loader_update_using(
                &state, "vx-survival", "fabric-loader-0.16.9-1.21.1", "fabric", "0.16.9",
                &crate::commands::LoaderParents::default(),
                || panic!("the launcher exited"),
            )
        }));
        assert!(switched.is_err());
        let profile: serde_json::Value =
            serde_json::from_slice(&fs::read(folder.join("Survival.json")).unwrap()).unwrap();
        assert_eq!(profile["libraries"][0]["name"], "net.fabricmc:fabric-loader:0.16.9");
        assert_eq!(state.snapshot().unwrap().instances[0].loader, "quilt");
        let mut data: Persisted = serde_json::from_slice(&fs::read(state.data_dir.join("state.json")).unwrap()).unwrap();
        let mut edited = data.clone();
        assert!(recover_loader_switches(&mut data));
        assert!(!recover_loader_switches(&mut data));
        let record = &data.instances[0];
        assert_eq!((record.loader.as_str(), record.loader_version.as_str()), ("fabric", "0.16.9"));
        assert!(profile_is_owned(&data, &folder.join("Survival.json")));
        fs::write(folder.join("Survival.json"), br#"{"id":"Survival","custom":true}"#).unwrap();
        recover_loader_switches(&mut edited);
        assert_eq!(edited.instances[0].loader, "quilt");
        assert!(!profile_is_owned(&edited, &folder.join("Survival.json")));
    }

    #[cfg(windows)]
    #[test]
    fn path_choice_change_treats_old_verbatim_spelling_as_unchanged() {
        let plain = r"C:\Program Files\Java\bin\javaw.exe";
        let verbatim = r"\\?\C:\Program Files\Java\bin\javaw.exe";
        assert!(!path_choice_changed(Some(plain), verbatim));
        assert!(!path_choice_changed(Some(verbatim), plain));
        assert!(path_choice_changed(Some(plain), r"C:\Program Files\Java\bin\java.exe"));
        assert!(path_choice_changed(None, plain));
    }

    #[cfg(windows)]
    #[test]
    fn chosen_java_path_is_stored_without_verbatim_prefix() {
        let root = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/instance-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let state = LauncherState::test_fixture(
            root.path().join("data"),
            Persisted::default(),
            crate::storage::test_client(),
        );
        let current = Instance {
            id: "prefixed-java".into(),
            name: "Prefixed".into(),
            kind: "managed".into(),
            ..Default::default()
        };
        register(&state, current.clone()).unwrap();
        let plain = r"C:\Program Files\Java\bin\javaw.exe";
        let verbatim = r"\\?\C:\Program Files\Java\bin\javaw.exe";
        let saved = save_instance_changes(
            &state,
            &current,
            vec![("javaPath".into(), json!(verbatim))],
            None,
        )
        .unwrap();
        assert_eq!(saved.java_path.as_deref(), Some(plain));
        assert_eq!(
            state.snapshot().unwrap().instances[0].java_path.as_deref(),
            Some(plain)
        );
    }

    #[test]
    fn update_instance_saves_java_response_in_display_form() {
        let (_, body) = include_str!("instances.rs")
            .split_once("pub async fn update_instance(")
            .unwrap();
        let body = crate::storage::executable_source(body.split_once("\n}").unwrap().0);
        let java = body.find("grants.choose_or_confirm(PathUse::Java").expect("java choice");
        let locked = body.find("let _operation = state.operation.lock().await;").unwrap();
        let segment = &body[java..locked];
        assert!(segment.contains("display_profile_path"), "{segment}");
        assert!(!segment.contains("to_string_lossy"), "{segment}");
    }

    #[test]
    fn scan_reconciliation_keeps_verified_vanilla_metadata_when_an_official_folder_was_replaced() {
        use sha1::Digest as _;
        let holder = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/conversion-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let game = holder.path().join("game");
        let data = holder.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let official = serde_json::to_vec(&json!({
            "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main", "libraries": []
        })).unwrap();
        let manifest = json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{
                "id": "1.21.1", "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
                "sha1": format!("{:x}", sha1::Sha1::digest(&official)),
            }]
        });
        fs::write(data.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
        let verified = data.join("verified-profiles/versions/1.21.1/1.21.1.json");
        fs::create_dir_all(verified.parent().unwrap()).unwrap();
        fs::write(&verified, &official).unwrap();
        let version = game.join("versions/1.21.1");
        fs::create_dir_all(&version).unwrap();
        fs::write(version.join("1.21.1.json"), json!({
            "id": "1.21.1", "type": "custom", "clientVersion": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.9"}],
            "arguments": {"game": ["--username", "${auth_player_name}"]}
        }).to_string()).unwrap();
        fs::write(version.join("1.21.1.jar"), b"jar").unwrap();
        let mut config = crate::models::Config {
            game_directory: game.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            data,
            Persisted {
                config,
                instances: vec![Instance {
                    id: "vx-1-21-1".into(),
                    name: "1.21.1".into(),
                    version_id: "1.21.1".into(),
                    game_directory: version.to_string_lossy().into_owned(),
                    kind: "version".into(),
                    game_folder: game.to_string_lossy().into_owned(),
                    isolated: true,
                    loader: "vanilla".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        sync_version_instances(&state).unwrap();
        let snapshot = state.snapshot().unwrap();
        let record = snapshot.instances.iter().find(|item| item.version_id == "1.21.1").unwrap();
        assert_eq!(record.loader, "vanilla");
        assert_eq!(record.issue, None);
    }

    #[test]
    fn library_refresh_reads_each_version_profile_only_once() {
        use sha1::Digest as _;
        let holder = StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/conversion-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let game = holder.path().join("game");
        let versions = game.join("versions");
        let data = holder.path().join("data");
        fs::create_dir_all(&versions).unwrap();
        fs::create_dir_all(&data).unwrap();
        let mut manifest_versions = Vec::new();
        let mut profile_paths = Vec::new();
        let mut instances = Vec::new();
        let mut add_profile = |id: &str, value: Value, manifest_type: Option<&str>, register: bool| {
            let folder = versions.join(id);
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join(format!("{id}.json"));
            let bytes = serde_json::to_vec(&value).unwrap();
            fs::write(&path, &bytes).unwrap();
            if manifest_type.is_some() {
                fs::write(folder.join(format!("{id}.jar")), b"jar").unwrap();
                manifest_versions.push(json!({
                    "id": id,
                    "type": manifest_type.unwrap(),
                    "url": format!("https://piston-meta.mojang.com/v1/packages/{id}.json"),
                    "sha1": format!("{:x}", sha1::Sha1::digest(&bytes)),
                }));
            }
            profile_paths.push(path);
            if register {
                instances.push(Instance {
                    id: version_instance_id(&game.to_string_lossy(), id),
                    name: id.into(),
                    version_id: id.into(),
                    game_directory: folder.to_string_lossy().into_owned(),
                    kind: "version".into(),
                    game_folder: game.to_string_lossy().into_owned(),
                    isolated: true,
                    loader: "vanilla".into(),
                    ..Default::default()
                });
            }
        };
        for index in 1..=16 {
            let id = format!("1.20.{index}");
            add_profile(&id, json!({
                "id": id, "type": "release", "mainClass": "net.minecraft.client.main.Main", "libraries": []
            }), Some("release"), index <= 8);
        }
        let mut snapshots = Vec::new();
        for index in 1..=64 {
            let id = format!("24w{index:02}a");
            add_profile(&id, json!({
                "id": id, "type": "snapshot", "mainClass": "net.minecraft.client.main.Main", "libraries": []
            }), Some("snapshot"), index <= 32);
            snapshots.push(id);
        }
        for index in 0..24 {
            let id = format!("Child{index:02}");
            let parent = &snapshots[index % snapshots.len()];
            add_profile(&id, json!({"id": id, "inheritsFrom": parent}), None, index < 12);
        }
        let manifest = json!({
            "latest": {"release": "1.20.16", "snapshot": "24w64a"},
            "versions": manifest_versions,
        });
        fs::write(data.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
        let mut config = crate::models::Config {
            game_directory: game.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            data,
            Persisted {
                config,
                instances,
                ..Default::default()
            },
            crate::storage::test_client(),
        );

        crate::minecraft::reset_profile_reads();
        let started = std::time::Instant::now();
        let mut scan_reads = Vec::new();
        sync_version_instances_using(&state, || {
            scan_reads = crate::minecraft::take_profile_reads();
        })
        .unwrap();
        let first = started.elapsed();
        let update_reads = crate::minecraft::take_profile_reads();

        let mut steady = Vec::new();
        let mut steady_update_reads = 0;
        let mut steady_scan_reads = Vec::new();
        for _ in 0..5 {
            crate::minecraft::reset_profile_reads();
            let started = std::time::Instant::now();
            let mut reads = Vec::new();
            sync_version_instances_using(&state, || {
                reads = crate::minecraft::take_profile_reads();
            })
            .unwrap();
            steady.push(started.elapsed());
            steady_update_reads += crate::minecraft::take_profile_reads().len();
            steady_scan_reads = reads;
        }
        steady.sort();
        eprintln!(
            "library refresh: first={first:?} median={:?} scan_reads={} update_reads={} steady_update_reads={}",
            steady[steady.len() / 2],
            scan_reads.len(),
            update_reads.len(),
            steady_update_reads,
        );

        assert!(update_reads.is_empty(), "profiles reread inside state.update: {update_reads:?}");
        assert_eq!(steady_update_reads, 0);
        let mut counts: BTreeMap<PathBuf, usize> = BTreeMap::new();
        for path in scan_reads.iter().chain(update_reads.iter()) {
            *counts.entry(path.clone()).or_default() += 1;
        }
        let expected: std::collections::HashSet<_> = profile_paths.iter().cloned().collect();
        assert_eq!(counts.keys().cloned().collect::<std::collections::HashSet<_>>(), expected);
        for path in &profile_paths {
            let id = path.parent().unwrap().file_name().unwrap().to_string_lossy();
            if id.starts_with("1.20.") {
                let count = counts.get(path).copied().unwrap_or(0);
                assert_eq!(count, 1, "{} read {count} times", path.display());
            }
        }
        assert_eq!(steady_scan_reads.len(), scan_reads.len());
        let snapshot = state.snapshot().unwrap();
        for id in profile_paths.iter().filter_map(|path| path.parent().unwrap().file_name().map(|name| name.to_string_lossy().into_owned())) {
            let record = snapshot.instances.iter().find(|item| item.version_id == id).unwrap();
            assert_eq!(record.loader, "vanilla", "{id}");
            assert_eq!(record.issue, None, "{id}");
        }
    }
}
