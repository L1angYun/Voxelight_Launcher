//! Resuming a world publish on volumes that refuse directory moves.
//!
//! A pending level.dat inside the save and an exclusively locked receipt
//! outside it share a random ID. Neither a folder name nor a .part file alone
//! authorizes a retry. Recovery never deletes or replaces an existing save file.

use crate::{
    content::MAX_WORLD_FILES,
    file_inventory::{collect_files_controlled, sync_checkpoint, FileRecord},
    staging::{stage_lock_options, stage_token},
    state::LauncherState,
    storage::{canonical_game_directory, checked_absolute, publish_archive_file, safe_join},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const CONFLICT: &str = "同名世界已存在，请使用新的世界目录名";

pub(super) struct PendingCopy {
    id: Uuid,
    path: PathBuf,
    lock: fs::File,
}

impl PendingCopy {
    fn receipt_path(target: &Path, id: Uuid) -> Result<PathBuf, String> {
        safe_join(target.parent().ok_or(CONFLICT)?, &format!(".world-import-{id}.lock"))
    }

    fn pending_name(&self) -> String {
        format!(".world-import-{}.part", self.id)
    }

    fn receipt(&self, state: &LauncherState, target: &Path, files: &[FileRecord]) -> Result<[u8; 32], String> {
        let mut hash = Sha256::new();
        hash.update(self.id.as_bytes());
        hash.update(crate::instance_restore::stage_profile(state));
        hash.update(canonical_game_directory(target)?.as_os_str().as_encoded_bytes());
        serde_json::to_writer(&mut hash, files).map_err(|e| e.to_string())?;
        Ok(hash.finalize().into())
    }

    fn matches(&mut self, receipt: &[u8; 32]) -> bool {
        let mut actual = [0; 32];
        self.lock.metadata().is_ok_and(|m| m.len() == 32)
            && self.lock.rewind().is_ok()
            && self.lock.read_exact(&mut actual).is_ok()
            && &actual == receipt
    }

    fn retire(mut self, receipt: &[u8; 32]) {
        if !self.matches(receipt) {
            return;
        }
        // Windows denies unlink while our lock is open. Recheck the name
        // after releasing it and leave a changed or replaced receipt alone.
        drop(self.lock);
        let mut actual = Vec::new();
        if checked_absolute(&self.path).is_ok()
            && fs::File::open(&self.path)
                .and_then(|file| file.take(33).read_to_end(&mut actual))
                .is_ok()
            && actual.as_slice() == receipt
        {
            let _ = fs::remove_file(self.path);
        }
    }

    // Called only on a new import of this name, under the stopped-game write
    // guard. Listing worlds must stay read-only. Do not claim a running copy.
    pub(super) fn find(target: &Path) -> Option<Self> {
        if !target.is_dir() || safe_join(target, "level.dat").ok()?.try_exists().ok()? {
            return None;
        }
        let mut found = None;
        for (index, entry) in fs::read_dir(target).ok()?.enumerate() {
            if index >= MAX_WORLD_FILES * 2 {
                return None;
            }
            let name = entry.ok()?.file_name();
            let Some(id) = name
                .to_str()
                .and_then(|name| stage_token(name.strip_suffix(".part")?, ".world-import-"))
            else {
                continue;
            };
            let path = Self::receipt_path(target, id).ok()?;
            if !path.is_file() {
                continue;
            }
            if found.is_some() {
                return None;
            }
            let lock = stage_lock_options().open(&path).ok()?;
            lock.try_lock().ok()?;
            found = Some(Self { id, path, lock });
        }
        found
    }

    pub(super) fn start(state: &LauncherState, payload: &Path, target: &Path, files: &[FileRecord]) -> Result<(), String> {
        sync_checkpoint(state)?;
        checked_absolute(target)?;
        let id = Uuid::new_v4();
        let path = Self::receipt_path(target, id)?;
        let lock = stage_lock_options().create_new(true).open(&path).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| e.to_string())?;
        let mut owner = Self { id, path, lock };
        let receipt = owner.receipt(state, target, files)?;
        owner
            .lock
            .write_all(&receipt)
            .and_then(|_| owner.lock.sync_all())
            .map_err(|e| e.to_string())?;

        let level = safe_join(payload, "level.dat")?;
        let pending = safe_join(target, &owner.pending_name())?;
        if let Err(error) = fs::create_dir(target) {
            owner.retire(&receipt);
            return Err(error.to_string());
        }
        if let Err(error) = publish_archive_file(&level, &pending) {
            let _ = crate::storage::remove_emptied_dir(target);
            owner.retire(&receipt);
            return Err(error.to_string());
        }
        owner.finish(state, payload, target, files)
    }

    // Match every existing file before writing anything, then check the full
    // result again before publishing level.dat. Missing regions are resumable,
    // unknown or edited files are not.
    fn verified<'a>(&self, state: &LauncherState, target: &Path, files: &'a [FileRecord]) -> Result<HashSet<&'a str>, String> {
        let pending = self.pending_name();
        let mut present = HashSet::new();
        for file in collect_files_controlled(target, Some(state))? {
            if file.relative.eq_ignore_ascii_case("level.dat") {
                return Err(CONFLICT.into());
            }
            let name = if file.relative == pending { "level.dat" } else { &file.relative };
            let index = files
                .binary_search_by(|expected| expected.relative.as_str().cmp(name))
                .map_err(|_| CONFLICT)?;
            let expected = &files[index];
            if file.size != expected.size || file.sha256 != expected.sha256 {
                return Err(CONFLICT.into());
            }
            present.insert(expected.relative.as_str());
        }
        if !present.contains("level.dat") {
            return Err(CONFLICT.into());
        }
        Ok(present)
    }

    pub(super) fn finish(mut self, state: &LauncherState, payload: &Path, target: &Path, files: &[FileRecord]) -> Result<(), String> {
        let receipt = self.receipt(state, target, files)?;
        if !self.matches(&receipt) {
            return Err(CONFLICT.into());
        }
        let present = self.verified(state, target, files)?;
        for file in files {
            if present.contains(file.relative.as_str()) {
                continue;
            }
            sync_checkpoint(state)?;
            let from = safe_join(payload, &file.relative)?;
            let to = safe_join(target, &file.relative)?;
            fs::create_dir_all(to.parent().ok_or(CONFLICT)?).map_err(|e| e.to_string())?;
            publish_archive_file(&from, &to).map_err(|e| e.to_string())?;
            crate::test_points::at(&to, "world-file-published");
        }
        if self.verified(state, target, files)?.len() != files.len() || !self.matches(&receipt) {
            return Err(CONFLICT.into());
        }
        let pending = safe_join(target, &self.pending_name())?;
        let level = safe_join(target, "level.dat")?;
        sync_checkpoint(state)?;
        publish_archive_file(&pending, &level).map_err(|e| e.to_string())?;
        self.retire(&receipt);
        Ok(())
    }
}
