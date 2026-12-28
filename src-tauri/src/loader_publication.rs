//! A loader publishes several files into a shared library tree and one profile.
//! The private journal is per canonical game root, never supplied by a pack.
//! Callers hold the operation lock, including during scans after a reconnect.

use crate::{
    errors::{LOADER_ROLLBACK_BACKUP_SEPARATOR, LOADER_ROLLBACK_FAILED_PREFIX},
    loader_profiles::{profile_hash, sha1_file, ProfilePlan},
    loader_switch::owned_profile_key,
    state::LauncherState,
    storage::{configured_game_root, publish_archive_file, retry_transient_io, safe_join, sha256_bytes, validate_id},
    verified_downloads::Download,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, io::{Read, Write}, path::{Path, PathBuf}};
use uuid::Uuid;

const INVALID: &str = "加载器依赖恢复记录无效";
const CHANGED: &str = "加载器依赖或版本配置已被更改，已保留现有文件";
const MAX_RECORD: u64 = 64 * 1024 * 1024;

fn move_new(from: &Path, to: &Path) -> Result<(), String> {
    retry_transient_io(|| publish_archive_file(from, to)).map_err(|e| e.to_string())
}

fn hash(path: &Path) -> Result<Option<String>, String> {
    match fs::symlink_metadata(path) {
        Ok(file) if file.is_file() && !crate::storage::linked(&file) => sha1_file(path).map(Some),
        Ok(_) => Err(CHANGED.into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Library {
    path: String,
    #[serde(deserialize_with = "Option::deserialize")]
    original: Option<String>,
    replacement: String,
    token: Uuid,
    // Before the journal takes over only this attempt owns the copy.
    #[serde(skip)]
    preparing: Option<PathBuf>,
}

impl Drop for Library {
    fn drop(&mut self) {
        if let Some(path) = self.preparing.take() {
            crate::download_io::remove_part(&path);
        }
    }
}

struct Paths {
    live: PathBuf,
    temporary: PathBuf,
    backup: PathBuf,
}

impl Library {
    fn paths(&self, root: &Path) -> Result<Paths, String> {
        let live = safe_join(&safe_join(root, "libraries")?, &self.path)?;
        let folder = live.parent().ok_or(INVALID)?;
        let temporary = safe_join(folder, &format!(".launcher-{}.tmp", self.token))?;
        let backup = safe_join(folder, &format!(".launcher-{}.bak", self.token))?;
        Ok(Paths { live, temporary, backup })
    }

    /// Prepare every copy before recording the list. If its private temporary
    /// still exists at recovery, this copy never took the live name (or was
    /// already moved back). Even an identical later arrival is left alone.
    pub(crate) fn copy(root: &Path, source: &Path, live: Download, path: String) -> Result<(Self, Download), String> {
        let mut part = Self {
            path, original: hash(&live.path)?, replacement: live.sha1.clone(),
            token: Uuid::new_v4(), preparing: None,
        };
        let Paths { temporary, backup, .. } = part.paths(root)?;
        fs::create_dir_all(temporary.parent().ok_or(INVALID)?).map_err(|e| e.to_string())?;
        if backup.try_exists().map_err(|e| e.to_string())? {
            return Err(CHANGED.into());
        }
        let mut input = fs::File::open(source).map_err(|e| e.to_string())?;
        let mut output = fs::File::create_new(&temporary).map_err(|e| e.to_string())?;
        part.preparing = Some(temporary.clone());
        std::io::copy(&mut input, &mut output).and_then(|_| output.sync_all()).map_err(|e| e.to_string())?;
        Ok((part, Download { path: temporary, ..live }))
    }

    pub(crate) fn publish(&self, root: &Path) -> Result<(), String> {
        let Paths { live, temporary, backup } = self.paths(root)?;
        if hash(&temporary)?.as_ref() != Some(&self.replacement) {
            return Err(CHANGED.into());
        }
        if self.original.is_some() {
            move_new(&live, &backup)?;
            if hash(&backup)? != self.original {
                move_new(&backup, &live)?;
                return Err(CHANGED.into());
            }
        }
        move_new(&temporary, &live)
    }

    fn restore(&self, paths: &Paths) -> Result<(), String> {
        let Paths { live, temporary, backup } = paths;
        let parked = hash(backup)?;
        if parked.is_some() && parked != self.original {
            return Err(CHANGED.into());
        }
        let pending = temporary.try_exists().map_err(|e| e.to_string())?;
        if pending && self.original.is_none() {
            return Ok(());
        }
        let current = hash(live)?;
        if current == self.original {
            return Ok(());
        }
        if parked != self.original {
            return Err(CHANGED.into());
        }
        if let Some(current) = current {
            if pending || current != self.replacement {
                return Err(CHANGED.into());
            }
            // Park, verify and only then restore into a vacancy. The journal
            // still describes both names if recovery itself is interrupted.
            move_new(live, temporary)?;
            if hash(temporary)?.as_ref() != Some(&self.replacement) {
                move_new(temporary, live)?;
                return Err(CHANGED.into());
            }
        }
        if parked.is_some() {
            move_new(backup, live)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
struct Journal {
    root: String,
    profile: String,
    #[serde(deserialize_with = "Option::deserialize")]
    original: Option<String>,
    replacement: String,
    files: Vec<Library>,
    // Do not retire a different record that took this transaction's name.
    #[serde(skip)]
    digest: String,
}

fn journal_path(state: &LauncherState, root: &Path) -> Result<PathBuf, String> {
    let key = sha256_bytes(owned_profile_key(root).as_bytes());
    safe_join(&state.data_dir, &format!("installers/publication-{key}.json"))
}

impl Journal {
    fn validate(&self, root: &Path) -> Result<(), String> {
        validate_id(&self.profile)?;
        let digest = |hash: &str| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
        if self.root != owned_profile_key(root) || !digest(&self.replacement)
            || self.original.as_deref().is_some_and(|hash| !digest(hash))
            || self.files.is_empty() || self.files.len() > 50_000
        {
            return Err(INVALID.into());
        }
        let mut names = HashSet::new();
        for file in &self.files {
            let paths = file.paths(root)?;
            if file.preparing.is_some() && (!paths.temporary.is_file()
                || paths.backup.try_exists().map_err(|e| e.to_string())?
                || paths.live.try_exists().map_err(|e| e.to_string())? != file.original.is_some())
            {
                return Err(CHANGED.into());
            }
            if !crate::sources::valid_sha1(&file.replacement)
                || file.original.as_deref().is_some_and(|hash| !crate::sources::valid_sha1(hash) || hash == file.replacement)
                || [paths.live, paths.temporary, paths.backup].iter().any(|path| !names.insert(owned_profile_key(path)))
            {
                return Err(INVALID.into());
            }
        }
        Ok(())
    }

    fn read(path: &Path, root: &Path) -> Result<Self, String> {
        crate::storage::checked_absolute(path)?;
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        file.take(MAX_RECORD + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(INVALID.into());
        }
        let mut journal: Self = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        journal.digest = sha256_bytes(&bytes);
        journal.validate(root)?;
        Ok(journal)
    }

    fn save(&mut self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(&self).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_RECORD {
            return Err(INVALID.into());
        }
        self.digest = sha256_bytes(&bytes);
        fs::create_dir_all(path.parent().ok_or(INVALID)?).map_err(|e| e.to_string())?;
        let temporary = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
        let mut file = fs::File::create_new(&temporary).map_err(|e| e.to_string())?;
        let written = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        if let Err(error) = written.map_err(|e| e.to_string()).and_then(|()| move_new(&temporary, path)) {
            crate::download_io::remove_part(&temporary);
            return Err(error);
        }
        for file in &mut self.files {
            file.preparing = None;
        }
        Ok(())
    }

    fn recover(&self, root: &Path, path: &Path) -> Result<(), String> {
        let profile = profile_hash(root, &self.profile)?;
        if profile == self.original {
            let mut failed = None;
            for file in self.files.iter().rev() {
                let paths = file.paths(root)?;
                if let Err(mut error) = file.restore(&paths) {
                    if paths.backup.is_file() {
                        error.push_str(LOADER_ROLLBACK_BACKUP_SEPARATOR);
                        error.push_str(&paths.backup.to_string_lossy());
                    }
                    failed.get_or_insert(error);
                }
            }
            if let Some(error) = failed {
                return Err(error);
            }
        } else {
            if profile.as_ref() != Some(&self.replacement) {
                return Err(CHANGED.into());
            }
            for file in &self.files {
                if hash(&file.paths(root)?.live)?.as_ref() != Some(&file.replacement) {
                    return Err(CHANGED.into());
                }
            }
        }
        self.retire(root, path)
    }

    /// The rename is the commit point for a retained, byte-identical profile.
    /// For a changed profile, its own atomic replacement already committed it.
    /// After this rename a retry can clean private copies but never touch live files.
    fn retire(&self, root: &Path, path: &Path) -> Result<(), String> {
        let done = path.with_extension("done");
        if crate::storage::sha256(path)? != self.digest {
            return Err(CHANGED.into());
        }
        move_new(path, &done)?;
        if let Err(error) = self.cleanup(root, &done) {
            eprintln!("[voxelight/loaders] library cleanup deferred: {error}");
        }
        Ok(())
    }

    fn cleanup(&self, root: &Path, done: &Path) -> Result<(), String> {
        for file in &self.files {
            let paths = file.paths(root)?;
            for (path, expected) in [(paths.backup, file.original.as_ref()), (paths.temporary, Some(&file.replacement))] {
                let Some(expected) = expected else { continue };
                if hash(&path)?.as_ref() == Some(expected) {
                    retry_transient_io(|| fs::remove_file(&path)).map_err(|e| e.to_string())?;
                }
            }
        }
        if crate::storage::sha256(done)? != self.digest {
            return Err(CHANGED.into());
        }
        retry_transient_io(|| fs::remove_file(done)).map_err(|e| e.to_string())
    }
}

pub(crate) struct Publication<'a> {
    root: &'a Path,
    path: PathBuf,
    journal: Journal,
    active: bool,
}

impl<'a> Publication<'a> {
    pub(crate) fn begin(state: &LauncherState, root: &'a Path, profile: &ProfilePlan, files: Vec<Library>) -> Result<Self, String> {
        let path = journal_path(state, root)?;
        if path.with_extension("done").try_exists().map_err(|e| e.to_string())? {
            return Err(format!("{LOADER_ROLLBACK_FAILED_PREFIX}{CHANGED}"));
        }
        let mut journal = Journal {
            root: owned_profile_key(root),
            profile: profile.id.clone(),
            original: profile.original.clone(),
            replacement: profile.bytes.as_deref().map(sha256_bytes).or_else(|| profile.original.clone()).ok_or(INVALID)?,
            files,
            digest: String::new(),
        };
        journal.validate(root)?;
        journal.save(&path)?;
        Ok(Self { root, path, journal, active: true })
    }

    pub(crate) fn files(&self) -> &[Library] {
        &self.journal.files
    }

    pub(crate) fn finish(mut self, result: Result<String, String>) -> Result<String, String> {
        if result.is_ok() {
            self.journal.retire(self.root, &self.path)?;
            self.active = false;
        } else {
            self.active = false;
            self.journal.recover(self.root, &self.path)
                .map_err(|e| format!("{LOADER_ROLLBACK_FAILED_PREFIX}{e}"))?;
        }
        result
    }
}

impl Drop for Publication<'_> {
    fn drop(&mut self) {
        if self.active {
            let _ = self.journal.recover(self.root, &self.path);
        }
    }
}

/// A normal launch can share a library tree with a running game. Only an
/// outstanding publication requires exclusive access before the tree is used.
pub(crate) fn recover(state: &LauncherState, root: &Path) -> Result<(), String> {
    let path = journal_path(state, root)?;
    let done = path.with_extension("done");
    let pending = path.try_exists().map_err(|e| e.to_string())?;
    if done.try_exists().map_err(|e| e.to_string())? {
        if pending {
            return Err(format!("{LOADER_ROLLBACK_FAILED_PREFIX}{INVALID}"));
        }
        if !root.is_dir() || state.games.require_root_stopped(root).is_err() {
            return Ok(());
        }
        if let Err(error) = Journal::read(&done, root).and_then(|journal| journal.cleanup(root, &done)) {
            eprintln!("[voxelight/loaders] library cleanup deferred: {error}");
        }
    }
    if !pending {
        return Ok(());
    }
    state.games.require_root_stopped(root)?;
    if !root.is_dir() {
        return Err(format!("{LOADER_ROLLBACK_FAILED_PREFIX}{CHANGED}"));
    }
    Journal::read(&path, root).and_then(|journal| journal.recover(root, &path))
        .map_err(|e| format!("{LOADER_ROLLBACK_FAILED_PREFIX}{e}"))
}

/// Called by the first scan after game-process recovery and on later refreshes.
/// A busy or offline folder cannot prevent the other folders from loading.
pub(crate) fn recover_configured_roots(state: &LauncherState) {
    let Ok(folder) = safe_join(&state.data_dir, "installers") else { return };
    let Ok(entries) = fs::read_dir(folder) else { return };
    if !entries.flatten().any(|entry| entry.file_name().to_string_lossy().starts_with("publication-")) {
        return;
    }
    let Ok(data) = state.snapshot() else { return };
    for folder in data.config.game_folder_roots() {
        let Ok(root) = configured_game_root(Path::new(&folder)) else { continue };
        if let Err(error) = recover(state, &root) {
            eprintln!("[voxelight/loaders] library recovery deferred: {error}");
        }
    }
}
