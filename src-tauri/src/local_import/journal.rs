//! The locked record is published before the first live file. Removing it
//! commits the whole selection. Until then, every move can be reversed.

use super::{
    owned::{self, CopyStamp, Removal},
    LocalImport,
};
use crate::{
    content::reject_path_links,
    errors::LOCAL_IMPORT_PENDING,
    state::LauncherState,
    storage::{linked, publish_archive_file, retry_transient_io, safe_join, sha256_bytes, validate_id},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

const RECORD: &str = ".launcher-local-import.json";
const LIMIT: u64 = 128 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    folder: String,
    name: String,
    temporary: String,
    copy: CopyStamp,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u8,
    world: Option<String>,
    entries: Vec<Entry>,
    checksum: String,
}

fn leaf(path: &Path) -> Result<String, String> {
    path.file_name().and_then(|s| s.to_str()).map(str::to_owned).ok_or_else(|| LOCAL_IMPORT_PENDING.into())
}

impl Record {
    // A copied record must not direct cleanup in another game. Include the
    // record's own file identity and check the complete list before any move.
    fn checksum(&self, file: &File) -> io::Result<String> {
        let fields = (owned::identity(file)?, self.version, &self.world, &self.entries);
        Ok(sha256_bytes(&serde_json::to_vec(&fields)?))
    }

    fn paths(&self, game: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        if self.version != 1 || self.entries.is_empty() || self.entries.len() > 100 {
            return Err(LOCAL_IMPORT_PENDING.into());
        }
        let root = match &self.world {
            Some(world) => {
                validate_id(world)?;
                safe_join(&safe_join(game, "saves")?, world)?
            }
            None => game.to_owned(),
        };
        let mut seen = HashSet::new();
        let mut pairs = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            let (kind, extension) = match (self.world.is_some(), entry.folder.as_str()) {
                (false, "mods") => ("resource", "jar"),
                (false, "resourcepacks" | "shaderpacks") => ("resource", "zip"),
                (true, "datapacks") => ("datapack", "zip"),
                _ => return Err(LOCAL_IMPORT_PENDING.into()),
            };
            validate_id(&entry.name)?;
            let token = entry
                .temporary
                .strip_prefix(&format!(".{kind}-import-"))
                .and_then(|s| s.strip_suffix(".part"))
                .and_then(|s| uuid::Uuid::parse_str(s).ok());
            if !token.is_some_and(|id| entry.temporary == format!(".{kind}-import-{id}.part"))
                || !Path::new(&entry.name).extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
                || !entry.copy.valid()
            {
                return Err(LOCAL_IMPORT_PENDING.into());
            }
            let directory = safe_join(&root, &entry.folder)?;
            let temporary = safe_join(&directory, &entry.temporary)?;
            let destination = safe_join(&directory, &entry.name)?;
            if !seen.insert(temporary.clone()) || !seen.insert(destination.clone()) {
                return Err(LOCAL_IMPORT_PENDING.into());
            }
            pairs.push((temporary, destination));
        }
        Ok(pairs)
    }
}

pub(super) struct Journal {
    path: PathBuf,
    file: File,
}

impl Journal {
    pub(super) fn begin(plan: &[LocalImport], staged: &[(PathBuf, CopyStamp)], kind: &str) -> Result<Self, String> {
        let folder = plan.first().and_then(|item| item.destination.parent()).ok_or(LOCAL_IMPORT_PENDING)?;
        let (game, world) = match kind {
            "resource" => (folder.parent().ok_or(LOCAL_IMPORT_PENDING)?, None),
            "datapack" => (
                folder.ancestors().nth(3).ok_or(LOCAL_IMPORT_PENDING)?,
                Some(leaf(folder.parent().ok_or(LOCAL_IMPORT_PENDING)?)?),
            ),
            _ => return Err(LOCAL_IMPORT_PENDING.into()),
        };
        reject_path_links(game)?;
        require_idle(game)?;
        let mut record = Record { version: 1, world, entries: Vec::with_capacity(plan.len()), checksum: String::new() };
        for (item, (temporary, copy)) in plan.iter().zip(staged) {
            record.entries.push(Entry {
                folder: leaf(item.destination.parent().ok_or(LOCAL_IMPORT_PENDING)?)?,
                name: item.name.clone(),
                temporary: leaf(temporary)?,
                copy: copy.clone(),
            });
        }
        for ((tmp, live), (item, (temporary, _))) in record.paths(game)?.into_iter().zip(plan.iter().zip(staged)) {
            if tmp != *temporary || live != item.destination {
                return Err(LOCAL_IMPORT_PENDING.into());
            }
        }

        let path = game.join(RECORD);
        let part = game.join(format!(".launcher-local-import-{}.part", uuid::Uuid::new_v4()));
        let mut file = owned::open(&part, true, true).map_err(|e| e.to_string())?;
        let result = (|| -> io::Result<()> {
            file.try_lock().map_err(io::Error::other)?;
            record.checksum = record.checksum(&file)?;
            let bytes = serde_json::to_vec(&record)?;
            if bytes.len() as u64 > LIMIT {
                return Err(ErrorKind::InvalidData.into());
            }
            file.write_all(&bytes)?;
            file.sync_all()?;
            retry_transient_io(|| publish_archive_file(&part, &path))
        })();
        if result.is_err() {
            let _ = owned::remove(&part, &file);
            return Err(LOCAL_IMPORT_PENDING.into());
        }
        Ok(Self { path, file })
    }

    pub(super) fn finish(&self) -> Result<(), String> {
        owned::remove(&self.path, &self.file).map_err(|_| LOCAL_IMPORT_PENDING.into())
    }
}

pub(crate) fn require_idle(game: &Path) -> Result<(), String> {
    match retry_transient_io(|| fs::symlink_metadata(game.join(RECORD))) {
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(()),
        _ => Err(LOCAL_IMPORT_PENDING.into()),
    }
}

/// Called under the existing operation lock, at startup or before a retry.
pub(crate) fn recover(state: &LauncherState, game: &Path) -> Result<(), String> {
    if require_idle(game).is_ok() {
        return Ok(());
    }
    crate::instance_guards::require_directory_available(state, game)?;
    state.games.require_directory_stopped(game, None, false)?;
    crate::resource_history::batch::require_idle(game)?;
    crate::resource_transactions::legacy_launch_ready(game)?;
    recover_record(game).map_err(|_| LOCAL_IMPORT_PENDING.to_owned())
}

fn recover_record(game: &Path) -> Result<(), String> {
    reject_path_links(game)?;
    let path = safe_join(game, RECORD)?;
    let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
    if !meta.is_file() || linked(&meta) || meta.len() > LIMIT {
        return Err(LOCAL_IMPORT_PENDING.into());
    }
    let file = owned::open(&path, false, true).map_err(|e| e.to_string())?;
    file.try_lock().map_err(|_| LOCAL_IMPORT_PENDING)?;
    let record: Record = serde_json::from_reader((&file).take(LIMIT)).map_err(|_| LOCAL_IMPORT_PENDING)?;
    if record.checksum(&file).map_err(|e| e.to_string())? != record.checksum {
        return Err(LOCAL_IMPORT_PENDING.into());
    }
    let paths = record.paths(game)?;
    for (entry, (temporary, destination)) in record.entries.iter().zip(paths) {
        // When the copy is still staged, a live file of that name belongs
        // to someone else, even if it has exactly the requested bytes.
        if !matches!(entry.copy.reclaim(&temporary).map_err(|e| e.to_string())?, Removal::Removed) {
            entry.copy.reclaim(&destination).map_err(|e| e.to_string())?;
        }
    }
    Journal { file, path }.finish()
}
