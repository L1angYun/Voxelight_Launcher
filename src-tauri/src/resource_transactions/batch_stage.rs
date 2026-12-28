//! A batch owns one verified copy per content folder. Individual attempts
//! park only the files they displace. The batch journal is still the only
//! transaction that can move live files.

use super::{FileRecord, LauncherState, checked_absolute, retry_transient_io, safe_join, validate_id};
use crate::{
    errors::RESOURCE_PLAN_CHANGED,
    file_inventory::{InventoryScope, collect_with_checkpoint},
    staging::StagingDirectory,
    storage::{publish_archive_file, sha256_controlled},
};
use std::{collections::{BTreeMap, HashMap, HashSet}, fs, future::Future, path::{Path, PathBuf}};

/// Only the batch builder supplies a working copy. An ordinary installation
/// always takes the full journaled path, regardless of its directory name.
pub(crate) struct InstallTarget<'a> {
    pub path: &'a Path,
    pub(super) working: Option<&'a mut WorkingFolder>,
    pub(super) destinations: Vec<String>,
}

impl<'a> From<&'a Path> for InstallTarget<'a> {
    fn from(path: &'a Path) -> Self {
        Self { path, working: None, destinations: Vec::new() }
    }
}

impl<'a> From<&'a PathBuf> for InstallTarget<'a> {
    fn from(path: &'a PathBuf) -> Self { path.as_path().into() }
}

impl<'a> InstallTarget<'a> {
    pub(crate) fn private(path: &'a Path, working: &'a mut WorkingFolder) -> Self {
        Self { path, working: Some(working), destinations: Vec::new() }
    }

    pub(crate) fn with_destinations(mut self, names: impl Iterator<Item = String>) -> Self {
        if self.working.is_some() {
            self.destinations.extend(names);
        }
        self
    }
}

pub(crate) struct WorkingFolder {
    files: Vec<FileRecord>,
    pub(super) hashes: HashMap<String, String>,
    pending: Option<Attempt>,
}

struct Attempt {
    parked: StagingDirectory,
    destinations: Vec<String>,
    projects: Vec<String>,
    after: Vec<FileRecord>,
}

impl WorkingFolder {
    pub(crate) fn new(files: Vec<FileRecord>) -> Self {
        Self { files, hashes: HashMap::new(), pending: None }
    }

    /// Leave a rejected attempt available for rollback even if the provider
    /// failed between parking the first file and finishing the download.
    pub(super) async fn apply<T, F, Fut>(
        &mut self, state: &LauncherState, directory: &Path, destinations: Vec<String>, projects: Vec<String>,
        matches_plan: impl FnOnce(&[FileRecord], &[FileRecord], &Path) -> bool, apply: F,
    ) -> Result<(String, T), String>
    where
        F: FnOnce(PathBuf, PathBuf) -> Fut,
        Fut: Future<Output = Result<T, String>>,
    {
        if self.pending.is_some() { return Err(RESOURCE_PLAN_CHANGED.into()); }
        let id = uuid::Uuid::new_v4().to_string();
        let parent = directory.parent().ok_or(RESOURCE_PLAN_CHANGED)?;
        let parked = StagingDirectory::create(safe_join(parent, &format!("removed-{id}"))?)?;
        let attempt = self.pending.insert(Attempt { parked, destinations, projects, after: Vec::new() });
        let output = apply(directory.to_owned(), attempt.parked.path().to_owned()).await?;
        state.control.checkpoint().await?;
        let path = directory.to_owned();
        let removed = attempt.parked.path().to_owned();
        let names = attempt.destinations.clone();
        let check = state.control.blocking_checkpoint();
        let (parked, incoming) = tokio::task::spawn_blocking(move || -> Result<_, String> {
            let parked = collect_with_checkpoint(&removed, InventoryScope::All, &check)?;
            // Directory entries preserve the actual spelling on case-insensitive
            // filesystems. A lookup by the requested spelling alone can find a
            // different, retained file and make a rejected plan appear valid.
            let mut expected: HashSet<_> = names.into_iter().collect();
            let mut incoming = Vec::new();
            for entry in fs::read_dir(&path).map_err(|error| error.to_string())? {
                if expected.is_empty() { break; }
                check()?;
                let name = entry.map_err(|error| error.to_string())?.file_name();
                let Some(relative) = name.to_str().and_then(|name| expected.take(name)) else { continue };
                validate_id(&relative)?;
                let file = safe_join(&path, &relative)?;
                let size = fs::metadata(&file).map_err(|error| error.to_string())?.len();
                incoming.push(FileRecord { relative, size, sha256: sha256_controlled(&file, &check)? });
            }
            if !expected.is_empty() { return Err(RESOURCE_PLAN_CHANGED.into()); }
            Ok((parked, incoming))
        }).await.map_err(|error| error.to_string())??;

        // Derive the inventory from the previous verified state and only the
        // provider's declared destinations. Never absorb an unrelated edit.
        let mut files: BTreeMap<_, _> = self.files.iter().map(|file| (file.relative.as_str(), file)).collect();
        for old in &parked {
            if files.remove(old.relative.as_str()) != Some(old) {
                return Err(RESOURCE_PLAN_CHANGED.into());
            }
        }
        for new in &incoming {
            if files.insert(&new.relative, new).is_some_and(|old| old != new) {
                return Err(RESOURCE_PLAN_CHANGED.into());
            }
        }
        let after: Vec<_> = files.into_values().cloned().collect();
        if !matches_plan(&self.files, &after, directory) {
            return Err(RESOURCE_PLAN_CHANGED.into());
        }
        state.control.checkpoint().await?;
        attempt.after = after;
        Ok((id, output))
    }

    /// Only accepted changes become visible to the next provider's plan.
    pub(crate) fn record(
        &mut self, directory: &Path,
        record: impl FnOnce(Vec<String>, &[FileRecord], &[FileRecord]) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let attempt = self.pending.as_mut().ok_or(RESOURCE_PLAN_CHANGED)?;
        if !record(std::mem::take(&mut attempt.projects), &self.files, &attempt.after)? {
            self.discard(directory)?;
            return Ok(false);
        }
        let after = std::mem::take(&mut attempt.after);
        self.hashes.retain(|name, _| {
            let old = self.files.binary_search_by(|file| file.relative.cmp(name));
            let new = after.binary_search_by(|file| file.relative.cmp(name));
            matches!((old, new), (Ok(a), Ok(b)) if self.files[a] == after[b])
        });
        self.files = after;
        self.pending = None;
        Ok(true)
    }

    /// Remove only attempted outputs, including an intermediate enabled
    /// filename, and restore the exact parked originals without replacing.
    /// A failed restore aborts the entire private batch.
    pub(crate) fn discard(&mut self, directory: &Path) -> Result<(), String> {
        let Some(attempt) = self.pending.take() else { return Ok(()) };
        checked_absolute(directory)?;
        checked_absolute(attempt.parked.path())?;
        let mut retained: HashSet<_> = self.files.iter().map(|file| file.relative.as_str()).collect();
        let mut parked = Vec::new();
        for entry in fs::read_dir(attempt.parked.path()).map_err(|error| error.to_string())? {
            let name = entry.map_err(|error| error.to_string())?.file_name().into_string().map_err(|_| RESOURCE_PLAN_CHANGED)?;
            validate_id(&name)?;
            if !retained.remove(name.as_str()) { return Err(RESOURCE_PLAN_CHANGED.into()); }
            parked.push(name);
        }
        for destination in &attempt.destinations {
            for name in [Some(destination.as_str()), destination.strip_suffix(".disabled")].into_iter().flatten() {
                if retained.iter().any(|old| old.eq_ignore_ascii_case(name)) { continue; }
                let path = safe_join(directory, name)?;
                if path.try_exists().map_err(|error| error.to_string())? {
                    retry_transient_io(|| fs::remove_file(&path)).map_err(|error| error.to_string())?;
                }
            }
        }
        for name in parked {
            let from = safe_join(attempt.parked.path(), &name)?;
            let to = safe_join(directory, &name)?;
            retry_transient_io(|| publish_archive_file(&from, &to)).map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}
