//! What finished resource updates leave beside the content folders: their journals, the files
//! kept for undoing them, and how much of that stays.

use crate::{
    file_inventory::{FileRecord, REMOVED_UPDATE, RESOURCE_HISTORY, UpdateEnd, collect_files, finished_update, journal_field, journal_head, update_end},
    staging::stage_token,
    storage::{checked_absolute, linked, rename_owned_directory, retry_transient_io, safe_join, sha256},
    version_context::MAX_METADATA_BYTES,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, io::{self, BufReader, ErrorKind, Read}, path::{Path, PathBuf}, time::{Duration, Instant, SystemTime}};

pub(crate) mod batch;

/// The record of one update, saved before anything of the live folder moves.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Journal {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) created_at: String,
    pub(crate) status: String,
    pub(crate) directory: String,
    pub(crate) projects: Vec<String>,
    pub(crate) before_exists: bool,
    pub(crate) before: Vec<FileRecord>,
    pub(crate) after: Vec<FileRecord>,
    // A failed Undo must return this exact parked inventory, including late edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) returning_inventory: Option<String>,
}

pub(crate) fn history_root(directory: &Path) -> Result<PathBuf, String> {
    checked_absolute(directory)?;
    let parent = directory.parent().ok_or("资源目录无效")?;
    let name = directory
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("资源目录标识无效")?;
    safe_join(parent, &format!("{RESOURCE_HISTORY}/{name}"))
}

pub(crate) fn journal_path(root: &Path, id: &str) -> Result<PathBuf, String> {
    uuid::Uuid::parse_str(id).map_err(|_| "资源事务标识无效")?;
    safe_join(root, &format!("{id}/journal.json"))
}

// Two inventories of 100,000 paths, each up to 64 directories and a leaf.
// validate_id limits each component to 160 bytes and excludes JSON escapes.
const MAX_JOURNAL_BYTES: u64 = 2 * 100_000 * (65 * 161 + 192) + MAX_METADATA_BYTES as u64;

pub(crate) fn save_journal(path: &Path, journal: &Journal) -> Result<(), String> {
    save_record(path, journal, &journal.status)
}

fn save_record(path: &Path, journal: &impl Serialize, status: &str) -> Result<(), String> {
    checked_absolute(path)?;
    let parent = path.parent().ok_or("事务日志目录无效")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temp = safe_join(parent, &format!(".journal-{}.tmp", uuid::Uuid::new_v4()))?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let mut writer = std::io::BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, journal).map_err(|e| e.to_string())?;
        let file = writer.into_inner().map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        // Leave room for the longest status before moving the live directory.
        if size + "recoveryRequired".len().saturating_sub(status.len()) as u64 > MAX_JOURNAL_BYTES {
            return Err("资源事务日志过大".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        durable_move(&temp, path, true).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Keep the namespace changes in journal order across a power failure. Only
/// the journal can replace its destination. Resource moves require a vacancy.
#[cfg(windows)]
fn durable_move(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    use crate::storage::native_move_path;
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    const REPLACE_EXISTING: u32 = 1;
    const WRITE_THROUGH: u32 = 8;
    let flags = WRITE_THROUGH | if replace { REPLACE_EXISTING } else { 0 };
    let (from, to) = (native_move_path(from)?, native_move_path(to)?);
    // Both paths are checked, terminated UTF-16 buffers alive for the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn durable_move(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace {
        fs::rename(from, to)?;
    } else {
        crate::storage::publish_archive_file(from, to)?;
    }
    for directory in [to.parent(), from.parent()].into_iter().flatten() {
        fs::File::open(directory)?.sync_all()?;
    }
    Ok(())
}

pub(crate) fn read_journal(path: &Path, directory: &Path) -> Result<Journal, String> {
    checked_absolute(path)?;
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    decode_journal(BufReader::new(file), path, directory).map_err(|error| error.to_string())
}

pub(crate) fn decode_journal(reader: BufReader<fs::File>, path: &Path, directory: &Path) -> io::Result<Journal> {
    let invalid = |message| io::Error::new(ErrorKind::InvalidData, message);
    if reader.get_ref().metadata()?.len() > MAX_JOURNAL_BYTES {
        return Err(invalid("资源事务日志过大".to_owned()));
    }
    let journal: Journal = serde_json::from_reader(reader.take(MAX_JOURNAL_BYTES)).map_err(|error| {
        if error.is_io() {
            error.into()
        } else {
            invalid("资源事务日志无效".to_owned())
        }
    })?;
    // The instance can move. Its history folder binds the transaction, never the recorded path.
    let root = history_root(directory).map_err(invalid)?;
    if path != journal_path(&root, &journal.id).map_err(invalid)? {
        return Err(invalid("资源事务目标目录校验失败".to_owned()));
    }
    Ok(journal)
}

/// Held while updates below `root` change, against another launcher that has the same game folder.
/// It goes with the handle, so no crash leaves one behind.
pub(crate) fn hold(root: &Path) -> Result<fs::File, String> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Write and delete access, shared with nobody; deleted on close, never through a link.
        options.access_mode(0x4000_0000 | 0x0001_0000).share_mode(0).custom_flags(0x0400_0000 | 0x0020_0000);
    }
    let path = safe_join(root, ".lock")?;
    retry_transient_io(|| options.open(&path)).map_err(|error| format!("另一个启动器正在更改此目录的更新历史，请稍后重试：{error}"))
}

/// The newest updates stay however old they are, the others for a month.
const KEPT_UPDATES: usize = 50;
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long one update may spend on what earlier versions left. The next one goes on.
const TIDY_TIME: Duration = Duration::from_secs(10);
/// The stage of an update that ended: a copy of the live folder and nothing else.
const STAGES: [&str; 2] = ["next", "staged-replaced"];
/// The folder before the update, and the updated one after a rollback or a recovery.
const COPIES: [&str; 4] = ["before", "rolled-forward", "interrupted", "uncommitted"];
/// Marks an update whose copies were reduced, so later updates need not look again.
const TRIMMED: &str = "trimmed";
const REFILL: &str = "refill.part";

fn ordinary_folder(path: &Path) -> bool {
    checked_absolute(path).is_ok()
        && fs::symlink_metadata(path).is_ok_and(|stat| stat.is_dir() && !linked(&stat))
}

fn unless_missing(result: io::Result<()>) -> io::Result<()> {
    result.or_else(|error| if error.kind() == ErrorKind::NotFound { Ok(()) } else { Err(error) })
}

fn remove_folder(path: &Path) -> io::Result<()> {
    unless_missing(retry_transient_io(|| fs::remove_dir_all(path)))
}

fn file_key(file: &FileRecord) -> (String, u64, String) {
    (file.relative.clone(), file.size, file.sha256.clone())
}

fn same_files(journal: &Journal) -> impl Iterator<Item = &FileRecord> {
    let after: HashSet<_> = journal.after.iter().map(|file| (&file.relative, file.size, &file.sha256)).collect();
    journal.before.iter().filter(move |file| after.contains(&(&file.relative, file.size, &file.sha256)))
}

/// Reduces an update that ended to the files it changed. The others are the same before and after
/// it, so [`refill`] finds them in the live folder whenever the update can still be undone.
pub(crate) fn trim(transaction: &Path, journal: &Journal) -> io::Result<()> {
    let Some(end) = update_end(transaction)? else { return Ok(()) };
    let recorded = |copy: &Path, file: &FileRecord| -> io::Result<Option<PathBuf>> {
        let Some(path) = safe_join(copy, &file.relative).ok().filter(|path| checked_absolute(path).is_ok()) else { return Ok(None) };
        match fs::symlink_metadata(&path) {
            Ok(stat) if stat.is_file() && stat.len() == file.size => {}
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => return Ok(None),
        }
        Ok((sha256(&path).map_err(io::Error::other)? == file.sha256).then_some(path))
    };
    // While what undoing needs is not whole in `before`, any other copy may be the only good one.
    let before = transaction.join("before");
    let same: HashSet<_> = same_files(journal).map(|file| &file.relative).collect();
    if end == UpdateEnd::Undoable && journal.before_exists || ordinary_folder(&before) {
        for file in journal.before.iter().filter(|file| !same.contains(&file.relative)) {
            if recorded(&before, file)?.is_none() {
                return Ok(());
            }
        }
    }
    let mut result = Ok(());
    let mut note = |done: io::Result<()>| if result.is_ok() { result = done };
    for stage in STAGES {
        note(remove_folder(&transaction.join(stage)));
    }
    note(unless_missing(fs::remove_file(transaction.join(REFILL))));
    for name in COPIES {
        let copy = transaction.join(name);
        if !ordinary_folder(&copy) {
            continue;
        }
        for file in same_files(journal) {
            // A copy that is no longer the recorded file is not ours to remove.
            let path = match recorded(&copy, file) {
                Ok(Some(path)) => path,
                Ok(None) => continue,
                Err(error) => {
                    note(Err(error));
                    continue;
                }
            };
            note(retry_transient_io(|| fs::remove_file(&path)));
            // Only folders this emptied go: a refused removal ends at one that holds something.
            for parent in path.ancestors().skip(1).take_while(|parent| *parent != copy) {
                if fs::remove_dir(parent).is_err() {
                    break;
                }
            }
        }
    }
    result?;
    // Never written through a link of that name.
    match fs::OpenOptions::new().write(true).create_new(true).open(transaction.join(TRIMMED)) {
        Err(error) if error.kind() != ErrorKind::AlreadyExists => Err(error),
        _ => Ok(()),
    }
}

/// Puts the files [`trim`] removed back into `before`, so undoing the update moves a complete folder
/// into place. Each is copied from the live folder and must be the recorded one; a stop halfway
/// leaves the update as undoable as it was.
pub(crate) fn refill(live: &Path, transaction: &Path, journal: &Journal) -> Result<(), String> {
    const DAMAGED: &str = "原始资源备份校验失败，未改变当前目录";
    let before = safe_join(transaction, "before")?;
    if !journal.before_exists || !ordinary_folder(&before) {
        return Ok(());
    }
    let recorded: HashSet<_> = journal.before.iter().map(file_key).collect();
    let held: HashSet<_> = collect_files(&before)?.iter().map(file_key).collect();
    let live_files: HashSet<_> = same_files(journal).map(file_key).collect();
    if !held.is_subset(&recorded) || recorded.difference(&held).any(|file| !live_files.contains(file)) {
        return Err(DAMAGED.into());
    }
    unless_missing(fs::remove_file(transaction.join(TRIMMED))).map_err(|error| error.to_string())?;
    let missing: Vec<_> = journal.before.iter().filter(|file| !held.contains(&file_key(file))).collect();
    let part = safe_join(transaction, REFILL)?;
    for file in missing {
        let target = safe_join(&before, &file.relative)?;
        fs::create_dir_all(target.parent().ok_or(DAMAGED)?).map_err(|error| error.to_string())?;
        unless_missing(fs::remove_file(&part)).map_err(|error| error.to_string())?;
        fs::copy(safe_join(live, &file.relative)?, &part).map_err(|error| error.to_string())?;
        if sha256(&part)? != file.sha256 {
            return Err(DAMAGED.into());
        }
        retry_transient_io(|| fs::rename(&part, &target)).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// The folders of the updates that ended, how they did and when they ran, the last one first.
fn finished_updates(root: &Path) -> io::Result<Vec<(PathBuf, UpdateEnd, SystemTime)>> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry?.path();
        let id = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        if !uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id) || !ordinary_folder(&path) {
            continue;
        }
        if root.ends_with("batches") && !batch::readable(root, id) {
            continue;
        }
        match update_end(&path) {
            Ok(Some(end)) => {
                // A restored or copied folder has new file times.
                let head = journal_head(&path)?;
                let ran = journal_field(&head, "createdAt").and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok());
                let ran = ran.map_or_else(SystemTime::now, SystemTime::from);
                found.push((path, end, ran));
            }
            Ok(None) => {}
            Err(error) => eprintln!("[voxelight/resources] cannot read {}: {error}", path.display()),
        }
    }
    found.sort_by(|a, b| b.2.cmp(&a.2));
    Ok(found)
}

/// Takes an update out of the history first, so a file that is in use cannot leave a damaged one.
/// Returns the bytes this freed.
fn remove(root: &Path, transaction: &Path) -> io::Result<u64> {
    let size = folder_size(transaction);
    let id = transaction.file_name().and_then(|name| name.to_str()).ok_or(ErrorKind::InvalidInput)?;
    let gone = root.join(format!("{REMOVED_UPDATE}{id}"));
    retry_transient_io(|| rename_owned_directory(transaction, &gone))?;
    // An earlier version may have begun to undo it since it was listed: it knows of no lock.
    if !matches!(update_end(&gone), Ok(Some(_))) {
        retry_transient_io(|| rename_owned_directory(&gone, transaction))?;
        return Err(ErrorKind::ResourceBusy.into());
    }
    // Earlier versions take every folder with a journal for an update.
    let _ = fs::remove_file(gone.join("journal.json"));
    if let Err(error) = remove_folder(&gone) {
        eprintln!("[voxelight/resources] {} stays until the next time: {error}", gone.display());
    }
    Ok(size.saturating_sub(folder_size(&gone)))
}

fn sweep_removed(root: &Path) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| stage_token(name, REMOVED_UPDATE)).filter(|_| ordinary_folder(&path)) else { continue };
        if finished_update(&path) {
            let _ = remove_folder(&path);
        } else {
            // The launcher ended before `remove` could put it back.
            let _ = rename_owned_directory(&path, &root.join(id.to_string()));
        }
    }
}

/// Reduces what earlier updates of `directory` left, and removes the oldest. The update that just
/// ran does not depend on it: a file in use stays until the next one.
pub(crate) fn tidy(directory: &Path) {
    tidy_within(directory, TIDY_TIME);
}

fn tidy_within(directory: &Path, time: Duration) {
    let Ok(root) = history_root(directory) else { return };
    tidy_root(&root, Some(directory), time);
}

pub(crate) fn tidy_batches(game: &Path) {
    let Ok(root) = batch::batch_root(game) else { return };
    tidy_root(&root, None, TIDY_TIME);
}

fn tidy_root(root: &Path, directory: Option<&Path>, time: Duration) {
    let started = Instant::now();
    sweep_removed(root);
    let updates = finished_updates(root).unwrap_or_else(|error| {
        eprintln!("[voxelight/resources] cannot read {}: {error}", root.display());
        Vec::new()
    });
    // Counted apart, so failed updates never push out one that can still be undone.
    let (mut undoable, mut closed) = (0, 0);
    let mut reduced = false;
    for (transaction, end, ran) in &updates {
        let count = if *end == UpdateEnd::Undoable { &mut undoable } else { &mut closed };
        *count += 1;
        let result = if *count > KEPT_UPDATES && ran.elapsed().is_ok_and(|age| age > KEPT_FOR) {
            remove(root, transaction).map(drop)
        } else if let Some(directory) = directory.filter(|_| !transaction.join(TRIMMED).is_file()
            && (!reduced || started.elapsed() < time)) {
            reduced = true;
            read_journal(&transaction.join("journal.json"), directory)
                .map_err(io::Error::other)
                .and_then(|journal| trim(transaction, &journal))
        } else {
            Ok(())
        };
        if let Err(error) = result {
            eprintln!("[voxelight/resources] cannot reduce {}: {error}", transaction.display());
        }
    }
}

/// What the files below `folder` take, without following links.
pub(crate) fn folder_size(folder: &Path) -> u64 {
    fs::read_dir(folder).into_iter().flatten().flatten().fold(0, |total, entry| {
        total.saturating_add(match entry.metadata() {
            Ok(stat) if stat.is_dir() && !linked(&stat) => folder_size(&entry.path()),
            Ok(stat) if stat.is_file() => stat.len(),
            _ => 0,
        })
    })
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ClearedHistory {
    pub removed: usize,
    pub freed_bytes: u64,
}

/// Removes every update that ended from the history of `directory`. An interrupted one stays: it
/// can hold the only copy of the folder.
pub(crate) fn clear(directory: &Path) -> Result<ClearedHistory, String> {
    let mut result = clear_root(&history_root(directory)?)?;
    // The workspace asks once per kind. Count the instance-wide bucket once.
    if directory.ends_with("mods") {
        let batches = clear_root(&batch::batch_root(directory.parent().ok_or("Invalid game folder")?)?)?;
        result.removed += batches.removed;
        result.freed_bytes = result.freed_bytes.saturating_add(batches.freed_bytes);
    }
    Ok(result)
}

fn clear_root(root: &Path) -> Result<ClearedHistory, String> {
    if !ordinary_folder(root) {
        return Ok(ClearedHistory::default());
    }
    let held = hold(root)?;
    sweep_removed(root);
    let mut cleared = ClearedHistory::default();
    let mut failure = None;
    for (transaction, ..) in finished_updates(root).map_err(|error| error.to_string())? {
        match remove(root, &transaction) {
            Ok(freed) => {
                cleared.removed += 1;
                cleared.freed_bytes = cleared.freed_bytes.saturating_add(freed);
            }
            Err(error) => failure = Some(error.to_string()),
        }
    }
    drop(held);
    // Refused while something is left.
    if fs::remove_dir(root).is_ok() {
        let _ = root.parent().map(fs::remove_dir);
    }
    failure.map_or(Ok(cleared), Err)
}

/// Copies and backups of an instance leave its finished updates out, so whoever swaps the folder of
/// an instance moves them over. The new folder can have history of its own: an interrupted update
/// that was copied along, or what a backup of an earlier version held. Returns whether the old
/// folder has no finished update left that the new one lacks. Until then it must not be removed.
#[must_use]
pub(crate) fn carry_over(from: &Path, to: &Path) -> bool {
    crate::test_points::at(to, "carry-over");
    let (old, new) = (from.join(RESOURCE_HISTORY), to.join(RESOURCE_HISTORY));
    if matches!(old.try_exists(), Ok(false)) {
        return true;
    }
    let children = |folder: &Path| -> io::Result<Vec<PathBuf>> {
        fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.path())).collect()
    };
    let move_all = || -> io::Result<bool> {
        let mut complete = true;
        for kind in children(&old)? {
            if !fs::symlink_metadata(&kind)?.is_dir() {
                continue;
            }
            let target = new.join(kind.file_name().ok_or(ErrorKind::InvalidInput)?);
            for update in children(&kind)? {
                let place = target.join(update.file_name().ok_or(ErrorKind::InvalidInput)?);
                if !fs::symlink_metadata(&update)?.is_dir() || update_end(&update)?.is_none() {
                    continue;
                }
                if place.try_exists()? {
                    // The same update, but either side can have lost a file since.
                    let held: HashSet<_> = collect_files(&place).map_err(io::Error::other)?.iter().map(file_key).collect();
                    let left = collect_files(&update).map_err(io::Error::other)?;
                    complete &= left.iter().all(|file| file.relative == TRIMMED || held.contains(&file_key(file)));
                    continue;
                }
                fs::create_dir_all(&target)?;
                if !ordinary_folder(&target) {
                    return Ok(false);
                }
                if let Err(error) = retry_transient_io(|| rename_owned_directory(&update, &place)) {
                    eprintln!("[voxelight/resources] cannot keep {}: {error}", update.display());
                    complete = false;
                }
            }
            // Refused while something is left.
            let _ = fs::remove_dir(&kind);
        }
        let _ = fs::remove_dir(&old);
        Ok(complete)
    };
    ordinary_folder(&old) && move_all().unwrap_or_else(|error| {
        eprintln!("[voxelight/resources] cannot keep {}: {error}", old.display());
        false
    })
}

#[cfg(test)]
mod tests;
