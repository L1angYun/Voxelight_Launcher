//! The data packs of a world.

use crate::{
    content::{game_root, reject_path_links},
    errors::{AppResult, content::{DATAPACK_EXISTS, DATAPACK_INVALID, DATAPACK_MANIFEST_CONFLICT, DATAPACK_NOT_FOUND}, expected},
    instance_guards::stopped_game_root,
    local_import::{LocalImport, import_verified_files_checked},
    path_grants::PathGrants, state::LauncherState,
    storage::{publish_archive_file, remove_emptied_dir, rename_owned_directory, retry_transient_io, safe_join, sha256_bytes, validate_id},
};
use serde::Serialize;
use std::{collections::{HashSet, VecDeque}, fs, io::Read, path::{Path, PathBuf}, sync::Arc};
use tauri::State;
use zip::ZipArchive;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldDatapack {
    pub file_name: String,
    pub name: String,
    pub is_directory: bool,
    pub enabled: bool,
    pub size_bytes: u64,
    pub description: Option<String>,
    pub pack_format: Option<i64>,
}

pub(crate) const MAX_PACK_MCMETA_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_DATAPACK_DIR_FILES: usize = 50_000;
pub(crate) const MAX_DATAPACK_DIR_DEPTH: usize = 64;

pub(crate) async fn list_world_datapacks_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
) -> Result<Vec<WorldDatapack>, String> {
    let (root, _) = game_root(state, &version_id, instance_id.as_deref())?;
    // A deletion under way may still need its folder, so what is left of an earlier one
    // goes only while nothing else runs. The list itself never waits.
    if let Ok(_guard) = state.operation.try_lock() {
        let (root, world_folder) = (root.clone(), world_folder.clone());
        let _ = tokio::task::spawn_blocking(move || sweep_removed_packs(&root, &world_folder)).await;
    }
    tokio::task::spawn_blocking(move || list_world_datapacks_in_root(&root, &world_folder))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) async fn toggle_world_datapack_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    file_name: String,
) -> Result<WorldDatapack, String> {
    let operation = state.local_game_operation(|| {
        game_root(state, &version_id, instance_id.as_deref()).map(|(root, _)| root)
    }).await;
    let (root, instance_id) = game_root(state, &version_id, instance_id.as_deref())?;
    let root = stopped_game_root(state, &root, instance_id.as_deref())?;
    tokio::task::spawn_blocking(move || {
        let _guard = operation;
        toggle_world_datapack_in_root(&root, &world_folder, &file_name)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn world_datapacks_dir(root: &Path, world_folder: &str) -> Result<PathBuf, String> {
    validate_id(world_folder)?;
    reject_path_links(root)?;
    let saves = safe_join(root, "saves")?;
    reject_path_links(&saves)?;
    let world = safe_join(&saves, world_folder)?;
    reject_path_links(&world)?;
    let level = safe_join(&world, "level.dat")?;
    let level_meta = fs::symlink_metadata(&level).map_err(|_| "世界目录缺少 level.dat".to_string())?;
    if crate::storage::linked(&level_meta) || !level_meta.is_file() {
        return Err("世界目录缺少 level.dat".into());
    }
    let datapacks = safe_join(&world, "datapacks")?;
    reject_path_links(&datapacks)?;
    Ok(datapacks)
}

pub(crate) fn extract_mc_text(value: &serde_json::Value, out: &mut String, depth: usize) {
    if depth > 16 || out.len() >= 240 {
        return;
    }
    match value {
        serde_json::Value::String(text) => out.push_str(text),
        serde_json::Value::Array(items) => {
            for item in items {
                extract_mc_text(item, out, depth + 1);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(serde_json::Value::as_str) {
                out.push_str(text);
            } else if let Some(text) = map.get("translate").and_then(serde_json::Value::as_str) {
                out.push_str(text);
            }
            if let Some(extra) = map.get("extra") {
                extract_mc_text(extra, out, depth + 1);
            }
        }
        _ => {}
    }
}

pub(crate) fn strip_section_codes(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '§' {
            let _ = chars.next();
            continue;
        }
        cleaned.push(ch);
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(crate) fn parse_pack_mcmeta(bytes: &[u8]) -> Option<(Option<String>, Option<i64>)> {
    let trimmed = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let json = serde_json::from_slice::<serde_json::Value>(trimmed).ok()?;
    let pack = json.get("pack")?.as_object()?;
    let description = pack.get("description").and_then(|value| {
        let mut raw = String::new();
        extract_mc_text(value, &mut raw, 0);
        let text = strip_section_codes(&raw);
        if text.is_empty() {
            None
        } else {
            Some(text.chars().take(240).collect())
        }
    });
    let pack_format = pack
        .get("pack_format")
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            pack.get("min_format").and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_array().and_then(|a| a.first()).and_then(serde_json::Value::as_i64))
            })
        });
    Some((description, pack_format))
}

pub(crate) fn read_zip_pack_mcmeta(path: &Path) -> Result<Option<(Option<String>, Option<i64>)>, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    if crate::archives::preflight_zip_file(
        &mut file,
        crate::archives::MAX_ZIP_ENTRIES as u64,
        u64::MAX,
    )
    .is_err()
    {
        return Ok(None);
    }
    let mut archive = match ZipArchive::new(file) {
        Ok(archive) => archive,
        Err(_) => return Ok(None),
    };
    let Ok(entry) = archive.by_name("pack.mcmeta") else {
        return Ok(None);
    };
    let size = entry.size();
    if entry.is_dir() || size > MAX_PACK_MCMETA_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    entry
        .take(MAX_PACK_MCMETA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DATAPACK_INVALID.to_string())?;
    if bytes.len() as u64 != size {
        return Ok(None);
    }
    Ok(parse_pack_mcmeta(&bytes))
}

pub(crate) fn dir_size_bounded(root: &Path) -> Result<u64, String> {
    let mut total = 0u64;
    let mut count = 0usize;
    let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if depth > MAX_DATAPACK_DIR_DEPTH {
            return Err("资源路径不安全".into());
        }
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = match entry {
                Ok(entry) => entry,
                // A scanner copy can disappear between read_dir and the next
                // iteration; the folder is still the same pack.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            #[cfg(test)]
            if crate::parts::scanner_copy(&entry.file_name().to_string_lossy()) {
                continue;
            }
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            if crate::storage::linked(&meta) {
                continue;
            }
            count += 1;
            if count > MAX_DATAPACK_DIR_FILES {
                return Ok(total);
            }
            if meta.is_dir() {
                queue.push_back((path, depth + 1));
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Ok(total)
}

/// The top-level manifests of a directory pack, looked at without changing
/// anything. Only plain files count; a link or folder under either name is
/// never followed.
pub(crate) struct DirManifests {
    active: PathBuf,
    disabled: PathBuf,
    active_meta: Option<fs::Metadata>,
    disabled_meta: Option<fs::Metadata>,
}

impl DirManifests {
    fn read(dir: &Path) -> Result<Self, String> {
        let active = safe_join(dir, "pack.mcmeta")?;
        let disabled = safe_join(dir, "pack.mcmeta.disabled")?;
        let active_meta = fs::symlink_metadata(&active).ok();
        let disabled_meta = fs::symlink_metadata(&disabled).ok();
        Ok(Self { active, disabled, active_meta, disabled_meta })
    }

    fn plain(meta: Option<&fs::Metadata>) -> Option<&fs::Metadata> {
        meta.filter(|stat| !crate::storage::linked(stat) && stat.is_file())
    }

    /// Whether the game loads the folder: it has a plain `pack.mcmeta`.
    fn loaded(&self) -> bool {
        Self::plain(self.active_meta.as_ref()).is_some()
    }

    /// The manifest the description comes from (the loaded one, else the
    /// disabled one); None when the folder is not a data pack at all.
    fn readable(&self) -> Option<(&Path, &fs::Metadata)> {
        Self::plain(self.active_meta.as_ref())
            .map(|meta| (self.active.as_path(), meta))
            .or_else(|| Self::plain(self.disabled_meta.as_ref()).map(|meta| (self.disabled.as_path(), meta)))
    }

    /// Before renaming: anything under either name must be a plain file, so a
    /// rename never replaces or follows something else.
    fn require_plain(&self) -> Result<(), String> {
        for meta in [&self.active_meta, &self.disabled_meta].into_iter().flatten() {
            if Self::plain(Some(meta)).is_none() {
                return Err("资源路径不安全".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn read_datapack_entry(path: &Path, file_name: &str) -> Result<Option<WorldDatapack>, String> {
    if file_name.starts_with(".datapack-import-") {
        return Ok(None);
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if crate::storage::linked(&meta) {
        return Ok(None);
    }
    let lower = file_name.to_ascii_lowercase();
    if meta.is_file() {
        // Minecraft looks for the exact lowercase suffix `.zip`; only a
        // `*.zip.disabled` name is a disabled pack. A `*.ZIP` written by older
        // launcher versions is listed as disabled and re-normalized on enable
        // instead of being reported as an enabled pack the game never loads.
        let (enabled, base) = if lower.ends_with(".zip.disabled") {
            (false, &file_name[..file_name.len() - ".zip.disabled".len()])
        } else if file_name.ends_with(".zip") {
            (true, &file_name[..file_name.len() - ".zip".len()])
        } else if lower.ends_with(".zip") {
            (false, &file_name[..file_name.len() - ".zip".len()])
        } else {
            return Ok(None);
        };
        if base.is_empty() {
            return Ok(None);
        }
        let (description, pack_format) = read_zip_pack_mcmeta(path).ok().flatten().unwrap_or_default();
        return Ok(Some(WorldDatapack {
            file_name: file_name.to_owned(),
            name: base.to_owned(),
            is_directory: false,
            enabled,
            size_bytes: meta.len(),
            description,
            pack_format,
        }));
    }
    if meta.is_dir() {
        // Minecraft loads a directory pack exactly when it has a top-level
        // `pack.mcmeta`, whatever the folder is called. So the list reports
        // that file, not the name: a `<name>.disabled` folder that still holds
        // `pack.mcmeta` (left by an older launcher or an interrupted toggle)
        // is enabled, and a folder holding only `pack.mcmeta.disabled` is
        // disabled. Reading never renames anything; the toggle repairs both.
        let manifests = DirManifests::read(path)?;
        let Some((read_path, metadata)) = manifests.readable() else {
            return Ok(None);
        };
        let enabled = manifests.loaded();
        let base = if lower.ends_with(".disabled") {
            &file_name[..file_name.len() - ".disabled".len()]
        } else {
            file_name
        };
        if base.is_empty() {
            return Ok(None);
        }
        let (description, pack_format) = if metadata.len() <= MAX_PACK_MCMETA_BYTES {
            fs::read(read_path)
                .ok()
                .and_then(|bytes| parse_pack_mcmeta(&bytes))
                .unwrap_or_default()
        } else {
            (None, None)
        };
        return Ok(Some(WorldDatapack {
            file_name: file_name.to_owned(),
            name: base.to_owned(),
            is_directory: true,
            enabled,
            size_bytes: dir_size_bounded(path)?,
            description,
            pack_format,
        }));
    }
    Ok(None)
}

struct PackTree {
    dirs: Vec<PathBuf>,
    files: Vec<PathBuf>,
}

fn datapack_tree(dir: &Path) -> Result<PackTree, String> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut queue = VecDeque::from([(dir.to_path_buf(), 0usize)]);
    while let Some((current, depth)) = queue.pop_front() {
        if depth > MAX_DATAPACK_DIR_DEPTH {
            return Err("资源路径不安全".into());
        }
        let meta = fs::symlink_metadata(&current).map_err(|e| e.to_string())?;
        if crate::storage::linked(&meta) || !meta.is_dir() {
            return Err("资源路径不安全".into());
        }
        dirs.push(current.strip_prefix(dir).unwrap().to_owned());
        for entry in fs::read_dir(&current).map_err(|e| e.to_string())? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            let path = entry.path();
            let entry_meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            if crate::storage::linked(&entry_meta) {
                return Err("资源路径不安全".into());
            }
            if files.len() + dirs.len() + queue.len() >= MAX_DATAPACK_DIR_FILES {
                return Err("资源路径不安全".into());
            }
            if entry_meta.is_dir() {
                queue.push_back((path, depth + 1));
            } else if entry_meta.is_file() {
                files.push(path.strip_prefix(dir).unwrap().to_owned());
            } else {
                return Err("资源路径不安全".into());
            }
        }
    }
    Ok(PackTree { dirs, files })
}

impl PackTree {
    fn remove(&self, dir: &Path) -> Result<(), String> {
        for relative in &self.files {
            let file = dir.join(relative);
            reject_path_links(&file)?;
            retry_transient_io(|| fs::remove_file(&file)).map_err(|e| e.to_string())?;
        }
        for relative in self.dirs.iter().rev() {
            let folder = dir.join(relative);
            reject_path_links(&folder)?;
            remove_emptied_dir(&folder).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn complete(&self, dir: &Path) -> bool {
        let Ok(remaining) = datapack_tree(dir) else { return false };
        let same = |before: &[PathBuf], after: &[PathBuf]| {
            let names: HashSet<_> = after.iter().collect();
            before.len() == after.len() && before.iter().all(|item| names.contains(item))
        };
        same(&self.files, &remaining.files) && same(&self.dirs, &remaining.dirs)
    }
}

fn removed_pack_name(world_folder: &str) -> String {
    format!(".datapack-{}", sha256_bytes(world_folder.as_bytes()))
}

pub(crate) fn sweep_removed_packs(root: &Path, world_folder: &str) {
    let Ok(scratch) = safe_join(root, ".launcher-temp") else { return };
    let Ok(entries) = fs::read_dir(scratch) else { return };
    let name = removed_pack_name(world_folder);
    for entry in entries.flatten() {
        let stage = entry.path();
        if entry.file_name().to_str().and_then(|s| crate::staging::stage_token(s, ".stale-")).is_none()
            || reject_path_links(&stage).is_err()
        {
            continue;
        }
        let Ok(mut children) = fs::read_dir(&stage) else { continue };
        let Some(Ok(child)) = children.next() else { continue };
        if child.file_name() != name.as_str() || children.next().is_some() {
            continue;
        }
        let path = child.path();
        if let Ok(tree) = datapack_tree(&path) {
            if tree.remove(&path).is_ok() {
                let _ = remove_emptied_dir(&stage);
            }
        }
    }
}

fn remove_datapack_dir(root: &Path, world_folder: &str, dir: &Path) -> Result<(), String> {
    let tree = datapack_tree(dir)?;
    // Runtime quarantine is outside the world and excluded from instance backups.
    let scratch = safe_join(root, ".launcher-temp")?;
    let created = !scratch.exists();
    fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    reject_path_links(&scratch)?;
    let stage = scratch.join(format!(".stale-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    let moved = stage.join(removed_pack_name(world_folder));
    let result = (|| {
        retry_transient_io(|| rename_owned_directory(dir, &moved)).map_err(|e| e.to_string())?;
        crate::test_points::at(dir, "datapack-moved");
        if let Err(error) = tree.remove(&moved) {
            crate::test_points::at(dir, "datapack-rollback");
            // Never expose a partial pack or replace a newly installed one.
            if tree.complete(&moved) && retry_transient_io(|| rename_owned_directory(&moved, dir)).is_ok() {
                return Err(error);
            }
            return Ok(());
        }
        Ok(())
    })();
    if !moved.exists() {
        let _ = remove_emptied_dir(&stage);
        if created {
            let _ = fs::remove_dir(&scratch);
        }
    }
    result
}

pub(crate) fn list_world_datapacks_in_root(root: &Path, world_folder: &str) -> Result<Vec<WorldDatapack>, String> {
    let datapacks = world_datapacks_dir(root, world_folder)?;
    if !datapacks.exists() {
        return Ok(Vec::new());
    }
    let meta = fs::symlink_metadata(&datapacks).map_err(|e| e.to_string())?;
    if crate::storage::linked(&meta) || !meta.is_dir() {
        return Err("资源路径不安全".into());
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(&datapacks).map_err(|e| e.to_string())?.take(2000) {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if validate_id(&file_name).is_err() {
            continue;
        }
        let path = safe_join(&datapacks, &file_name)?;
        if let Some(pack) = read_datapack_entry(&path, &file_name)? {
            items.push(pack);
        }
    }
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    Ok(items)
}

/// The destination name of an imported datapack ZIP: the same stem, with the
/// suffix lowercased exactly as Minecraft's case-sensitive discovery expects.
pub(crate) fn datapack_zip_name(file_name: &str) -> Result<String, String> {
    let (stem, extension) = file_name.rsplit_once('.').ok_or_else(|| DATAPACK_INVALID.to_string())?;
    if stem.is_empty() || !extension.eq_ignore_ascii_case("zip") {
        return Err(DATAPACK_INVALID.into());
    }
    Ok(format!("{stem}.zip"))
}

#[cfg(test)]
pub(crate) fn import_world_datapacks_in_root(
    state: &LauncherState,
    root: &Path,
    world_folder: &str,
    paths: Vec<String>,
) -> AppResult<Vec<WorldDatapack>> {
    import_world_datapacks_checked(state, root, world_folder, paths, || Ok(()))
}

fn import_world_datapacks_checked(
    state: &LauncherState,
    root: &Path,
    world_folder: &str,
    paths: Vec<String>,
    recheck_game: impl Fn() -> Result<(), String>,
) -> AppResult<Vec<WorldDatapack>> {
    let task = state.control.begin("local-resource-import", world_folder, "导入本地资源")?;
    let result = import_datapack_files(state, root, world_folder, paths, recheck_game);
    let failure = result.as_ref().err().map(|error| error.detail.as_deref().unwrap_or(&error.code));
    state.control.finish(&task, failure);
    result
}

fn import_datapack_files(
    state: &LauncherState,
    root: &Path,
    world_folder: &str,
    paths: Vec<String>,
    recheck_game: impl Fn() -> Result<(), String>,
) -> AppResult<Vec<WorldDatapack>> {
    if paths.is_empty() || paths.len() > 100 {
        return Err(DATAPACK_INVALID.into());
    }
    crate::local_import::recover(state, root)?;
    let datapacks = world_datapacks_dir(root, world_folder)?;
    sweep_removed_packs(root, world_folder);
    // The world can be replaced at the same path while ZIPs are being copied.
    let level_stamp = || {
        fs::symlink_metadata(datapacks.with_file_name("level.dat"))
            .map(|meta| (meta.len(), meta.modified().ok(), meta.created().ok()))
            .map_err(|e| e.to_string())
    };
    let original_level = level_stamp()?;
    if datapacks.exists() {
        let meta = fs::symlink_metadata(&datapacks).map_err(|e| e.to_string())?;
        if crate::storage::linked(&meta) || !meta.is_dir() {
            return Err("资源路径不安全".into());
        }
    }
    let mut plan = Vec::with_capacity(paths.len());
    let mut seen = HashSet::new();
    let cancellation = state.control.task_cancellation();
    for raw in paths {
        cancellation.check()?;
        let source = crate::storage::checked_absolute(Path::new(&raw))?;
        let meta = fs::symlink_metadata(&source).map_err(|e| e.to_string())?;
        if crate::storage::linked(&meta)
            || !meta.is_file()
            || meta.len() > 2 * 1024 * 1024 * 1024
        {
            return Err(DATAPACK_INVALID.into());
        }
        if !source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            return Err(DATAPACK_INVALID.into());
        }
        let file_name = source
            .file_name()
            .ok_or_else(|| DATAPACK_INVALID.to_string())?
            .to_string_lossy()
            .into_owned();
        // Minecraft only discovers regular packs whose name ends in the exact
        // lowercase `.zip`. Importing `Terralith.ZIP` as-is would be reported
        // as enabled but never load, so publish it under the normalised name.
        let file_name = datapack_zip_name(&file_name)?;
        validate_id(&file_name)?;
        if !seen.insert(file_name.to_ascii_lowercase()) {
            return Err(DATAPACK_EXISTS.into());
        }
        if read_zip_pack_mcmeta(&source)?.is_none() {
            return Err(DATAPACK_INVALID.into());
        }
        let destination = safe_join(&datapacks, &file_name)?;
        if destination.exists() {
            return Err(DATAPACK_EXISTS.into());
        }
        plan.push(LocalImport { source, destination, name: file_name, size: meta.len() });
    }
    fs::create_dir_all(&datapacks).map_err(|e| e.to_string())?;
    reject_path_links(&datapacks)?;
    import_verified_files_checked(
        state, &plan, "datapack", |_| DATAPACK_EXISTS.into(),
        |item, temporary| {
            if read_zip_pack_mcmeta(temporary)?.is_none() {
                return Err(DATAPACK_INVALID.into());
            }
            crate::test_points::at(&item.source, "datapack-verified");
            read_datapack_entry(temporary, &item.name)?.ok_or_else(|| DATAPACK_INVALID.to_string())
        },
        || {
            recheck_game()?;
            if world_datapacks_dir(root, world_folder)? != datapacks || level_stamp()? != original_level {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
            cancellation.check()
        },
    ).map_err(|(error, imported)| expected(error).with_param("imported", imported))
}

pub(crate) fn toggle_failure() -> String {
    "切换资源状态失败，请检查文件是否被游戏占用".into()
}

/// Whether `target` names the same on-disk file as `source`. A case-only
/// rename (`Shouty.ZIP` to `Shouty.zip`) hits the target name on Windows, but
/// must not be refused as a collision when it is the same entry.
pub(crate) fn same_file(source: &Path, target: &Path) -> bool {
    target.exists()
        && match (source.canonicalize(), target.canonicalize()) {
            (Ok(source), Ok(target)) => source == target,
            _ => false,
        }
}

/// Where a toggled pack ends up, refused when another entry already has that
/// name.
pub(crate) fn toggle_target(datapacks: &Path, source: &Path, file_name: &str, target_name: String) -> Result<(PathBuf, String), String> {
    validate_id(&target_name)?;
    let target = safe_join(datapacks, &target_name)?;
    if target_name != file_name && target.exists() && !same_file(source, &target) {
        return Err(DATAPACK_EXISTS.into());
    }
    Ok((target, target_name))
}

/// Toggles a directory pack and returns its new name. Minecraft loads a
/// folder exactly when it has a top-level `pack.mcmeta`, so the manifest is
/// what is switched (`pack.mcmeta` <-> `pack.mcmeta.disabled`), first; the
/// folder name then follows with a `.disabled` suffix. Each rename is atomic,
/// and every state an interruption (or a failed undo) can leave between them
/// is listed truthfully and toggles again: a `<name>.disabled` folder still
/// holding `pack.mcmeta` (also what older launchers wrote) is enabled and
/// disables in place, and a folder without the suffix holding only
/// `pack.mcmeta.disabled` is disabled and enables in place. Runs only behind
/// the toggle's operation lock, stopped-game and pending-restore checks.
pub(crate) fn toggle_datapack_dir(datapacks: &Path, source: &Path, file_name: &str) -> Result<String, String> {
    let manifests = DirManifests::read(source)?;
    manifests.require_plain()?;
    let enabling = !manifests.loaded();
    if !enabling && manifests.disabled_meta.is_some() {
        // Both names are taken: renaming would overwrite one manifest.
        return Err(DATAPACK_MANIFEST_CONFLICT.into());
    }
    if enabling && manifests.disabled_meta.is_none() {
        return Err(DATAPACK_NOT_FOUND.into());
    }
    let suffixed = file_name.to_ascii_lowercase().ends_with(".disabled");
    let target_name = match (enabling, suffixed) {
        (false, false) => format!("{file_name}.disabled"),
        (true, true) => file_name[..file_name.len() - ".disabled".len()].to_owned(),
        _ => file_name.to_owned(),
    };
    let (target, target_name) = toggle_target(datapacks, source, file_name, target_name)?;
    let (from, to) = if enabling {
        (&manifests.disabled, &manifests.active)
    } else {
        (&manifests.active, &manifests.disabled)
    };
    retry_transient_io(|| publish_archive_file(from, to)).map_err(|_| toggle_failure())?;
    if target_name != file_name && retry_transient_io(|| rename_owned_directory(source, &target)).is_err() {
        let _ = retry_transient_io(|| publish_archive_file(to, from));
        return Err(toggle_failure());
    }
    Ok(target_name)
}

pub(crate) fn toggle_world_datapack_in_root(
    root: &Path,
    world_folder: &str,
    file_name: &str,
) -> Result<WorldDatapack, String> {
    validate_id(file_name)?;
    let datapacks = world_datapacks_dir(root, world_folder)?;
    let source = safe_join(&datapacks, file_name)?;
    reject_path_links(&source)?;
    let current = read_datapack_entry(&source, file_name)?
        .ok_or_else(|| DATAPACK_NOT_FOUND.to_string())?;
    let target_name = if current.is_directory {
        toggle_datapack_dir(&datapacks, &source, file_name)?
    } else {
        let lower = file_name.to_ascii_lowercase();
        let target_name = if current.enabled {
            format!("{file_name}.disabled")
        } else if lower.ends_with(".disabled") {
            let reenabled = &file_name[..file_name.len() - ".disabled".len()];
            if reenabled.to_ascii_lowercase().ends_with(".zip") && !reenabled.ends_with(".zip") {
                format!("{}.zip", &reenabled[..reenabled.len() - ".zip".len()])
            } else {
                reenabled.to_owned()
            }
        } else if lower.ends_with(".zip") {
            // A pack imported by an older version as `*.ZIP`: enabling it means
            // giving it the exact lowercase suffix the game actually loads.
            format!("{}.zip", &file_name[..file_name.len() - ".zip".len()])
        } else {
            return Err(DATAPACK_NOT_FOUND.into());
        };
        let (target, target_name) = toggle_target(&datapacks, &source, file_name, target_name)?;
        retry_transient_io(|| {
            if file_name.eq_ignore_ascii_case(&target_name) && same_file(&source, &target) {
                fs::rename(&source, &target)
            } else {
                publish_archive_file(&source, &target)
            }
        }).map_err(|_| toggle_failure())?;
        target_name
    };
    let target = safe_join(&datapacks, &target_name)?;
    read_datapack_entry(&target, &target_name)?
        .ok_or_else(|| DATAPACK_NOT_FOUND.to_string())
}

pub(crate) fn delete_world_datapack_in_root(
    root: &Path,
    world_folder: &str,
    file_name: &str,
) -> Result<(), String> {
    validate_id(file_name)?;
    let datapacks = world_datapacks_dir(root, world_folder)?;
    sweep_removed_packs(root, world_folder);
    let target = safe_join(&datapacks, file_name)?;
    reject_path_links(&target)?;
    let current = read_datapack_entry(&target, file_name)?
        .ok_or_else(|| DATAPACK_NOT_FOUND.to_string())?;
    if current.is_directory {
        remove_datapack_dir(root, world_folder, &target)
    } else {
        retry_transient_io(|| fs::remove_file(&target)).map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn list_world_datapacks(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
) -> AppResult<Vec<WorldDatapack>> {
    list_world_datapacks_for_state(&state, version_id, instance_id, world_folder)
        .await
        .map_err(expected)
}

#[tauri::command]
pub async fn import_world_datapacks(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    paths: Vec<String>,
    request_id: Option<String>,
) -> AppResult<Vec<WorldDatapack>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let paths = grants
                .consume_datapacks(&paths, &window)?
                .into_iter()
                .map(|path| crate::storage::display_profile_path(&path))
                .collect::<Vec<_>>();
            import_world_datapacks_for_state(&state, version_id, instance_id, world_folder, paths).await
        })
        .await
}

pub(crate) async fn import_world_datapacks_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    requested_id: Option<String>,
    world_folder: String,
    paths: Vec<String>,
) -> AppResult<Vec<WorldDatapack>> {
    let operation = state.operation.clone().lock_owned().await;
    let (root, instance_id) = game_root(state, &version_id, requested_id.as_deref())?;
    let root = stopped_game_root(state, &root, instance_id.as_deref())?;
    // Keep the single Downloads slot while unrelated local edits use their
    // own game directory. A detached blocking worker still owns this guard.
    let work = state.private_game_work(operation, &root);
    let shared = state.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = work;
        import_world_datapacks_checked(&shared, &root, &world_folder, paths, || {
            let (current, current_id) = game_root(&shared, &version_id, requested_id.as_deref())?;
            if current_id != instance_id || stopped_game_root(&shared, &current, current_id.as_deref())? != root {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
            Ok(())
        })
    })
    .await
    .map_err(|e| expected(e.to_string()))?
}

#[tauri::command]
pub async fn toggle_world_datapack(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    file_name: String,
    request_id: Option<String>,
) -> AppResult<WorldDatapack> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            toggle_world_datapack_for_state(&state, version_id, instance_id, world_folder, file_name)
                .await
                .map_err(expected)
        })
        .await
}

#[tauri::command]
pub async fn delete_world_datapack(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    file_name: String,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let operation = state.local_game_operation(|| {
                game_root(&state, &version_id, instance_id.as_deref()).map(|(root, _)| root)
            }).await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            tokio::task::spawn_blocking(move || {
                let _guard = operation;
                delete_world_datapack_in_root(&root, &world_folder, &file_name)
            })
            .await
            .map_err(|e| expected(e.to_string()))?
            .map_err(expected)
        })
        .await
}
