//! The unfinished files of downloads: their names, their records, and which of them
//! may be kept, continued or removed.

use crate::sources::origin;
use serde::{Deserialize, Serialize};
use std::{fs, io::{self, Read, Write}, path::{Path, PathBuf}, time::{Duration, Instant, SystemTime}};

/// Smaller files are downloaded in one go, as before.
pub(crate) const RESUME_MIN: u64 = 1024 * 1024;
/// Parts nobody resumed for this long are removed at startup.
pub(crate) const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Above this total, the oldest unlocked parts are removed first.
pub(crate) const CAP: u64 = 4 * 1024 * 1024 * 1024;
pub(crate) const SIDECAR_MAX: u64 = 4 * 1024;
/// The record is rewritten after this many new bytes (and when the part stops).
pub(crate) const RECORD_EVERY: u64 = 4 * 1024 * 1024;
/// ...and at most once a second, since each record flushes the data.
pub(crate) const RECORD_GAP: Duration = Duration::from_secs(1);
/// Kept bytes are hashed in pieces of this size, with an await between them.
pub(crate) const PREFIX_CHUNK: u64 = 8 * 1024 * 1024;
pub(crate) const EXTENSIONS: [&str; 6] = ["part", "json", "json.tmp", "lock", "owners", "owners.tmp"];
pub(crate) const SIDECAR_EXTENSIONS: [&str; 4] = ["json", "json.tmp", "owners", "owners.tmp"];
/// The tasks remembered per part, newest last.
pub(crate) const OWNERS_MAX: usize = 16;

/// A sidecar records at most this many separate ranges.
pub(crate) const RANGES_MAX: usize = 64;

/// More bytes arrived than the metadata promised.
pub(crate) const OVERRUN: &str = "下载文件超出预期大小";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Algo {
    Sha1,
    Sha512,
}

/// `<algo>-<hex>-<size>`: the strongest expected digest and the exact size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PartKey(pub(crate) String);

impl PartKey {
    pub(crate) fn new(algo: Algo, hex: &str, size: u64) -> Option<Self> {
        let (name, length) = match algo {
            Algo::Sha1 => ("sha1", 40),
            Algo::Sha512 => ("sha512", 128),
        };
        (size > 0 && hex.len() == length && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| Self(format!("{name}-{}-{size}", hex.to_ascii_lowercase())))
    }

    /// Only names `new` writes: lowercase hex and a canonical size.
    pub(crate) fn parse(name: &str) -> Option<Self> {
        let mut fields = name.splitn(3, '-');
        let algo = match fields.next()? {
            "sha1" => Algo::Sha1,
            "sha512" => Algo::Sha512,
            _ => return None,
        };
        let hex = fields.next()?;
        let size = fields.next()?.parse().ok()?;
        Self::new(algo, hex, size).filter(|key| key.0 == name)
    }

    pub(crate) fn file(&self, root: &Path, extension: &str) -> PathBuf {
        root.join(format!("{}.{extension}", self.0))
    }
}

/// Where the bytes in a part came from: a resume is asked for only from the
/// same origin, with this validator in `If-Range`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Validator {
    pub(crate) origin: String,
    /// A strong entity tag (a weak tag cannot be used in `If-Range`).
    pub(crate) etag: Option<String>,
    pub(crate) last_modified: Option<String>,
}

impl Validator {
    /// From a response to a request sent to `requested` (the candidate, not
    /// where a redirect led).
    pub(crate) fn of(requested: &reqwest::Url, headers: &reqwest::header::HeaderMap) -> Self {
        let header = |name: reqwest::header::HeaderName| {
            headers
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty() && value.len() <= 256)
                .map(str::to_owned)
        };
        Self {
            origin: origin(requested),
            etag: header(reqwest::header::ETAG).filter(|tag| tag.len() >= 2 && tag.starts_with('"') && tag.ends_with('"')),
            last_modified: header(reqwest::header::LAST_MODIFIED),
        }
    }

    /// The `If-Range` value: the strong tag, else the date.
    pub(crate) fn if_range(&self) -> Option<&str> {
        self.etag.as_deref().or(self.last_modified.as_deref())
    }
}

/// The record of a part received from the start: `done` bytes in place.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Sidecar {
    version: u32,
    size: u64,
    pub(crate) done: u64,
    validator: Validator,
}

/// The download tasks that used a part, newest last. Written before a task's
/// transfer writes its first byte, so after a crash the part still names the
/// task that will resume it.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Owners {
    version: u32,
    tasks: Vec<String>,
}

/// The record of a part received in separate ranges (version 2), written
/// only when a range is missing before another one: a part from the start
/// keeps version 1.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SidecarRanges {
    pub(crate) version: u32,
    size: u64,
    pub(crate) received: Vec<[u64; 2]>,
    validator: Validator,
}

/// Sorted, separate, non-empty ranges within `size` and the file length, or
/// None.
pub(crate) fn checked_ranges(received: &[[u64; 2]], size: u64, length: u64) -> Option<Vec<(u64, u64)>> {
    if received.is_empty() || received.len() > RANGES_MAX {
        return None;
    }
    let mut ranges: Vec<(u64, u64)> = Vec::with_capacity(received.len());
    for &[start, end] in received {
        if start >= end || end > size || end > length || ranges.last().is_some_and(|&(_, last)| start <= last) {
            return None;
        }
        ranges.push((start, end));
    }
    Some(ranges)
}

/// Adds `[start, end)` to sorted, separate ranges, merging what touches it.
pub(crate) fn insert_range(ranges: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    if start >= end {
        return;
    }
    let (mut start, mut end) = (start, end);
    let mut kept = Vec::with_capacity(ranges.len() + 1);
    for &(from, to) in ranges.iter() {
        if to < start || from > end {
            kept.push((from, to));
        } else {
            start = start.min(from);
            end = end.max(to);
        }
    }
    let at = kept.partition_point(|&(from, _)| from < start);
    kept.insert(at, (start, end));
    *ranges = kept;
}

/// The bytes of `[0, size)` not covered by `ranges`.
pub(crate) fn gaps(ranges: &[(u64, u64)], size: u64) -> Vec<(u64, u64)> {
    let mut gaps = Vec::new();
    let mut at = 0;
    for &(from, to) in ranges {
        if from > at {
            gaps.push((at, from));
        }
        at = at.max(to);
    }
    if at < size {
        gaps.push((at, size));
    }
    gaps
}

/// Writes all of `bytes` at `offset`, whatever the file position.
pub(crate) fn write_at(file: &fs::File, mut offset: u64, mut bytes: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        while !bytes.is_empty() {
            let written = file.seek_write(bytes, offset)?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[written..];
            offset += written as u64;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        let _ = &mut bytes;
        let _ = &mut offset;
        file.write_all_at(bytes, offset)
    }
}

/// Reads up to `buffer.len()` bytes at `offset`, whatever the file position.
pub(crate) fn read_at(file: &fs::File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        file.seek_read(buffer, offset)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.read_at(buffer, offset)
    }
}

/// A directory of parts on the same volume as the files they become.
#[derive(Clone, Debug)]
pub(crate) struct PartStore {
    pub(crate) root: PathBuf,
}

impl PartStore {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Opens the part for `key`, or None when another download (in this or
    /// another launcher) holds it; the caller then uses a part of its own. A
    /// part whose record does not add up starts again from zero.
    pub(crate) fn open(&self, key: &PartKey, size: u64) -> io::Result<Option<ResumablePart>> {
        crate::storage::checked_absolute(&self.root).map_err(io::Error::other)?;
        fs::create_dir_all(&self.root)?;
        crate::storage::checked_absolute(&self.root).map_err(io::Error::other)?;
        // A scanner may briefly hold any of the three. Giving up here starts a long download again.
        let lock = crate::storage::retry_transient_io(|| open_leaf(&key.file(&self.root, "lock"), true))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
        let part = crate::storage::retry_transient_io(|| open_leaf(&key.file(&self.root, "part"), true))?;
        let length = part.metadata()?.len();
        drop(open_record(&key.file(&self.root, "owners"))?);
        let sidecar = key.file(&self.root, "json");
        let (received, validator) = match read_record::<Sidecar>(&sidecar)? {
            Some(record) if record.version == 1 && record.size == size && record.done <= size && record.done <= length => {
                (if record.done > 0 { vec![(0, record.done)] } else { Vec::new() }, record.validator)
            }
            Some(_) => (Vec::new(), Validator::default()),
            None => match read_record::<SidecarRanges>(&sidecar)? {
                Some(record) if record.version == 2 && record.size == size => {
                    match checked_ranges(&record.received, size, length) {
                        Some(ranges) => (ranges, record.validator),
                        None => (Vec::new(), Validator::default()),
                    }
                }
                _ => (Vec::new(), Validator::default()),
            },
        };
        // Bytes past the last recorded range were never confirmed.
        let end = received.last().map_or(0, |&(_, end)| end);
        if length != end {
            part.set_len(end)?;
        }
        Ok(Some(ResumablePart {
            root: self.root.clone(),
            key: key.clone(),
            size,
            lock: Some(lock),
            part: Some(part),
            received,
            validator,
            unrecorded: 0,
            last_record: Instant::now(),
            restarts: 0,
            whole_only: false,
            finished: false,
        }))
    }

    /// Removes this folder's parts nobody holds that are older than `keep`,
    /// then the oldest unlocked ones while the total is above `cap`.
    #[cfg(test)]
    pub(crate) fn sweep(&self, now: SystemTime, keep: Duration, cap: u64) {
        sweep(std::slice::from_ref(self), now, keep, cap);
    }

    /// Removes expired unlocked parts and returns the others as (newest
    /// modification, bytes, key). Only exact part names are touched, and
    /// nothing is done through a link.
    fn expire(&self, now: SystemTime, keep: Duration) -> Vec<(SystemTime, u64, PartKey)> {
        if crate::storage::validate_absolute_syntax(&self.root).is_err() || !ordinary_tree(&self.root) {
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(&self.root) else { return Vec::new() };
        let mut groups: std::collections::BTreeMap<String, (PartKey, Vec<fs::Metadata>)> = Default::default();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(stem) = EXTENSIONS.iter().find_map(|extension| name.strip_suffix(&format!(".{extension}"))) else {
                continue;
            };
            let Some(key) = PartKey::parse(stem) else { continue };
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else { continue };
            if !metadata.is_file() || !ordinary(&metadata) {
                continue;
            }
            groups.entry(key.0.clone()).or_insert_with(|| (key, Vec::new())).1.push(metadata);
        }
        let mut kept = Vec::new();
        for (_, (key, files)) in groups {
            let newest = files.iter().filter_map(|metadata| metadata.modified().ok()).max().unwrap_or(now);
            let bytes: u64 = files.iter().map(fs::Metadata::len).sum();
            let expired = now.duration_since(newest).is_ok_and(|age| age >= keep);
            let remaining = if expired { bytes.saturating_sub(self.remove_unlocked(&key)) } else { bytes };
            if remaining > 0 || !expired {
                kept.push((newest, remaining, key));
            }
        }
        kept
    }

    /// The startup cap also covers the sidecars.
    fn remove_unlocked(&self, key: &PartKey) -> u64 {
        self.remove_unlocked_unless(key, |_| false).1
    }

    /// Returns (part bytes, total bytes) removed under the key's lock.
    fn remove_unlocked_unless(&self, key: &PartKey, keep: impl FnOnce(Option<Vec<String>>) -> bool) -> (u64, u64) {
        let lock_path = key.file(&self.root, "lock");
        // Created if missing: a download that starts now finds this lock held.
        let Ok(lock) = open_leaf(&lock_path, true) else { return (0, 0) };
        if lock.try_lock().is_err() {
            return (0, 0);
        }
        let remove = |extension: &str| {
            let path = key.file(&self.root, extension);
            crate::storage::retry_transient_io(|| {
                let metadata = fs::symlink_metadata(&path)?;
                if !metadata.is_file() || !ordinary(&metadata) {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                fs::remove_file(&path)?;
                Ok(metadata.len())
            }).or_else(|error| if error.kind() == io::ErrorKind::NotFound { Ok(0) } else { Err(error) })
        };
        // Read under the lock: no task can add itself while this decides.
        let removed = if keep(read_owners(&key.file(&self.root, "owners"))) {
            (0, 0)
        } else if let Ok(bytes) = remove("part") {
            let sidecars: u64 = SIDECAR_EXTENSIONS.iter().filter_map(|extension| remove(extension).ok()).sum();
            (bytes, bytes + sidecars)
        } else {
            // The part still needs its resume records.
            (0, 0)
        };
        release_lock(lock, &lock_path);
        removed
    }

    /// Removes every part of this folder that no download holds, returning the
    /// bytes of part data that were freed. The lock is the ownership rule: a
    /// part another task (in this or another launcher) holds is kept. Only
    /// exact part names are touched, and nothing is done through a link.
    #[cfg(test)]
    pub(crate) fn remove_unreferenced(&self) -> u64 {
        self.remove_unowned(&std::collections::HashSet::new())
    }

    /// As `remove_unreferenced`, but also keeps every part a task in
    /// `resumable` used and, while that set is not empty, every part with no
    /// readable record of its tasks (made before records were kept, or whose
    /// record could not be written): one of those tasks may still need it.
    pub(crate) fn remove_unowned(&self, resumable: &std::collections::HashSet<String>) -> u64 {
        if crate::storage::validate_absolute_syntax(&self.root).is_err() || !ordinary_tree(&self.root) {
            return 0;
        }
        let Ok(entries) = fs::read_dir(&self.root) else { return 0 };
        let mut groups = std::collections::BTreeMap::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(stem) = EXTENSIONS.iter().find_map(|extension| name.strip_suffix(&format!(".{extension}"))) else {
                continue;
            };
            let Some(key) = PartKey::parse(stem) else { continue };
            let Ok(metadata) = fs::symlink_metadata(entry.path()) else { continue };
            if !metadata.is_file() || !ordinary(&metadata) {
                continue;
            }
            groups.entry(key.0.clone()).or_insert(key);
        }
        let keep = |owners: Option<Vec<String>>| match owners {
            Some(tasks) => tasks.iter().any(|task| resumable.contains(task)),
            None => !resumable.is_empty(),
        };
        groups.into_values().map(|key| self.remove_unlocked_unless(&key, keep).0).sum()
    }

    /// Takes back a verified `file` of `size` bytes that a download moved out
    /// of its part, as a complete part: the next download only checks it.
    /// Best effort: false when the part is in use or the file cannot be moved
    /// here (it then goes with the stage it was in).
    pub(crate) fn adopt(&self, key: &PartKey, size: u64, file: &Path) -> bool {
        if fs::symlink_metadata(file).map_or(true, |stat| !stat.is_file() || stat.len() != size) {
            return false;
        }
        let Ok(Some(mut part)) = self.open(key, size) else { return false };
        drop(part.part.take());
        // The verified file replaces whatever the part held.
        if fs::rename(file, key.file(&self.root, "part")).is_err() {
            return false;
        }
        part.received = vec![(0, size)];
        part.validator = Validator::default();
        part.record().is_ok()
    }
}

/// Verified downloads moved from their parts into a stage. If the stage is
/// not committed they go back to their parts, complete, so the next install
/// does not download them again.
pub(crate) struct Reuse {
    store: PartStore,
    moved: std::sync::Mutex<Vec<(PartKey, u64, PathBuf)>>,
}

impl Reuse {
    pub(crate) fn new(store: PartStore) -> Self {
        Self { store, moved: Default::default() }
    }

    pub(crate) fn store(&self) -> &PartStore {
        &self.store
    }

    fn list(&self) -> std::sync::MutexGuard<'_, Vec<(PartKey, u64, PathBuf)>> {
        self.moved.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A verified part became `file`.
    pub(crate) fn add(&self, key: &PartKey, size: u64, file: &Path) {
        self.list().push((key.clone(), size, file.to_path_buf()));
    }

    /// A listed file was renamed in the stage.
    pub(crate) fn moved(&self, from: &Path, to: &Path) {
        for (_, _, file) in self.list().iter_mut().filter(|(_, _, file)| file == from) {
            *file = to.to_path_buf();
        }
    }

    /// The stage will not be committed: every listed file still there goes
    /// back to its part.
    pub(crate) fn restore(&self) {
        for (key, size, file) in std::mem::take(&mut *self.list()) {
            self.store.adopt(&key, size, &file);
        }
    }
}

pub(crate) fn open_leaf(path: &Path, writable: bool) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(writable).create(writable).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT keeps a link on the handle we inspect.
        options.custom_flags(0x0020_0000);
        if writable {
            // No FILE_SHARE_DELETE: a second opener must still find the same lock.
            options.share_mode(0x1 | 0x2);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW differs between Linux and BSD.
        options.custom_flags(if cfg!(any(target_os = "linux", target_os = "android")) { 0x20000 } else { 0x100 });
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || !ordinary(&metadata) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(file)
}

/// Releases a lock, then removes its name if nobody else has it open. A
/// failed removal (someone just opened it) is harmless: the name stays with
/// the file that opener will lock. Elsewhere the name is kept, because an
/// open handle does not stop an unlink there.
pub(crate) fn release_lock(lock: fs::File, path: &Path) {
    drop(lock);
    if cfg!(windows) {
        let _ = fs::remove_file(path);
    }
}

/// Removes parts nobody resumed for `keep`, then, oldest first, unlocked parts
/// while all the folders together hold more than `cap`.
pub(crate) fn sweep(stores: &[PartStore], now: SystemTime, keep: Duration, cap: u64) {
    // The game root may be the data directory: list each folder once.
    let mut seen = std::collections::HashSet::new();
    let mut kept: Vec<_> = stores
        .iter()
        .enumerate()
        .filter(|(_, store)| fs::canonicalize(store.root()).map_or(true, |real| seen.insert(real)))
        .flat_map(|(index, store)| store.expire(now, keep).into_iter().map(move |part| (part, index)))
        .collect();
    let mut total: u64 = kept.iter().map(|((_, bytes, _), _)| bytes).sum();
    kept.sort_by_key(|((newest, ..), _)| *newest);
    for ((_, bytes, key), index) in kept {
        if total <= cap {
            break;
        }
        total -= stores[index].remove_unlocked(&key).min(bytes);
    }
}

/// Removes every part in `stores` that no download holds, returning the bytes
/// of part data freed. A folder reachable by several store entries is listed
/// once. This never removes a part whose lock is held, so a paused task's or
/// another launcher's part is safe.
pub(crate) fn remove_unreferenced(stores: &[PartStore]) -> u64 {
    remove_unowned(stores, &std::collections::HashSet::new())
}

/// As `remove_unreferenced`, keeping what `PartStore::remove_unowned` keeps
/// for the tasks in `resumable`.
pub(crate) fn remove_unowned(stores: &[PartStore], resumable: &std::collections::HashSet<String>) -> u64 {
    let mut seen = std::collections::HashSet::new();
    stores
        .iter()
        .filter(|store| fs::canonicalize(store.root()).map_or(true, |real| seen.insert(real)))
        .map(|store| store.remove_unowned(resumable))
        .sum()
}

/// The part folders this launcher writes: the data directory's, the modpack
/// cache's, the configured game root's (canonical, as downloads use it) and
/// those of game roots that received parts before the setting changed.
pub(crate) fn startup_stores(data_dir: &Path, game_root: Option<&Path>) -> Vec<PartStore> {
    let mut roots = vec![data_dir.join(".launcher-temp").join("parts"), data_dir.join("pack-cache").join(".parts")];
    if let Some(game) = game_root {
        roots.push(game.join(".launcher-temp").join("parts"));
    }
    for remembered in remembered(data_dir) {
        if !roots.contains(&remembered) {
            roots.push(remembered);
        }
    }
    roots.into_iter().map(PartStore::new).collect()
}

/// Part folders outside the data directory that received parts, newest last.
pub(crate) const REMEMBERED: &str = "part-folders.json";
pub(crate) const REMEMBERED_MAX: usize = 64;

pub(crate) fn remembered_file(data_dir: &Path) -> PathBuf {
    data_dir.join(".launcher-temp").join(REMEMBERED)
}

/// The remembered part folders: absolute paths only, a bounded list.
pub(crate) fn remembered(data_dir: &Path) -> Vec<PathBuf> {
    let Ok(file) = fs::File::open(remembered_file(data_dir)) else { return Vec::new() };
    let mut text = String::new();
    if file.take(64 * 1024).read_to_string(&mut text).is_err() {
        return Vec::new();
    }
    serde_json::from_str::<Vec<PathBuf>>(&text)
        .unwrap_or_default()
        .into_iter()
        .filter(|path| path.is_absolute())
        .take(REMEMBERED_MAX)
        .collect()
}

/// Remembers a part folder outside the data directory, so startup cleanup
/// still reaches it after the game directory setting changes. Best effort:
/// a lost write only delays that folder's cleanup.
pub(crate) fn remember(data_dir: &Path, folder: &Path) {
    let mut folders = remembered(data_dir);
    if folders.iter().any(|known| known == folder) {
        return;
    }
    // A folder that is gone while its game folder is still there needs no
    // cleanup. One whose game folder cannot be reached (an unplugged drive, an
    // offline share) is kept until the bound pushes it out.
    folders.retain(|known| known.exists() || !known.parent().and_then(Path::parent).is_some_and(Path::exists));
    folders.push(folder.to_path_buf());
    let skip = folders.len().saturating_sub(REMEMBERED_MAX);
    let folders: Vec<_> = folders.into_iter().skip(skip).collect();
    let path = remembered_file(data_dir);
    let Some(parent) = path.parent() else { return };
    let temporary = parent.join(format!("{REMEMBERED}.{}.tmp", uuid::Uuid::new_v4()));
    let written = fs::create_dir_all(parent)
        .and_then(|()| fs::write(&temporary, serde_json::to_vec(&folders).map_err(io::Error::other)?))
        .and_then(|()| fs::rename(&temporary, &path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
}

/// Startup cleanup (spec: keep 7 days, 4 GiB in total).
pub(crate) fn sweep_on_startup(stores: Vec<PartStore>) {
    sweep(&stores, SystemTime::now(), KEEP, CAP);
}

pub(crate) fn ordinary(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !metadata.file_type().is_symlink()
}

pub(crate) fn ordinary_tree(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
        && path.ancestors().all(|part| fs::symlink_metadata(part).is_ok_and(|metadata| ordinary(&metadata)))
}

pub(crate) fn open_record(path: &Path) -> io::Result<Option<fs::File>> {
    match open_leaf(path, false) {
        Ok(file) => Ok(Some(file)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) fn read_record<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let Some(file) = crate::storage::retry_transient_io(|| open_record(path))? else { return Ok(None) };
    let mut bytes = Vec::new();
    file.take(SIDECAR_MAX + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > SIDECAR_MAX {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&bytes).ok())
}

/// The tasks recorded for a part, or None without a readable record.
pub(crate) fn read_owners(path: &Path) -> Option<Vec<String>> {
    let record: Owners = read_record(path).ok()??;
    (record.version == 1).then_some(record.tasks)
}

pub(crate) fn write_record(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temporary = path.with_file_name(format!(".launcher-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = crate::storage::retry_transient_io(|| fs::File::create_new(&temporary))?;
    let written = file.write_all(bytes);
    drop(file);
    // A scanner may briefly hold the record. Losing it can discard a long download.
    let result = written.and_then(|()| crate::storage::retry_transient_io(|| {
        drop(open_record(path)?);
        fs::rename(&temporary, path)
    }));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// A part this download holds until it is published, discarded or dropped.
/// Dropping it keeps the bytes and their record for the next attempt.
pub(crate) struct ResumablePart {
    root: PathBuf,
    key: PartKey,
    pub(crate) size: u64,
    lock: Option<fs::File>,
    part: Option<fs::File>,
    /// Sorted, separate ranges in place.
    pub(crate) received: Vec<(u64, u64)>,
    pub(crate) validator: Validator,
    unrecorded: u64,
    last_record: Instant,
    /// Times kept bytes were thrown away for a whole-file response.
    restarts: u32,
    /// The server refused a segment: this download is not split again.
    pub(crate) whole_only: bool,
    finished: bool,
}

impl ResumablePart {
    /// How often kept bytes were thrown away for a whole-file response: an
    /// attempt that restarted did not continue the part, whatever it reached.
    #[cfg(test)]
    pub(crate) fn restarts(&self) -> u32 {
        self.restarts
    }

    /// What an attempt is judged by.
    pub(crate) fn mark(&self) -> Mark {
        Mark { restarts: self.restarts, done: self.done(), origin: self.validator.origin.clone() }
    }

    /// Whether the kept bytes came from another origin than `origin`.
    pub(crate) fn holds_bytes_from_another(&self, origin: &str) -> bool {
        self.done() > 0 && self.validator.origin != origin
    }

    /// Bytes already in place, wherever they are.
    pub(crate) fn done(&self) -> u64 {
        self.received.iter().map(|(from, to)| to - from).sum()
    }

    /// Bytes in place from the start of the file without a gap.
    #[cfg(test)]
    fn prefix(&self) -> u64 {
        match self.received.first() {
            Some(&(0, end)) => end,
            _ => 0,
        }
    }

    /// Whether every byte is in place (only the check is left).
    pub(crate) fn complete(&self) -> bool {
        self.received == [(0, self.size)]
    }

    /// The bytes still missing.
    pub(crate) fn missing(&self) -> Vec<(u64, u64)> {
        gaps(&self.received, self.size)
    }

    /// The Range start (the first missing byte) and `If-Range` value for a
    /// request to `origin`, or None to ask for the whole file (nothing kept,
    /// another origin, no validator).
    pub(crate) fn resume_for(&self, origin: &str) -> Option<(u64, String)> {
        if self.received.is_empty() || self.complete() || self.validator.origin != origin {
            return None;
        }
        let start = self.missing().first().map_or(self.size, |&(start, _)| start);
        self.validator.if_range().map(|value| (start, value.to_owned()))
    }

    pub(crate) fn file(&self) -> &fs::File {
        self.part.as_ref().expect("the part stays open until it is published or discarded")
    }

    /// Starts the part again from zero for a whole-file response.
    pub(crate) fn restart(&mut self, validator: Validator) -> io::Result<()> {
        // Bytes from another origin could never be continued from this one, so
        // starting over loses nothing (as with an empty part).
        if self.done() > 0 && self.validator.origin == validator.origin {
            self.restarts += 1;
        }
        self.file().set_len(0)?;
        self.received.clear();
        self.validator = validator;
        self.record()
    }

    /// Feeds up to `max` kept bytes from `from` to `hash` and returns how
    /// many it read (0 once every byte kept from the start was read).
    /// Callers await between pieces, so a long prefix never holds up cancel
    /// or the task's other downloads.
    #[cfg(test)]
    pub(crate) fn hash_prefix_chunk(&mut self, from: u64, max: u64, hash: &mut dyn FnMut(&[u8])) -> io::Result<u64> {
        let to = self.prefix();
        self.hash_chunk(from, to, max, hash)
    }

    /// Feeds up to `max` bytes of `[from, to)` to `hash` and returns how many
    /// it read.
    pub(crate) fn hash_chunk(&self, from: u64, to: u64, max: u64, hash: &mut dyn FnMut(&[u8])) -> io::Result<u64> {
        let file = self.file();
        let total = max.min(to.saturating_sub(from));
        let mut remaining = total;
        let mut at = from;
        let mut buffer = vec![0u8; 128 * 1024];
        while remaining > 0 {
            let want = buffer.len().min(usize::try_from(remaining).unwrap_or(usize::MAX));
            let read = read_at(file, &mut buffer[..want], at)?;
            if read == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "下载分片比记录短"));
            }
            hash(&buffer[..read]);
            remaining -= read as u64;
            at += read as u64;
        }
        Ok(total)
    }

    /// Every kept byte at once (tests).
    #[cfg(test)]
    pub(crate) fn hash_prefix(&mut self, mut hash: impl FnMut(&[u8])) -> io::Result<()> {
        let mut from = 0;
        loop {
            let read = self.hash_prefix_chunk(from, u64::MAX, &mut hash)?;
            if read == 0 {
                return Ok(());
            }
            from += read;
        }
    }

    /// Appends received bytes after those kept from the start.
    #[cfg(test)]
    pub(crate) fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let at = self.prefix();
        self.write(at, bytes)
    }

    /// Writes received bytes at `offset`; the record is rewritten every few MiB.
    pub(crate) fn write(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let end = offset + bytes.len() as u64;
        if end > self.size {
            return Err(io::Error::other(OVERRUN));
        }
        write_at(self.file(), offset, bytes)?;
        insert_range(&mut self.received, offset, end);
        self.unrecorded += bytes.len() as u64;
        Ok(())
    }

    /// Whether the next record is due: every few MiB, at most once a second.
    pub(crate) fn record_due(&self) -> bool {
        self.unrecorded >= RECORD_EVERY && self.last_record.elapsed() >= RECORD_GAP
    }

    /// Makes the bytes durable and records them (on the calling thread).
    #[cfg(test)]
    pub(crate) fn sync(&mut self) -> io::Result<()> {
        self.file().sync_all()?;
        self.record()
    }

    /// The ranges in place (tests).
    #[cfg(test)]
    pub(crate) fn received(&self) -> &[(u64, u64)] {
        &self.received
    }

    /// Writes bytes at an offset (tests: a part left with a gap).
    #[cfg(test)]
    pub(crate) fn write_test(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.write(offset, bytes)
    }

    pub(crate) fn record(&mut self) -> io::Result<()> {
        let ranges = self.received.clone();
        self.record_ranges(&ranges)
    }

    /// Records `ranges` (bytes known to be on disk): version 1 for bytes from
    /// the start, version 2 for separate ranges. Past the range limit only
    /// the bytes from the start are recorded.
    pub(crate) fn record_ranges(&mut self, ranges: &[(u64, u64)]) -> io::Result<()> {
        self.unrecorded = 0;
        self.last_record = Instant::now();
        let bytes = match ranges {
            [] => serde_json::to_vec(&Sidecar { version: 1, size: self.size, done: 0, validator: self.validator.clone() }),
            [(0, done)] => serde_json::to_vec(&Sidecar { version: 1, size: self.size, done: *done, validator: self.validator.clone() }),
            ranges if ranges.len() <= RANGES_MAX => serde_json::to_vec(&SidecarRanges {
                version: 2,
                size: self.size,
                received: ranges.iter().map(|&(from, to)| [from, to]).collect(),
                validator: self.validator.clone(),
            }),
            ranges => {
                let done = match ranges.first() {
                    Some(&(0, end)) => end,
                    _ => 0,
                };
                serde_json::to_vec(&Sidecar { version: 1, size: self.size, done, validator: self.validator.clone() })
            }
        }
        .map_err(io::Error::other)?;
        write_record(&self.key.file(&self.root, "json"), &bytes)
    }

    /// Moves the verified part to `target`, replacing what is there (the
    /// content-addressed launcher files repair themselves this way). Across
    /// volumes the bytes are copied next to the target first.
    pub(crate) fn publish_replace(mut self, target: &Path) -> io::Result<()> {
        drop(self.part.take());
        let part = self.key.file(&self.root, "part");
        let renamed = if force_cross_volume() {
            Err(io::Error::from_raw_os_error(CROSS_VOLUME))
        } else {
            fs::rename(&part, target)
        };
        match renamed {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(CROSS_VOLUME) => {
                // A mount point between the parts and the target.
                let parent = target.parent().ok_or_else(|| io::Error::other("下载路径缺少父目录"))?;
                let temporary = parent.join(format!(".launcher-{}.part", uuid::Uuid::new_v4()));
                let mut source = open_leaf(&part, false)?;
                let mut destination = fs::File::create_new(&temporary)?;
                let copied = io::copy(&mut source, &mut destination).and_then(|_| destination.sync_all());
                drop(destination);
                let copied = copied.and_then(|()| fs::rename(&temporary, target));
                if copied.is_err() {
                    let _ = fs::remove_file(&temporary);
                }
                copied?;
                let _ = fs::remove_file(&part);
            }
            Err(error) => return Err(error),
        }
        self.finish();
        Ok(())
    }

    /// Moves the verified part to a vacant `target`, never replacing a file
    /// that appeared there (staged resource files must not be overwritten). A
    /// failed publish leaves the target and the part as they were. On Windows
    /// the no-replace move copies a file across volumes by itself; where a
    /// rename cannot cross volumes, the bytes are copied next to the target
    /// first and moved from there.
    pub(crate) fn publish_new(mut self, target: &Path) -> io::Result<()> {
        drop(self.part.take());
        let part = self.key.file(&self.root, "part");
        let moved = if force_cross_volume() {
            Err(io::Error::from_raw_os_error(CROSS_VOLUME))
        } else {
            crate::storage::publish_archive_file(&part, target)
        };
        match moved {
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(CROSS_VOLUME) => {
                // A mount point between the parts and the target.
                let parent = target.parent().ok_or_else(|| io::Error::other("下载路径缺少父目录"))?;
                let temporary = parent.join(format!(".launcher-{}.part", uuid::Uuid::new_v4()));
                let destination = fs::OpenOptions::new().create_new(true).write(true).open(&temporary)?;
                let copied = (|| {
                    let mut source = open_leaf(&part, false)?;
                    let mut destination = destination;
                    io::copy(&mut source, &mut destination)?;
                    destination.sync_all()?;
                    drop(destination);
                    crate::storage::publish_archive_file(&temporary, target)
                })();
                if copied.is_err() {
                    let _ = fs::remove_file(&temporary);
                }
                copied?;
                let _ = fs::remove_file(&part);
            }
            Err(error) => return Err(error),
        }
        self.finish();
        Ok(())
    }

    /// Removes the part and its record: it can never become the file.
    pub(crate) fn discard(mut self) {
        drop(self.part.take());
        let _ = fs::remove_file(self.key.file(&self.root, "part"));
        self.finish();
    }

    /// Records that the download task `task` uses this part, keeping the
    /// newest `OWNERS_MAX`. Best effort: a clear treats a part without a
    /// readable record as possibly needed by any task that can resume, so an
    /// unreadable record is left as it is.
    pub(crate) fn note_owner(&self, task: &str) {
        if task.is_empty() || task.len() > 64 {
            return;
        }
        let path = self.key.file(&self.root, "owners");
        let mut tasks = match read_owners(&path) {
            Some(tasks) => tasks,
            None if fs::symlink_metadata(&path).is_ok() => return,
            None => Vec::new(),
        };
        if tasks.iter().any(|known| known == task) {
            return;
        }
        tasks.push(task.to_owned());
        let skip = tasks.len().saturating_sub(OWNERS_MAX);
        let tasks = tasks.into_iter().skip(skip).collect();
        let Ok(bytes) = serde_json::to_vec(&Owners { version: 1, tasks }) else { return };
        let _ = write_record(&path, &bytes);
    }

    /// Removes the records while the lock is still held, then releases it.
    fn finish(&mut self) {
        self.finished = true;
        for extension in ["json", "json.tmp", "owners", "owners.tmp"] {
            let _ = fs::remove_file(self.key.file(&self.root, extension));
        }
        if let Some(lock) = self.lock.take() {
            release_lock(lock, &self.key.file(&self.root, "lock"));
        }
    }
}

/// Publishes a verified part on the blocking pool: across volumes this copies
/// the whole file, which must not stall the task that drives the other
/// downloads. Once started, the publish completes even if the caller is dropped.
pub(crate) async fn publish_off_task(part: ResumablePart, target: &Path) -> io::Result<()> {
    let target = target.to_path_buf();
    #[cfg(test)]
    let forced = force_cross_volume();
    tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        FORCE_CROSS_VOLUME.with(|cell| cell.set(forced));
        part.publish_replace(&target)
    })
    .await
    .map_err(io::Error::other)?
}

/// Publishes a verified part to a vacant target on the blocking pool, for the
/// same reason as `publish_off_task`.
pub(crate) async fn publish_new_off_task(part: ResumablePart, target: &Path) -> io::Result<()> {
    let target = target.to_path_buf();
    #[cfg(test)]
    let forced = force_cross_volume();
    tokio::task::spawn_blocking(move || {
        #[cfg(test)]
        FORCE_CROSS_VOLUME.with(|cell| cell.set(forced));
        part.publish_new(&target)
    })
    .await
    .map_err(io::Error::other)?
}

/// ERROR_NOT_SAME_DEVICE on Windows, EXDEV elsewhere.
pub(crate) const CROSS_VOLUME: i32 = if cfg!(windows) { 17 } else { 18 };

#[cfg(test)]
thread_local! {
    pub(crate) static FORCE_CROSS_VOLUME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) fn force_cross_volume() -> bool {
    #[cfg(test)]
    {
        FORCE_CROSS_VOLUME.with(std::cell::Cell::get)
    }
    #[cfg(not(test))]
    {
        false
    }
}

impl Drop for ResumablePart {
    fn drop(&mut self) {
        // Record only what is on disk: after a failed flush the older, smaller
        // record stays, and the next open cuts the part back to it.
        if !self.finished && self.part.as_mut().is_some_and(|part| part.flush().and_then(|()| part.sync_data()).is_ok()) {
            let _ = self.record();
        }
        drop(self.part.take());
        drop(self.lock.take());
    }
}

/// A file transfer fails after this long without data (the spec's stall
/// rule); metadata requests keep their clients' total timeouts.
pub(crate) const STALL: Duration = Duration::from_secs(30);

/// What an attempt is judged by: restarts, kept bytes and their origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mark {
    pub(crate) restarts: u32,
    pub(crate) done: u64,
    pub(crate) origin: String,
}
