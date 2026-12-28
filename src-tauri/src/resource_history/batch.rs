//! A selection can span all three content folders. Keep its journal in a separate
//! history bucket so older launchers never treat part of it as a single-folder
//! update. The usual status header still governs backup, carry-over and cleanup.

use super::{MAX_JOURNAL_BYTES, RESOURCE_HISTORY, hold, journal_path, save_record};
use crate::{
    errors::{AppError, AppResult, RESOURCE_RECOVERY_REQUIRED},
    file_inventory::{FileRecord, InventoryScope, collect_with_checkpoint, journal_field, journal_head},
    resource_request::{ResourceKind, resource_file_name},
    storage::{checked_absolute, retry_transient_io, safe_join, sha256_controlled, validate_id},
};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, BTreeSet}, fs, io::{self, BufReader, Read, Write}, path::{Path, PathBuf}};

pub(crate) const PREFIX: &str = "batch/";
const INVALID: &str = "Invalid resource update history";
const KINDS: [ResourceKind; 3] = [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader];

pub(crate) fn batch_root(game: &Path) -> Result<PathBuf, String> {
    checked_absolute(game)?;
    safe_join(game, &format!("{RESOURCE_HISTORY}/batches"))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Batch {
    pub id: String,
    pub created_at: String,
    pub status: String,
    pub items: Vec<Item>,
    folders: BTreeMap<String, Folder>,
    /// Set only during a single-item undo. None means all remaining items.
    selected: Option<usize>,
    /// Successful moves back to live during this call only.
    #[serde(skip)]
    restored: usize,
}

#[derive(Serialize, Deserialize)]
struct Folder {
    before: Vec<FileRecord>,
    after: Vec<FileRecord>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Item {
    pub name: String,
    pub file_name: String,
    pub projects: Vec<String>,
    paths: BTreeSet<String>,
    kept: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    restore_with: BTreeSet<String>,
    #[serde(skip)]
    plan: crate::resource_catalog::BatchPlan,
    pub undone: bool,
    pub shared: bool,
}

fn changed(before: &[FileRecord], after: &[FileRecord]) -> BTreeSet<String> {
    let mut remaining: BTreeMap<_, _> = before.iter().map(|file| (&file.relative, file)).collect();
    let mut paths = BTreeSet::new();
    for file in after {
        if remaining.remove(&file.relative) != Some(file) {
            paths.insert(file.relative.clone());
        }
    }
    paths.extend(remaining.into_keys().cloned());
    paths
}

fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    retry_transient_io(|| super::durable_move(from, to, false))
}

fn io_error(error: io::Error) -> String {
    error.to_string()
}

fn unavailable(error: impl ToString) -> AppError {
    let error = error.to_string();
    if error == crate::downloads::CANCELLED { return crate::errors::expected(error); }
    AppError::new("resource.unavailable").with_detail(error)
}

// beta.7 treats a non-directory "before" as unsafe to launch. Without a
// journal it can neither offer individual undo nor sweep this as staging.
// Publish the complete marker before moving anything, and remove it only
// after writing a terminal journal. The batch and mods locks cover both.
fn guard_path(game: &Path, id: &str) -> Result<PathBuf, String> {
    let root = super::history_root(&game.join("mods"))?;
    safe_join(&root, &format!("{id}/before"))
}

fn block_launch(game: &Path, transaction: &Path, id: &str) -> AppResult<()> {
    let guard = guard_path(game, id)?;
    let temp = safe_join(transaction, "launch-guard")?;
    let mut file = fs::File::options().write(true).create_new(true).open(&temp).map_err(unavailable)?;
    write!(file, "voxelight-batch:{id}").map_err(unavailable)?;
    file.sync_all().map_err(unavailable)?;
    drop(file);
    fs::create_dir(guard.parent().ok_or(INVALID)?).map_err(unavailable)?;
    move_file(&temp, &guard).map_err(unavailable)
}

fn unblock_launch(game: &Path, id: &str) -> Result<(), String> {
    let guard = guard_path(game, id)?;
    let dir = guard.parent().ok_or(INVALID)?;
    if guard.try_exists().map_err(io_error)? {
        let expected = format!("voxelight-batch:{id}");
        if fs::metadata(&guard).map_err(io_error)?.len() != expected.len() as u64
            || fs::read(&guard).map_err(io_error)? != expected.as_bytes()
        {
            return Err(INVALID.into());
        }
        retry_transient_io(|| fs::remove_file(&guard)).map_err(io_error)?;
    }
    let _ = fs::remove_dir(dir);
    Ok(())
}

impl Batch {
    pub(crate) fn new(id: String) -> Self {
        Self {
            id, created_at: chrono::Utc::now().to_rfc3339(), status: "staged".into(),
            items: Vec::new(), folders: BTreeMap::new(), selected: None, restored: 0,
        }
    }

    /// A successful selection reserves its destinations and the unchanged
    /// dependencies its provider verified. Reject a later conflicting plan
    /// while it can still be rolled back in the private working copy.
    pub(crate) fn record(
        &mut self, folder: &str, file_name: &str, name: &str, projects: Vec<String>,
        plan: crate::resource_catalog::BatchPlan, mut kept: Vec<String>, before: &[FileRecord], after: &[FileRecord],
    ) -> Result<bool, String> {
        let paths: BTreeSet<_> = changed(before, after).into_iter()
            .map(|path| format!("{folder}/{path}")).collect();
        if paths.is_empty() {
            return Ok(true);
        }
        if self.items.iter().any(|item| {
            !plan.compatible_with(&item.plan, &mut kept)
                || !paths.is_disjoint(&item.paths)
                || paths.intersection(&item.kept).any(|path| !plan.replaces_flexible(&item.plan, path))
        }) {
            return Ok(false);
        }
        let state = self.folders.entry(folder.to_owned()).or_insert_with(|| Folder {
            before: before.to_vec(), after: before.to_vec(),
        });
        if state.after != before {
            return Err(crate::errors::RESOURCE_PLAN_CHANGED.into());
        }
        state.after = after.to_vec();
        self.items.push(Item {
            name: name.into(), file_name: format!("{folder}/{file_name}"), projects,
            paths, plan, kept: kept.into_iter().collect(),
            restore_with: BTreeSet::new(), shared: false, undone: false,
        });
        Ok(true)
    }

    /// A selected file installed by another plan belongs to the very same
    /// undo group. Shared paths disable individual undo for both rows.
    pub(crate) fn include_selection(&mut self, owner: usize, file_name: String, name: &str) {
        if !self.items.iter().any(|item| item.file_name == file_name) {
            self.items.push(Item { file_name, name: name.into(), ..self.items[owner].clone() });
        }
    }

    // Two mods that merely use the same unchanged library remain independent.
    // A shared replacement, or a file still needed by a later item, stays put.
    fn refresh_links(&mut self) {
        for index in 0..self.items.len() {
            let paths = &self.items[index].paths;
            let shared = self.items.iter().enumerate().any(|(other, item)| {
                !item.undone && other != index && (!paths.is_disjoint(&item.paths)
                    || !self.items[index].restore_with.is_disjoint(&item.paths)
                    || other > index && !paths.is_disjoint(&item.kept))
            });
            self.items[index].shared = shared;
        }
    }

    pub(crate) fn save(&self, transaction: &Path) -> Result<(), String> {
        save_record(&transaction.join("journal.json"), self, &self.status)
    }

    fn read(game: &Path, id: &str) -> Result<(Self, PathBuf), String> {
        let path = journal_path(&batch_root(game)?, id)?;
        let file = fs::File::open(&path).map_err(io_error)?;
        if file.metadata().map_err(io_error)?.len() > MAX_JOURNAL_BYTES {
            return Err(INVALID.into());
        }
        let mut batch: Self = serde_json::from_reader(BufReader::new(file).take(MAX_JOURNAL_BYTES))
            .map_err(|_| INVALID)?;
        if batch.id != id || batch.folders.keys().any(|folder| !KINDS.iter().any(|kind| kind.folder() == folder)) {
            return Err(INVALID.into());
        }
        batch.refresh_links();
        Ok((batch, path.parent().ok_or(INVALID)?.to_owned()))
    }

    /// Verify the entire private game once before extracting changed files.
    pub(crate) fn prepare(
        &mut self, transaction: &Path, checkpoint: &dyn Fn() -> Result<(), String>,
    ) -> Result<(), String> {
        let work = safe_join(transaction, "work")?;
        for (folder, state) in &self.folders {
            let source = safe_join(&work, folder)?;
            if collect_with_checkpoint(&source, InventoryScope::All, checkpoint)? != state.after {
                return Err(crate::errors::RESOURCE_PLAN_CHANGED.into());
            }
            let paths = changed(&state.before, &state.after);
            for file in state.after.iter().filter(|file| paths.contains(&file.relative)) {
                checkpoint()?;
                let path = safe_join(&source, &file.relative)?;
                fs::File::options().write(true).open(&path).and_then(|file| file.sync_all()).map_err(io_error)?;
                let target = safe_join(transaction, &format!("after/{folder}/{}", file.relative))?;
                fs::create_dir_all(target.parent().ok_or(INVALID)?).map_err(io_error)?;
                move_file(&path, &target).map_err(io_error)?;
            }
        }
        super::remove_folder(&work).map_err(io_error)?;
        // Resolve old pins and exclusions after all plans are known, in either
        // selection order. Persist only the paths required for undo.
        let removed: BTreeMap<_, _> = self.items.iter().flat_map(|item| &item.plan.removed)
            .map(|(_, version, path)| (version.clone(), path.clone())).collect();
        let replacements: Vec<_> = self.items.iter().flat_map(|item| item.plan.replacements.iter().cloned()).collect();
        for item in &mut self.items {
            for (project, version, path) in &replacements {
                if item.plan.restore_excludes.iter().any(|(id, pin)| {
                    (id.is_some() || pin.is_some()) && id.as_ref().is_none_or(|id| id == project)
                        && pin.as_ref().is_none_or(|pin| pin == version)
                }) {
                    item.restore_with.insert(path.clone());
                }
            }
            item.restore_with.extend(item.plan.restore_pins.iter().filter_map(|id| removed.get(id).cloned()));
        }
        self.refresh_links();
        self.created_at = chrono::Utc::now().to_rfc3339();
        Ok(())
    }

    // A second launcher can be about to commit a conventional update.
    // Share its locks until the last move or recovery is durable.
    fn hold_folders(&self, game: &Path) -> Result<Vec<fs::File>, String> {
        let mut folders: BTreeSet<_> = self.folders.keys().map(String::as_str).collect();
        folders.insert("mods");
        folders.into_iter().map(|folder| {
            let root = super::history_root(&safe_join(game, folder)?)?;
            fs::create_dir_all(&root).map_err(io_error)?;
            hold(&root)
        }).collect()
    }

    fn conflict(&self, paths: BTreeSet<String>) -> AppError {
        let mut names: Vec<_> = self.items.iter().filter(|item| !item.paths.is_disjoint(&paths))
            .map(|item| item.name.clone()).collect();
        names.extend(paths);
        AppError::new("resource.batchConflict").with_param("names", names.join(", "))
    }

    /// As for single updates, a later edit anywhere in an affected folder
    /// refuses undo. Already undone items contribute their original files.
    fn verify_live(
        &self, game: &Path, updating: bool, checkpoint: &dyn Fn() -> Result<(), String>,
    ) -> AppResult<()> {
        let undone: BTreeSet<_> = self.items.iter().filter(|item| item.undone).flat_map(|item| &item.paths).collect();
        let mut conflicts = BTreeSet::new();
        for (folder, state) in &self.folders {
            let original = |file: &&FileRecord| updating || undone.contains(&format!("{folder}/{}", file.relative));
            let expected: Vec<_> = state.before.iter().filter(original)
                .chain(state.after.iter().filter(|file| !original(file))).cloned().collect();
            let directory = safe_join(game, folder)?;
            let actual = if directory.try_exists().map_err(unavailable)? {
                collect_with_checkpoint(&directory, InventoryScope::All, checkpoint).map_err(unavailable)?
            } else {
                conflicts.insert(folder.clone());
                Vec::new()
            };
            conflicts.extend(changed(&expected, &actual).into_iter().map(|path| format!("{folder}/{path}")));
        }
        if conflicts.is_empty() { Ok(()) } else { Err(self.conflict(conflicts)) }
    }

    /// Each file is either live or beside the journal in before/ or after/.
    /// Park all outgoing files before restoring any incoming ones,
    /// including replacements with identical names and case-only renames.
    fn moves(&self, game: &Path, transaction: &Path, undo: bool) -> Result<Vec<Transfer>, String> {
        let selected: BTreeSet<_> = self.items.iter().enumerate()
            .filter(|(index, item)| !item.undone && self.selected.is_none_or(|choice| choice == *index))
            .flat_map(|(_, item)| &item.paths).collect();
        let mut moves = Vec::new();
        for (folder, state) in &self.folders {
            let kind = KINDS.into_iter().find(|kind| kind.folder() == folder).ok_or(INVALID)?;
            let paths = changed(&state.before, &state.after);
            for (bank, files, park) in [("before", &state.before, !undo), ("after", &state.after, undo)] {
                for file in files.iter().filter(|file| paths.contains(&file.relative)) {
                    let relative = format!("{folder}/{}", file.relative);
                    if !selected.contains(&relative) {
                        continue;
                    }
                    validate_id(&file.relative)?;
                    if !kind.accepts(resource_file_name(&file.relative).0) {
                        return Err(INVALID.into());
                    }
                    moves.push(Transfer {
                        live: safe_join(game, &relative)?,
                        saved: safe_join(transaction, &format!("{bank}/{relative}"))?,
                        hash: file.sha256.clone(), relative, park,
                    });
                }
            }
        }
        moves.sort_by_key(|step| !step.park);
        if moves.is_empty() { return Err(INVALID.into()); }
        Ok(moves)
    }

    pub(crate) fn publish(
        &mut self, game: &Path, transaction: &Path,
        require_no_pending: impl Fn(&Path) -> Result<(), String>,
        checkpoint: &dyn Fn() -> Result<(), String>,
        begin_commit: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<()> {
        self.apply(game, transaction, None, require_no_pending, checkpoint, begin_commit, move_file)
    }

    pub(crate) fn restored_files(&self) -> usize {
        self.restored
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self, game: &Path, transaction: &Path, selected: Option<usize>,
        require_no_pending: impl Fn(&Path) -> Result<(), String>,
        checkpoint: &dyn Fn() -> Result<(), String>,
        begin_commit: impl FnOnce() -> AppResult<()>,
        mut rename: impl FnMut(&Path, &Path) -> io::Result<()>,
    ) -> AppResult<()> {
        let undo = match self.status.as_str() {
            "committed" => true,
            "staged" if selected.is_none() => false,
            _ => return Err(INVALID.into()),
        };
        if let Some(index) = selected {
            let item = self.items.get(index).ok_or(INVALID)?;
            if item.undone || item.shared {
                return Err(INVALID.into());
            }
        }
        let _folders = self.hold_folders(game)?;
        if !undo {
            for folder in self.folders.keys() {
                require_no_pending(&safe_join(game, folder)?)?;
            }
        }
        self.verify_live(game, !undo, checkpoint)?;
        self.selected = selected;
        let moves = self.moves(game, transaction, undo)?;
        for step in &moves {
            if step.park {
                if step.saved.try_exists().map_err(unavailable)? {
                    return Err(INVALID.into());
                }
            } else {
                step.verify(self, &step.saved, checkpoint)?;
            }
        }
        begin_commit()?;
        // From this durable intent through the final journal write there is
        // no cancellation. On any error the very same recovery runs now.
        self.status = if undo { "rollingBack" } else { "committing" }.into();
        self.save(transaction)?;
        let commit = || -> AppResult<()> {
            block_launch(game, transaction, &self.id)?;
            crate::test_points::at(game, "batch-publication");
            for step in moves {
                step.execute(self, &mut rename)?;
                if undo && !step.park { self.restored += 1; }
            }
            if undo {
                for (index, item) in self.items.iter_mut().enumerate() {
                    if selected.is_none_or(|choice| choice == index) {
                        item.undone = true;
                    }
                }
            }
            self.refresh_links();
            self.selected = None;
            self.status = if self.items.iter().all(|item| item.undone) { "rolledBack" } else { "committed" }.into();
            self.verify_live(game, false, &|| Ok(()))?;
            self.save(transaction)?;
            Ok(())
        };
        if let Err(error) = commit() {
            recover_locked(game, &self.id)?;
            return Err(error);
        }
        // The terminal journal and files are durable. A locked launch marker
        // is now a retryable cleanup, never a reason to replay the update.
        if let Err(error) = unblock_launch(game, &self.id) {
            eprintln!("[voxelight/resources] launch marker cleanup pending: {error}");
        }
        Ok(())
    }

    pub(crate) fn cleanup_pending(&self, game: &Path) -> bool {
        matches!(self.status.as_str(), "committed" | "rolledBack" | "recovered")
            && guard_path(game, &self.id).and_then(|path| path.try_exists().map_err(io_error)).unwrap_or(true)
    }
}

struct Transfer {
    live: PathBuf,
    saved: PathBuf,
    hash: String,
    relative: String,
    park: bool,
}

impl Transfer {
    fn verify(&self, batch: &Batch, path: &Path, checkpoint: &dyn Fn() -> Result<(), String>) -> AppResult<()> {
        checked_absolute(path)?;
        if !path.try_exists().map_err(unavailable)? || sha256_controlled(path, checkpoint).map_err(unavailable)? != self.hash {
            return Err(batch.conflict(BTreeSet::from([self.relative.clone()])));
        }
        Ok(())
    }

    fn execute(&self, batch: &Batch, rename: &mut impl FnMut(&Path, &Path) -> io::Result<()>) -> AppResult<()> {
        let (from, to) = if self.park { (&self.live, &self.saved) } else { (&self.saved, &self.live) };
        // A restored ZIP lacks directories that were empty at backup time.
        checked_absolute(to)?;
        fs::create_dir_all(to.parent().ok_or(INVALID)?).map_err(unavailable)?;
        checked_absolute(to)?;
        self.verify(batch, from, &|| Ok(()))?;
        if let Err(error) = rename(from, to) {
            if error.kind() == io::ErrorKind::AlreadyExists {
                return Err(batch.conflict(BTreeSet::from([self.relative.clone()])));
            }
            return Err(unavailable(error));
        }
        if let Err(error) = self.verify(batch, to, &|| Ok(())) {
            // A concurrent edit travelled with the file. Never replace a new
            // occupant of the original path, even during compensation.
            let _ = move_file(to, from);
            return Err(error);
        }
        Ok(())
    }
}

pub(crate) fn rollback(game: &Path, id: &str, selected: Option<usize>) -> AppResult<Batch> {
    let _held = hold(&batch_root(game)?)?;
    require_idle(game)?;
    let (mut batch, transaction) = Batch::read(game, id)?;
    if batch.status != "committed" { return Err(INVALID.into()); }
    batch.apply(game, &transaction, selected, |_| Ok(()), &|| Ok(()), || Ok(()), move_file)?;
    Ok(batch)
}

fn recover_locked(game: &Path, id: &str) -> AppResult<Batch> {
    compensate(game, id).map_err(|error| {
        if error.code == crate::errors::RESOURCE_RECOVERY_NOT_NEEDED {
            return error;
        }
        let detail = error.detail.or_else(|| error.params.get("names")?.as_str().map(str::to_owned));
        AppError::new(crate::errors::RESOURCE_RECOVERY_INCOMPLETE).with_detail(detail.unwrap_or(error.code))
    })
}

fn compensate(game: &Path, id: &str) -> AppResult<Batch> {
    let (mut batch, transaction) = Batch::read(game, id)?;
    let undo = match batch.status.as_str() {
        "committing" => false,
        "rollingBack" => true,
        "staged" => {
            // No live file has moved yet.
            super::remove_folder(&safe_join(&transaction, "work")?).map_err(io_error)?;
            super::remove_folder(&safe_join(&transaction, "after")?).map_err(io_error)?;
            // A staged batch never affected the instance. Do not turn it
            // into a visible history row, even if cleanup has to be retried.
            batch.items.clear();
            batch.status = "recovered".into();
            batch.save(&transaction)?;
            let _ = super::remove(&batch_root(game)?, &transaction);
            return Ok(batch);
        }
        _ => return Err(AppError::new(crate::errors::RESOURCE_RECOVERY_NOT_NEEDED)),
    };
    // Reconstruct the state at the start of the operation. The presence of
    // each saved file says whether the corresponding rename already happened.
    // Repeating this after another interruption makes the same decision.
    for step in batch.moves(game, &transaction, !undo)? {
        let saved = step.saved.try_exists().map_err(io_error)?;
        // If the original was never parked (or has already been put back),
        // it still belongs to the player. A concurrent edit there must not
        // prevent reversal of the other moves.
        if saved != step.park {
            step.execute(&batch, &mut move_file)?;
            if !step.park { batch.restored += 1; }
        }
    }
    batch.selected = None;
    batch.status = if undo { "committed" } else { "recovered" }.into();
    batch.save(&transaction)?;
    unblock_launch(game, id)?;
    // A crash before publishing the blocker could leave its private file.
    let _ = fs::remove_file(transaction.join("launch-guard"));
    Ok(batch)
}

pub(crate) fn recover(game: &Path, id: &str) -> AppResult<Batch> {
    let _held = hold(&batch_root(game)?)?;
    let (batch, _) = Batch::read(game, id)?;
    let _folders = batch.hold_folders(game)?;
    if batch.cleanup_pending(game) {
        unblock_launch(game, id).map_err(unavailable)?;
        return Ok(batch);
    }
    recover_locked(game, id)
}

fn entries(game: &Path) -> Result<Vec<String>, String> {
    let root = batch_root(game)?;
    let entries = match retry_transient_io(|| fs::read_dir(&root)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(error)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|name| crate::staging::stage_token(name, "").is_some()) else { continue };
        found.push(id.to_owned());
    }
    Ok(found)
}

fn status(game: &Path, id: &str) -> Result<Option<String>, String> {
    let path = journal_path(&batch_root(game)?, id)?;
    let head = journal_head(path.parent().ok_or(INVALID)?).map_err(io_error)?;
    if head.is_empty() && !path.try_exists().map_err(io_error)? {
        return Ok(None);
    }
    match journal_field(&head, "status") {
        Some(value @ ("staged" | "committing" | "rollingBack" | "committed" | "rolledBack" | "recovered")) =>
            Ok(Some(value.to_owned())),
        _ => Err(format!("{}batches/{id}", crate::errors::RESOURCE_HISTORY_UNREADABLE_PREFIX)),
    }
}

pub(super) fn readable(root: &Path, id: &str) -> bool {
    let Some(game) = root.parent().and_then(Path::parent) else { return false };
    Batch::read(game, id).is_ok()
}

fn interrupted(status: &str) -> bool {
    matches!(status, "committing" | "rollingBack")
}

pub(crate) fn require_idle(game: &Path) -> Result<(), String> {
    for id in entries(game)? {
        if status(game, &id)?.as_deref().is_some_and(interrupted) {
            return Err(RESOURCE_RECOVERY_REQUIRED.into());
        }
    }
    Ok(())
}

/// Only listing tolerates a damaged record. Never act on a placeholder.
pub(crate) fn list(game: &Path) -> Result<Vec<Result<(Batch, PathBuf), String>>, String> {
    let mut rows = Vec::new();
    for id in entries(game)? {
        match status(game, &id) {
            Ok(None) => continue,
            Ok(Some(status)) if status == "staged" => continue,
            _ => {}
        }
        match Batch::read(game, &id) {
            Ok((batch, _)) if batch.items.is_empty() => continue,
            Ok(row) => rows.push(Ok(row)),
            Err(_) => rows.push(Err(id)),
        }
    }
    Ok(rows)
}

pub(crate) fn recover_interrupted(state: &crate::state::LauncherState, game: &Path) -> Result<(), String> {
    for id in entries(game)? {
        let Some(status) = status(game, &id)? else { continue };
        if interrupted(&status) || status == "staged" {
            crate::instance_guards::require_directory_available(state, game)?;
            state.games.require_directory_stopped(game, None, false)?;
            recover(game, &id).map_err(|error| error.detail.unwrap_or(error.code))?;
        } else if guard_path(game, &id)?.try_exists().map_err(io_error)? {
            let _held = hold(&batch_root(game)?)?;
            let (batch, _) = Batch::read(game, &id)?;
            let _folders = batch.hold_folders(game)?;
            if matches!(batch.status.as_str(), "committed" | "rolledBack" | "recovered") {
                unblock_launch(game, &id)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
