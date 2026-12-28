//! Files the player drops on the window.

use crate::{
    content::{copy_content, game_root, hash, reject_path_links},
    errors::{AppResult, content::{RESOURCE_EXISTS_SUFFIX, RESOURCE_NOT_ZIP_SUFFIX, RESOURCE_TYPE_UNKNOWN_SUFFIX}, expected},
    instance_guards::stopped_game_root, path_grants::PathGrants, state::LauncherState,
    storage::{publish_archive_file, safe_join, validate_id},
};
use serde::Serialize;
use std::{collections::HashSet, fs, path::{Path, PathBuf}, sync::Arc};
use tauri::State;
use zip::ZipArchive;

mod journal;
mod owned;

/// Called under the existing operation lock, at startup or before a retry.
pub(crate) fn recover(state: &LauncherState, game: &Path) -> Result<(), String> {
    if crate::resource_transactions::require_no_local_import(game).is_ok() {
        return Ok(());
    }
    crate::instance_guards::require_directory_available(state, game)?;
    state.games.require_directory_stopped(game, None, false)?;
    crate::resource_history::batch::require_idle(game)?;
    crate::resource_transactions::legacy_launch_ready(game)?;
    journal::recover_record(game).map_err(|_| crate::errors::LOCAL_IMPORT_PENDING.to_owned())
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ImportedResource {
    pub file_name: String,
    pub path: String,
    pub size_bytes: u64,
}

#[cfg(test)]
mod tests;

#[cfg(test)]
thread_local! {
    pub(crate) static PUBLISHED: std::cell::RefCell<Option<Box<dyn FnOnce(&Path)>>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn import_verified_files<T>(
    state: &LauncherState,
    plan: &[LocalImport],
    kind: &str,
    exists: impl Fn(&str) -> String,
    inspect: impl Fn(&LocalImport, &Path) -> Result<T, String>,
) -> Result<Vec<T>, (String, Vec<String>)> {
    import_verified_files_checked(state, plan, kind, exists, inspect, || Ok(()))
}

pub(crate) fn import_verified_files_checked<T>(
    state: &LauncherState,
    plan: &[LocalImport],
    kind: &str,
    exists: impl Fn(&str) -> String,
    inspect: impl Fn(&LocalImport, &Path) -> Result<T, String>,
    before_publish: impl Fn() -> Result<(), String>,
) -> Result<Vec<T>, (String, Vec<String>)> {
    let mut staged = Vec::with_capacity(plan.len());
    let mut published = 0;
    let mut journal = None;
    let result = (|| -> Result<Vec<T>, String> {
        let mut entries = Vec::with_capacity(plan.len());
        for item in plan {
            let expected = hash(state, &item.source)?;
            let folder = item.destination.parent().ok_or("文件名无效")?;
            reject_path_links(folder)?;
            fs::create_dir_all(folder).map_err(|e| e.to_string())?;
            let temporary = item.destination.with_file_name(format!(".{kind}-import-{}.part", uuid::Uuid::new_v4()));
            let input = fs::File::open(&item.source).map_err(|e| e.to_string())?;
            let mut output = owned::open(&temporary, true, false).map_err(|e| e.to_string())?;
            let copied = (|| {
                copy_content(state, input, &mut output)?;
                output.sync_all().map_err(|e| e.to_string())?;
                owned::identity(&output).map_err(|e| e.to_string())
            })();
            let identity = copied.inspect_err(|_| { let _ = owned::remove(&temporary, &output); })?;
            drop(output);
            // The final write time becomes available once the writer closes.
            let modified = fs::symlink_metadata(&temporary).and_then(|m| m.modified()).map_err(|e| e.to_string())?;
            staged.push((temporary.clone(), owned::CopyStamp { identity, modified, sha256: expected.clone() }));
            if hash(state, &temporary)? != expected || hash(state, &item.source)? != expected {
                return Err("复制期间源资源发生变化，现有资源未覆盖".into());
            }
            entries.push(inspect(item, &temporary)?);
        }
        let record = journal.insert(journal::Journal::begin(plan, &staged, kind)?);
        for (item, (temporary, copy)) in plan.iter().zip(&staged) {
            crate::file_inventory::sync_checkpoint(state)?;
            // Resuming from a pause may have changed the destination.
            before_publish()?;
            copy.check_source(temporary)?;
            publish_archive_file(temporary, &item.destination).map_err(|e| {
                if item.destination.exists() { exists(&item.name) } else { e.to_string() }
            })?;
            published += 1;
            #[cfg(test)]
            if let Some(action) = PUBLISHED.take() { action(&item.destination); }
        }
        record.finish()?;
        Ok(entries)
    })();
    result.map_err(|error| {
        let mut remaining = Vec::new();
        let mut retry = false;
        for (index, (item, (temporary, copy))) in plan.iter().zip(staged).enumerate() {
            let live = index < published;
            let path = if live { &item.destination } else { &temporary };
            match copy.reclaim(path) {
                Ok(owned::Removal::Removed | owned::Removal::Missing) => continue,
                Ok(owned::Removal::Changed) => {}
                Err(e) => {
                    retry = true;
                    eprintln!("[voxelight/content] could not remove {kind} import: {e}");
                }
            }
            if live {
                remaining.push(item.name.clone());
            }
        }
        if !retry {
            if let Some(record) = journal { let _ = record.finish(); }
        }
        (error, remaining)
    })
}

/// The folder a file of this type belongs in and the extension it must have.
pub(crate) fn local_resource_target(resource_type: &str) -> Option<(&'static str, &'static str)> {
    match resource_type {
        "mod" => Some(("mods", "jar")),
        "resourcepack" => Some(("resourcepacks", "zip")),
        "shader" => Some(("shaderpacks", "zip")),
        _ => None,
    }
}

/// Files dropped on a list that shows every type: what each one is, read from the file.
pub(crate) fn detected_resource_type(archive: &ZipArchive<fs::File>, path: &Path) -> Option<&'static str> {
    if path.extension()?.eq_ignore_ascii_case("jar") {
        return Some("mod");
    }
    // A resource pack can hold core shaders, but only below assets/; a root shaders/ is a shader pack.
    if archive.file_names().flatten().any(|name| name.starts_with("shaders/")) {
        return Some("shader");
    }
    archive.file_names().flatten().any(|name| name == "pack.mcmeta").then_some("resourcepack")
}

pub(crate) struct LocalImport {
    pub(crate) source: PathBuf,
    pub(crate) destination: PathBuf,
    pub(crate) name: String,
    pub(crate) size: u64,
}

pub(crate) fn mixed_local_import(paths: &[String]) -> bool {
    let has = |extension: &str| paths.iter().any(|path| {
        Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    });
    has("jar") && has("zip")
}

/// Checks every file before the first one is copied. "auto" sorts each into its own folder.
pub(crate) fn plan_local_imports(root: &Path, paths: &[String], resource_type: &str) -> Result<Vec<LocalImport>, String> {
    let mut plan = Vec::new();
    let mut destinations = HashSet::new();
    let mixed = mixed_local_import(paths);
    for path in paths {
        let source = crate::storage::checked_absolute(Path::new(path))?;
        let metadata = fs::metadata(&source).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 * 1024 {
            return Err("本地资源必须为不超过 2 GiB 的普通文件".into());
        }
        let name = source.file_name().ok_or("文件名无效")?.to_string_lossy().into_owned();
        validate_id(&name)?;
        let archive = || {
            let mut file = fs::File::open(&source).map_err(|e| e.to_string())?;
            crate::archives::preflight_zip_file(
                &mut file,
                crate::archives::MAX_ZIP_ENTRIES as u64,
                u64::MAX,
            )
            .map_err(|error| match error {
                crate::archives::ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".to_owned(),
                crate::archives::ZipPreflightError::DirectoryTooLarge
                | crate::archives::ZipPreflightError::Invalid => {
                    format!("{name}{RESOURCE_NOT_ZIP_SUFFIX}")
                }
            })?;
            ZipArchive::new(file).map_err(|_| format!("{name}{RESOURCE_NOT_ZIP_SUFFIX}"))
        };
        let selected = local_resource_target(resource_type);
        let detect = resource_type == "auto" || (mixed && selected.is_some_and(|(_, extension)| {
            !source.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        }));
        let (folder, extension) = if detect {
            detected_resource_type(&archive()?, &source)
                .and_then(local_resource_target)
                .ok_or_else(|| format!("{name}{RESOURCE_TYPE_UNKNOWN_SUFFIX}"))?
        } else {
            selected.ok_or("不支持的本地资源类型")?
        };
        if !source.extension().is_some_and(|value| value.eq_ignore_ascii_case(extension)) {
            return Err(format!("该分类只接受 .{extension} 文件"));
        }
        if !destinations.insert((folder, name.to_lowercase())) {
            return Err("所选文件包含重复名称".into());
        }
        let destination = safe_join(&safe_join(root, folder)?, &name)?;
        if destination.exists() {
            return Err(format!("{name}{RESOURCE_EXISTS_SUFFIX}"));
        }
        if !detect {
            archive()?;
        }
        plan.push(LocalImport { source, destination, name, size: metadata.len() });
    }
    Ok(plan)
}

#[tauri::command]
pub async fn import_local_resources(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    paths: Vec<String>,
    resource_type: String,
    request_id: Option<String>,
) -> AppResult<Vec<ImportedResource>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let paths = grants.consume_resources(&paths, &window)?
                .into_iter()
                .map(|path| crate::storage::display_profile_path(&path))
                .collect::<Vec<_>>();
            let folders = match resource_type.as_str() {
                "shader" if mixed_local_import(&paths) => vec!["mods", "shaderpacks"],
                "resourcepack" if mixed_local_import(&paths) => vec!["mods", "resourcepacks"],
                "mod" if mixed_local_import(&paths) => vec!["mods", "resourcepacks", "shaderpacks"],
                "auto" => vec!["mods", "resourcepacks", "shaderpacks"],
                kind => vec![local_resource_target(kind).ok_or("不支持的本地资源类型")?.0],
            };
            if paths.is_empty() || paths.len() > 100 {
                return Err("一次请选择 1–100 个资源文件".into());
            }
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            let task = state
                .control
                .begin("local-resource-import", &version_id, "导入本地资源")?;
            let shared = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || {
                recover(&shared, &root)?;
                for folder in folders {
                    let directory = safe_join(&root, folder)?;
                    crate::resource_transactions::require_no_pending(&directory)?;
                }
                let plan = plan_local_imports(&root, &paths, &resource_type)?;
                copy_local_imports(&shared, plan)
            })
            .await
            .unwrap_or_else(|error| Err(expected(error.to_string())));
            let failure = result.as_ref().err().map(|error| error.detail.as_deref().unwrap_or(&error.code));
            state.control.finish(&task, failure);
            result
        })
        .await
}

pub(crate) fn copy_local_imports(state: &LauncherState, plan: Vec<LocalImport>) -> AppResult<Vec<ImportedResource>> {
    import_verified_files(
        state, &plan, "resource", |name| format!("{name}{RESOURCE_EXISTS_SUFFIX}"),
        |item, temporary| {
            let mut file = fs::File::open(temporary).map_err(|e| e.to_string())?;
            crate::archives::preflight_zip_file(
                &mut file,
                crate::archives::MAX_ZIP_ENTRIES as u64,
                u64::MAX,
            )
            .map_err(|error| match error {
                crate::archives::ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".to_owned(),
                crate::archives::ZipPreflightError::DirectoryTooLarge
                | crate::archives::ZipPreflightError::Invalid => {
                    format!("{}{RESOURCE_NOT_ZIP_SUFFIX}", item.name)
                }
            })?;
            ZipArchive::new(file).map_err(|_| format!("{}{RESOURCE_NOT_ZIP_SUFFIX}", item.name))?;
            Ok(ImportedResource {
                file_name: item.name.clone(),
                path: crate::storage::display_profile_path(&item.destination),
                size_bytes: item.size,
            })
        },
    ).map_err(|(error, imported)| expected(error).with_param("imported", imported))
}
