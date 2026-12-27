//! Standards-based Modrinth and CurseForge pack import/export into new instances.

use crate::{
    archives::{MAX_ZIP_BYTES, extract_zip_controlled, has_entry, inspect_zip_limits_controlled, open_zip_checked, short_name_shaped, zip_json},
    curseforge_pack::{curse_into, curseforge_pack_file},
    errors::modpacks::NOT_MRPACK, file_inventory::FileRecord, instance_dependencies::dependencies,
    instance_icon::{self, PACK_ICON_LIMIT, PackIconFormat},
    instance_records::PACK_ICON_SUBDIRECTORY,
    launcher_pack::{find_multimc_prefix, has_mcbbs_manifest, mcbbs_into, multimc_into},
    managed_pack::{LockedPackFile, MAX_ARCHIVE_BYTES, PackOrigin, identifier},
    models::Instance, modrinth_pack::mrpack_into,
    pack_files::{MAX_PACK_BYTES, RemoveOnDrop, allowed_download, client, fetch_verified, sweep_pack_downloads},
    pack_staging::{keep_unpublished_stage, pack_staging_directory},
    pack_versions::{API, ApiProject, ApiVersion, json_response, primary},
    path_grants::{PathGrants, PathUse},
    staged_pack::{StagedPack, pack_display_name},
    state::LauncherState,
    storage::{checked_absolute, safe_join},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{collections::{BTreeMap, HashMap, HashSet}, fs, path::{Path, PathBuf}, sync::Arc, time::Duration};
use tauri::{AppHandle, Emitter, State};
use tokio::io::AsyncWriteExt;

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PackImportResult {
    pub instance: Instance,
    pub downloaded: usize,
    pub skipped_optional: usize,
    pub warnings: Vec<String>,
    // Only the in-process caller fetches the optional icon after unlocking.
    #[serde(skip)]
    icon_url: Option<String>,
    #[serde(skip)]
    lock_sha256: Option<String>,
}

fn project_icon_request(state: &LauncherState, url: Option<&str>) -> Option<reqwest::RequestBuilder> {
    let url = allowed_download(url?).ok()?;
    Some(client(state, true).ok()?.get(url))
}

async fn download_project_icon(request: reqwest::RequestBuilder) -> Option<(PackIconFormat, Vec<u8>)> {
    let mut response = request.timeout(Duration::from_secs(10)).send().await.ok()?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size > PACK_ICON_LIMIT as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > PACK_ICON_LIMIT {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some((PackIconFormat::from_bytes(&bytes)?, bytes))
}

async fn write_project_icon(
    directory: &Path,
    format: PackIconFormat,
    bytes: &[u8],
) -> Option<PathBuf> {
    let directory = checked_absolute(directory).ok()?;
    let file_name = format.file_name();
    let mut target = safe_join(&directory, file_name).ok()?;
    if target.exists() {
        // Keep the bytes from the pack override (and its lock checksum).
        let storage = safe_join(&directory, PACK_ICON_SUBDIRECTORY).ok()?;
        fs::create_dir_all(&storage).ok()?;
        target = safe_join(&storage, file_name).ok()?;
    }
    let part = safe_join(target.parent()?, &format!(".icon-{}.part", uuid::Uuid::new_v4())).ok()?;
    let mut part = crate::download_io::DownloadPart::create(part).ok()?;
    part.file().write_all(bytes).await.ok()?;
    part.file().flush().await.ok()?;
    part.publish_new(&target).ok()?;
    Some(target)
}

fn spawn_project_icon(app: &AppHandle, state: &Arc<LauncherState>, pack: &PackImportResult) {
    if pack.icon_url.is_none() {
        return;
    }
    let app = app.clone();
    let state = state.clone();
    let mut pack = pack.clone();
    tauri::async_runtime::spawn(async move {
        let icon = project_icon_request(&state, pack.icon_url.as_deref());
        if keep_project_icon(&state, &mut pack, icon).await {
            let _ = app.emit("launcher://pack-icon-changed", &pack.instance.id);
        }
    });
}

/// Run after registration. A missing, invalid or unwritable icon leaves the
/// successful install and its embedded icon (if any) intact.
async fn keep_project_icon(
    state: &LauncherState,
    result: &mut PackImportResult,
    request: Option<reqwest::RequestBuilder>,
) -> bool {
    let Some(request) = request else { return false };
    let directory = Path::new(&result.instance.game_directory);
    if result.instance.icon_path.as_deref().is_some_and(|path| {
        crate::instance_records::pack_icon_relative(directory, Path::new(path)).is_none()
    }) {
        return false;
    }
    let Some((format, bytes)) = download_project_icon(request).await else {
        return false;
    };
    // A new install takes priority. Never write into a folder reused while
    // the icon request was in flight, even if the instance id was reused.
    let Ok(_operation) = state.operation.try_lock() else { return false };
    let Some(current) = state.instance_record(&result.instance.id) else { return false };
    if current.created_at != result.instance.created_at || current.hidden || !current.isolated
        || current.folder_missing_since.is_some() || current.game_directory != result.instance.game_directory
        || current.icon_path != result.instance.icon_path
    {
        return false;
    }
    if crate::instance_guards::stopped_game_root(state, directory, Some(&current.id)).is_err() {
        return false;
    }
    let Some(expected) = result.lock_sha256.as_deref() else { return false };
    if crate::pack_lock::installed_lock_matches(directory, expected) != Some(true) {
        return false;
    }
    let Some(path) = write_project_icon(directory, format, &bytes).await else {
        return false;
    };
    let saved = state.update(|data| {
        let instance = data.instances.iter_mut()
            .find(|instance| instance.id == result.instance.id)
            .ok_or("实例不存在")?;
        if instance.created_at != result.instance.created_at
            || !crate::storage::same_optional_profile_path(
                instance.icon_path.as_deref(),
                result.instance.icon_path.as_deref(),
            )
            || !crate::storage::same_profile_path(
                &instance.game_directory,
                &result.instance.game_directory,
            )
        {
            return Err(crate::errors::STORAGE_STATE_CHANGED.into());
        }
        instance.icon_path = Some(crate::storage::display_profile_path(&path));
        Ok(instance.clone())
    });
    match saved {
        Ok(instance) => {
            result.instance = instance;
            true
        }
        Err(_) => {
            let _ = fs::remove_file(path);
            false
        }
    }
}

/// The modpack client's transfers use the task's cancel, pause, throttle and stall limit.
impl crate::parts::Hooks for &crate::downloads::DownloadControl {
    async fn cancellable<F: std::future::Future>(&self, future: F) -> Result<F::Output, String> {
        self.during_cancellable_io(future).await
    }
    async fn checkpoint(&self) -> Result<(), String> {
        crate::downloads::DownloadControl::checkpoint(self).await
    }
    async fn throttle(&self, bytes: usize) -> Result<(), String> {
        crate::downloads::DownloadControl::throttle(self, bytes).await
    }
    fn stall_limit(&self) -> std::time::Duration {
        crate::downloads::DownloadControl::stall_limit(self)
    }
    async fn wait_for_stall(&self) {
        crate::downloads::DownloadControl::wait_for_stall(self).await
    }
    fn connections(&self) -> Option<&crate::connections::Connections> {
        Some(crate::downloads::DownloadControl::connections(self))
    }
}

/// A test's stand-in for the Minecraft and loader install of an import, run
/// when the import has no window (never in a release build).
#[cfg(test)]
type ImportInstall = Box<dyn FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String>>;

#[cfg(test)]
thread_local! {
    static IMPORT_INSTALL: std::cell::RefCell<Option<ImportInstall>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_import_install(
    install: impl FnOnce(&BTreeMap<String, String>) -> Result<(String, String, String), String> + 'static,
) {
    IMPORT_INSTALL.with(|slot| *slot.borrow_mut() = Some(Box::new(install)));
}

pub(crate) async fn install_dependencies(
    state: &LauncherState,
    app: Option<&AppHandle>,
    values: &BTreeMap<String, String>,
) -> Result<(String, String, String), String> {
    let (minecraft, loader) = dependencies(values)?;
    state.control.checkpoint().await?;
    const NO_WINDOW: &str = "安装整合包依赖需要启动器窗口";
    #[cfg(test)]
    let test_install = || {
        let install = IMPORT_INSTALL.with(|slot| slot.borrow_mut().take()).ok_or(NO_WINDOW)?;
        install(values)
    };
    if let Some((kind, version)) = loader {
        let result = match app {
            Some(app) => crate::loaders::install_loader_inner(state, app, &kind, &minecraft, &version).await?,
            #[cfg(test)]
            None => {
                let (version_id, loader, loader_version) = test_install()?;
                crate::loaders::LoaderInstallResult { version_id, loader, loader_version, backup_id: None }
            }
            #[cfg(not(test))]
            None => return Err(NO_WINDOW.into()),
        };
        Ok((result.version_id, kind, result.loader_version))
    } else {
        #[cfg(test)]
        if app.is_none() {
            return test_install();
        }
        crate::minecraft::install(state, app.ok_or(NO_WINDOW)?, &minecraft).await?;
        Ok((minecraft, "vanilla".into(), String::new()))
    }
}

fn write_import_lock(
    stage: &Path,
    staged: &StagedPack,
    origin: Option<&PackOrigin>,
    inventory: &[FileRecord],
    include_optional: bool,
) -> Result<FileRecord, String> {
    const LOCK: &str = ".launcher-pack.json";
    let mut paths = HashSet::new();
    for record in inventory {
        let key = record.relative.to_lowercase();
        if key == LOCK || !paths.insert(key) {
            return Err("整合包的文件路径与锁文件冲突或大小写重复".into());
        }
    }
    // Classify by what the stage actually holds. A downloaded file stays managed
    // only if the stage still has exactly its verified bytes at that path; an
    // override layer, an alias spelling or any other change makes it an override.
    let receipts: HashMap<String, &LockedPackFile> = staged
        .files
        .iter()
        .map(|file| (file.path.to_lowercase(), file))
        .collect();
    let mut files = Vec::new();
    let mut overrides = Vec::new();
    for record in inventory {
        let key = record.relative.to_lowercase();
        let managed = receipts.get(&key).filter(|file| {
            !staged.override_paths.contains(&key)
                && !short_name_shaped(&key)
                && file.size == record.size
                && file.sha256.eq_ignore_ascii_case(&record.sha256)
        });
        match managed {
            Some(file) => files.push(*file),
            None => overrides.push(record),
        }
    }
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let mut payload = json!({
        "formatVersion": 2,
        "name": staged.index.name,
        "dependencies": staged.index.dependencies,
        "files": files,
        "overrides": overrides,
        "includeOptional": include_optional,
    });
    if let Some(origin) = origin {
        // Reinstalling the same release must produce a distinct receipt.
        payload["installationId"] = json!(uuid::Uuid::new_v4());
        payload["source"] = serde_json::to_value(origin).map_err(|e| e.to_string())?;
    }
    crate::managed_pack::write_pack_lock(stage, &payload)
}

/// A backup marker alone must not relax another format's limits.
#[derive(Debug, Default)]
struct ImportMarkers {
    personal_only: bool,
    modrinth: bool,
    curse: bool,
    mcbbs_entry: Option<&'static str>,
    multimc_prefix: Option<String>,
}

fn inspect_import_archive(
    source: &Path,
    state: Option<&LauncherState>,
) -> Result<ImportMarkers, String> {
    // First a structural pass under the personal-backup ceiling. Nothing is
    // extracted during detection, so this only bounds inspection work.
    inspect_zip_limits_controlled(source, MAX_ZIP_BYTES, MAX_ZIP_BYTES, MAX_ZIP_BYTES, state)?;
    let personal = has_entry(source, "launcher-backup.json")?;
    let modrinth = has_entry(source, "modrinth.index.json")?;
    let mcbbs_entry = has_mcbbs_manifest(source)?;
    let has_manifest = has_entry(source, "manifest.json")?;
    let curse = has_manifest && mcbbs_entry != Some("manifest.json");
    let multimc_prefix = find_multimc_prefix(source)?;
    // The branch actually taken decides the budget. Every non-personal
    // branch extracts into the instance root, so it must fit the archive and
    // expanded limits before any file is written.
    let personal_only = personal
        && !modrinth
        && !curse
        && mcbbs_entry.is_none()
        && multimc_prefix.is_none();
    if personal && !personal_only {
        // A backup can contain a profile called manifest.json. Check the
        // inventory here and verify its hashes in the personal import.
        let manifest: Value = zip_json(source, "launcher-backup.json")?;
        if manifest["instance"]["versionId"].as_str().is_some_and(|id| !id.is_empty()) {
            let files: Vec<FileRecord> = serde_json::from_value(manifest["files"].clone())
                .map_err(|_| "个人备份缺少文件校验清单")?;
            let mut zip = open_zip_checked(source)?;
            if manifest["formatVersion"] != 1 || zip.len() != files.len() + 1
                || files.iter().any(|file| !zip.by_name(&file.relative).is_ok_and(|entry| entry.size() == file.size))
            {
                return Err("个人备份内容校验失败，现有实例未改变".into());
            }
            return Ok(ImportMarkers { personal_only: true, ..Default::default() });
        }
    }
    if !personal_only {
        inspect_zip_limits_controlled(source, MAX_ARCHIVE_BYTES, MAX_PACK_BYTES, MAX_ARCHIVE_BYTES, state)?;
    }
    Ok(ImportMarkers { personal_only, modrinth, curse, mcbbs_entry, multimc_prefix })
}

/// Publish a finished stage at `target`. A failure keeps the complete stage
/// out of the startup sweep's reach and reports where it is.
fn publish_stage(
    stage: &mut crate::staging::StagingDirectory,
    target: &Path,
) -> Result<(), (PathBuf, String)> {
    stage
        .publish(target)
        .map_err(|error| (keep_unpublished_stage(stage.path()), error.to_string()))
}

/// The folder name an import will receive. It must check the real
/// `<game folder>/versions/` (not `versions/versions/`), so importing the same
/// pack twice yields `<name>-2`.
pub(crate) fn import_folder_name(
    state: &LauncherState,
    config: &crate::models::Config,
    root: &Path,
    desired: &str,
    fallback: &str,
) -> Result<String, String> {
    // A scan can see the published folder before registration. Do not let
    // it revive a missing instance with its old shared game directory.
    let data = state.snapshot()?;
    let reserved = |name: &str| {
        // Match the scanner's case folding before the new directory exists.
        let same_name = |saved: &str| saved.chars().flat_map(char::to_uppercase)
            .eq(name.chars().flat_map(char::to_uppercase));
        if data.instances.iter().any(|instance| {
            crate::models::same_game_folder_path(&instance.game_folder, &config.game_directory)
                && ((instance.is_version_folder() && same_name(&instance.version_id))
                    || instance.derived_from.as_deref().is_some_and(same_name))
        }) {
            return true;
        }
        // An unfinished restore or pack update keeps its parked folder's name.
        crate::instance_guards::require_version_available(state, root, name).is_err_and(|error| {
            matches!(error.as_str(), crate::errors::RESTORE_PENDING | crate::errors::CONVERSION_PENDING)
        })
    };
    let allocate = |label: &str| crate::instance_profiles::unique_version_folder_name_unless(root, label, fallback, reserved);
    let mut name = allocate(desired);
    // A numeric suffix still looks like a Fabric or Quilt installer id.
    if crate::instance_profiles::installer_shaped_folder_name(&name) {
        name = allocate(&format!("Pack-{name}"));
    }
    crate::instance_profiles::require_non_official_folder_name(state, config, &name)?;
    crate::instance_guards::require_version_available(state, root, &name)?;
    Ok(name)
}

async fn import_inner(
    app: Option<&AppHandle>,
    state: &Arc<LauncherState>,
    archive: &Path,
    name: Option<String>,
    key: Option<String>,
    optional: bool,
    origin: Option<PackOrigin>,
) -> Result<PackImportResult, String> {
    // Every import ends with a version or loader install into the configured
    // root (H06); refuse before staging and downloading instead of at the end.
    crate::instance_guards::require_install_root_stopped(state, &state.snapshot()?.config)?;
    let source = archive.to_owned();
    let inspect_state = state.clone();
    let markers = tokio::task::spawn_blocking(move || {
        crate::file_inventory::sync_checkpoint(&inspect_state)?;
        let markers = inspect_import_archive(&source, Some(&inspect_state))?;
        crate::file_inventory::sync_checkpoint(&inspect_state)?;
        Ok::<_, String>(markers)
    }).await.map_err(|error| error.to_string())??;
    let ImportMarkers { personal_only: personal, modrinth, curse, mcbbs_entry, multimc_prefix } = markers;
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let versions = safe_join(&root, "versions")?;
    tokio::fs::create_dir_all(&versions)
        .await
        .map_err(|error| format!("无法创建版本目录：{error}"))?;
    // An online install names its project and version; only the platform's own
    // manifest may carry that baseline, so no other format is tried.
    if origin.as_ref().is_some_and(|origin| !origin.matches_archive(modrinth, curse)) {
        return Err(match origin.as_ref() {
            Some(PackOrigin::Curseforge { .. }) => "CurseForge 整合包缺少 manifest.json，已停止导入".into(),
            _ => "Modrinth 整合包缺少 modrinth.index.json，已停止导入".into(),
        });
    }
    let name = name.as_deref().map(pack_display_name);
    let mut owned_stage = pack_staging_directory(&root)?;
    let stage = owned_stage.path();
    let staged = if modrinth {
        mrpack_into(state, archive, stage, optional).await?
    } else if origin.is_some() && curse {
        curse_into(state, archive, stage, key, optional).await?
    } else if let Some(entry_name) = mcbbs_entry {
        mcbbs_into(state, archive, stage, entry_name, key, optional).await?
    } else if curse {
        curse_into(state, archive, stage, key, optional).await?
    } else if let Some(prefix) = multimc_prefix.as_deref() {
        multimc_into(state, archive, stage, prefix).await?
    } else if personal {
        return import_personal_backup(
            app,
            state,
            archive,
            &mut owned_stage,
            &root,
            name,
        )
        .await;
    } else {
        return Err("无法识别整合包。支持 .mrpack、CurseForge、MultiMC/Prism、MCBBS 整合包和本启动器带清单的个人备份 ZIP；普通未知 ZIP 不会盲目覆盖游戏目录。".into());
    };
    let inventory_state = state.clone();
    let inventory_stage = stage.to_owned();
    let mut inventory = tokio::task::spawn_blocking(move || {
        crate::file_inventory::collect_files_controlled(&inventory_stage, Some(&inventory_state))
    }).await.map_err(|error| error.to_string())??;
    let expanded = inventory.iter().map(|f| f.size).sum::<u64>();
    let index = &staged.index;
    if expanded > MAX_PACK_BYTES {
        return Err("整合包下载与覆盖文件合计超过 8 GiB".into());
    }
    let lock = write_import_lock(stage, &staged, origin.as_ref(), &inventory, optional)?;
    let online_lock = origin.as_ref().map(|_| lock.sha256.clone());
    inventory.push(lock);
    let parents = crate::loader_parents::LoaderParents::before_install(state, &root, &config.game_directory);
    let (version_id, loader, loader_version) =
        install_dependencies(state, app, &index.dependencies).await?;
    state.control.checkpoint().await?;
    // Every import becomes versions/<name>/, with a profile that inherits the
    // installed vanilla base exactly like PCL and HMCL.
    let base = crate::version_context::version_context(&root, &version_id)
        .map(|(base, _)| base)
        .unwrap_or_else(|_| version_id.clone());
    let desired = name.as_deref().unwrap_or(&index.name);
    let folder = import_folder_name(state, &config, &root, desired, &base)?;
    let final_dir = safe_join(&versions, &folder)?;
    if final_dir.exists() {
        return Err("整合包目标已存在".into());
    }
    crate::instance_profiles::write_instance_profile_at(
        state,
        &root,
        stage,
        &folder,
        &base,
        &version_id,
        &loader,
    )?;
    // Publish only after every inventoried file and both generated manifest
    // files are still present. A concurrent cleanup or failed write must never
    // turn into a successful registration with silently missing mods.
    let profile_relative = format!("{folder}.json");
    let profile = fs::read(safe_join(stage, &profile_relative)?).map_err(|e| e.to_string())?;
    let mut expected_inventory = inventory;
    expected_inventory.push(crate::file_inventory::FileRecord {
        relative: profile_relative,
        size: profile.len() as u64,
        sha256: crate::storage::sha256_bytes(&profile),
    });
    crate::file_inventory::verify_staged_files_controlled(state, stage, expected_inventory).await?;
    crate::file_inventory::require_staged_file(stage, &format!("{folder}.json"))?;
    crate::file_inventory::require_staged_file(stage, ".launcher-pack.json")?;
    crate::instance_profiles::prepare_isolated_folders(stage)?;
    let mut instance = crate::instance_scan::build_version_instance(
        desired,
        &folder,
        &final_dir,
        &config.game_directory,
        &loader,
        &loader_version,
    )?;
    if staged.override_paths.contains("icon.png")
        && instance_icon::read_bounded(&stage.join("icon.png"), PACK_ICON_LIMIT)
            .is_some_and(|bytes| PackIconFormat::from_bytes(&bytes).is_some())
    {
        instance.icon_path = Some(Path::new(&instance.game_directory).join("icon.png").to_string_lossy().into_owned());
    }
    // The loader folder this import installed is hidden behind the pack.
    instance.derived_from = parents.derived_from(&version_id, &folder);
    let StagedPack { downloaded, skipped, warnings, .. } = staged;
    // Cancelling while the lock is written must still leave only the disposable stage.
    state.control.checkpoint().await?;
    let task = online_lock.clone().map(|hash| state.control.prepare_pack_install(&instance, hash)).transpose()?;
    crate::instance_guards::require_directory_available(state, &final_dir)?;
    if let Err((kept, error)) = publish_stage(&mut owned_stage, &final_dir) {
        return Err(format!("{PACK_STAGE_KEPT} {}：{error}", kept.display()));
    }
    let instance = crate::instance_scan::register_version_instance(state, instance)
        .map_err(|e| format!("{PACK_FILES_KEPT} {}，登记失败：{e}", final_dir.display()))?;
    if let Some(id) = task {
        // Both online callers fetch an optional icon after this returns.
        state.control.finish_with_result(&id, Ok(&instance));
    }
    Ok(PackImportResult {
        instance,
        icon_url: None,
        lock_sha256: online_lock,
        downloaded,
        skipped_optional: skipped,
        warnings,
    })
}
async fn import_personal_backup(
    app: Option<&AppHandle>,
    state: &Arc<LauncherState>,
    archive: &Path,
    owned_stage: &mut crate::staging::StagingDirectory,
    root: &Path,
    name: Option<String>,
) -> Result<PackImportResult, String> {
    let stage = owned_stage.path();
    let arc = state.clone();
    let path = archive.to_owned();
    let destination = stage.to_owned();
    let metadata: Value = tokio::task::spawn_blocking(move || {
        let metadata: Value = zip_json(&path, "launcher-backup.json")?;
        if metadata["formatVersion"] != 1 {
            return Err("不支持此个人备份格式".into());
        }
        let files: Vec<FileRecord> = serde_json::from_value(metadata["files"].clone())
            .map_err(|_| "个人备份缺少文件校验清单")?;
        extract_zip_controlled(&path, &destination, "", &["launcher-backup.json"], Some(&arc))?;
        if crate::file_inventory::collect_files_controlled(&destination, Some(&arc))? != files {
            return Err("个人备份内容校验失败，现有实例未改变".into());
        }
        Ok::<_, String>(metadata)
    }).await.map_err(|error| error.to_string())??;
    let old: Instance =
        serde_json::from_value(metadata["instance"].clone()).map_err(|_| "个人备份缺少实例信息")?;
    let mut backed_up_files: Vec<crate::file_inventory::FileRecord> = serde_json::from_value(metadata["files"].clone())
        .map_err(|_| "个人备份缺少文件校验清单")?;
    // A version-folder instance's backup carries its own profile (and, for a
    // vanilla folder, its client jar) at the top level. The import writes a
    // fresh profile for its new folder, so the old ones leave the stage and the
    // file list it checks, before anything is downloaded.
    if old.is_version_folder() {
        drop_old_profile_files(owned_stage.path(), &old.version_id, &mut backed_up_files)?;
    }
    let old_value = serde_json::to_value(&old).map_err(|e| e.to_string())?;
    let deps=serde_json::from_value::<BTreeMap<String,String>>(metadata["dependencies"].clone()).ok().filter(|v|!v.is_empty())
        .or_else(|| {
            let loader=old_value["loader"].as_str().unwrap_or("vanilla");
            if loader.is_empty()||loader=="vanilla" {Some(BTreeMap::from([("minecraft".into(),old.version_id.clone())]))}else{None}
        }).ok_or("此旧个人备份缺少加载器依赖元数据，无法保证正确安装。请先在原启动器重新导出带依赖的新备份。")?;
    let parents =
        crate::loader_parents::LoaderParents::before_install(state, root, &state.snapshot()?.config.game_directory);
    let (version_id, loader, loader_version) = install_dependencies(state, app, &deps).await?;
    state.control.checkpoint().await?;
    let config = state.snapshot()?.config;
    let versions = safe_join(root, "versions")?;
    let base = crate::version_context::version_context(root, &version_id)
        .map(|(base, _)| base)
        .unwrap_or_else(|_| version_id.clone());
    let desired = name.as_deref().unwrap_or(&old.name);
    let folder = import_folder_name(state, &config, root, desired, &base)?;
    let final_dir = safe_join(&versions, &folder)?;
    if final_dir.exists() {
        return Err("个人备份目标已存在".into());
    }
    crate::instance_profiles::write_instance_profile_at(
        state,
        root,
        owned_stage.path(),
        &folder,
        &base,
        &version_id,
        &loader,
    )?;
    let profile_relative = format!("{folder}.json");
    let profile = fs::read(safe_join(owned_stage.path(), &profile_relative)?)
        .map_err(|e| e.to_string())?;
    let mut expected_backup = backed_up_files;
    expected_backup.push(crate::file_inventory::FileRecord {
        relative: profile_relative,
        size: profile.len() as u64,
        sha256: crate::storage::sha256_bytes(&profile),
    });
    crate::file_inventory::verify_staged_files_controlled(state, owned_stage.path(), expected_backup).await?;
    crate::file_inventory::require_staged_file(owned_stage.path(), &format!("{folder}.json"))?;
    // Saves marks the instance as isolated. A missing mods folder may be
    // parked in the backup's update history and must stay vacant for Undo.
    fs::create_dir_all(safe_join(owned_stage.path(), "saves")?).map_err(|error| error.to_string())?;
    let mut instance = crate::instance_scan::build_version_instance(
        desired,
        &folder,
        &final_dir,
        &config.game_directory,
        &loader,
        &loader_version,
    )?;
    // The loader folder this import installed is hidden behind the instance.
    instance.derived_from = parents.derived_from(&version_id, &folder);
    if let Some(relative) = old.icon_path.as_deref().and_then(|icon| {
        crate::instance_records::pack_icon_relative(Path::new(&old.game_directory), Path::new(icon))
    }) {
        if instance_icon::read_bounded(&owned_stage.path().join(relative), PACK_ICON_LIMIT)
            .is_some_and(|bytes| PackIconFormat::from_bytes(&bytes).is_some())
        {
            instance.icon_path = Some(Path::new(&instance.game_directory).join(relative).to_string_lossy().into_owned());
        }
    }
    state.control.checkpoint().await?;
    crate::instance_guards::require_directory_available(state, &final_dir)?;
    if let Err((kept, error)) = publish_stage(owned_stage, &final_dir) {
        return Err(format!(
            "无法提交个人备份，完整暂存目录保留在 {}：{error}",
            kept.display()
        ));
    }
    let instance = crate::instance_scan::register_version_instance(state, instance).map_err(|error| {
        format!("个人备份已完整保留在 {}，登记失败：{error}", final_dir.display())
    })?;
    Ok(PackImportResult {
        instance,
        icon_url: None,
        lock_sha256: None,
        downloaded: 0,
        skipped_optional: 0,
        warnings: Vec::new(),
    })
}

/// Leave a version-folder backup's own `<id>.json`, `<id>.jar` and
/// `<id>.json.backup-<uuid>` (top level) out of the stage
/// and out of `files`. The import writes a new profile for its own folder.
fn drop_old_profile_files(stage: &Path, old_id: &str, files: &mut Vec<FileRecord>) -> Result<(), String> {
    let profile = format!("{old_id}.json").to_ascii_lowercase();
    let jar = format!("{old_id}.jar").to_ascii_lowercase();
    let private_jar = format!(".voxelight-client/{jar}");
    let old_file = |relative: &str| {
        let lower = relative.to_ascii_lowercase();
        lower == private_jar || !relative.contains('/') && (lower == profile || lower == jar
            || crate::instance_profiles::profile_backup_token(relative, old_id).is_some())
    };
    for record in files.iter().filter(|record| old_file(&record.relative)) {
        let path = safe_join(stage, &record.relative)?;
        if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
            fs::remove_file(&path).map_err(|error| format!("无法移除个人备份中的旧版本配置：{error}"))?;
        }
    }
    files.retain(|record| !old_file(&record.relative));
    Ok(())
}

#[tauri::command]
pub async fn import_modpack(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    path: String,
    name: Option<String>,
    curseforge_api_key: Option<String>,
    include_optional: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackImportResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let path = crate::storage::display_profile_path(&grants.consume(PathUse::PackRead, &path, &window)?);
            let archive = checked_absolute(Path::new(&path))?;
            if !archive.is_file()
                || archive
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_none_or(|s| !["zip", "mrpack"].contains(&s.to_ascii_lowercase().as_str()))
            {
                return Err("请选择 .mrpack 或 .zip 文件".into());
            }
            let _operation = state.operation.lock().await;
            let task = state.control.begin("modpack", &path, "导入整合包")?;
            let result = import_inner(
                Some(&app),
                state.inner(),
                &archive,
                name,
                curseforge_api_key,
                include_optional.unwrap_or(false),
                None,
            )
            .await;
            state.control.finish_with_result(&task, result.as_ref().map(|pack| &pack.instance));
            result.map_err(crate::errors::expected)
        })
        .await
}
#[tauri::command]
pub async fn install_modrinth_modpack(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
    modpack_version_id: String,
    name: Option<String>,
    include_optional: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackImportResult> {
    let shared = state.inner().clone();
    let install_state = shared.clone();
    let install_project = project_id.clone();
    let install_version = modpack_version_id.clone();
    let install_name = name.clone();
    let optional = include_optional.unwrap_or(false);
    let install = async {
        install_modrinth_modpack_body(
            &app,
            &install_state,
            &install_project,
            &install_version,
            install_name,
            optional,
        )
        .await
    };
    run_modrinth_modpack_command(
        &shared,
        request_id.as_deref(),
        project_id,
        modpack_version_id,
        name,
        optional,
        install,
        |pack| spawn_project_icon(&app, &shared, pack),
    )
    .await
}

async fn run_modrinth_modpack_command<F>(
    state: &Arc<LauncherState>,
    request_id: Option<&str>,
    project_id: String,
    modpack_version_id: String,
    name: Option<String>,
    include_optional: bool,
    install: F,
    spawn_project_icon: impl FnOnce(&PackImportResult),
) -> crate::errors::AppResult<PackImportResult>
where
    F: std::future::Future<Output = Result<PackImportResult, String>>,
{
    state
        .request_ledger
        .once(request_id, async {
            identifier(&project_id)?;
            identifier(&modpack_version_id)?;
            let _operation = state.operation.lock().await;
            let display = name.as_deref().map(str::trim).filter(|name| !name.is_empty());
            let retry = crate::downloads::RetryRequest::ModrinthModpack {
                project_id: project_id.clone(),
                modpack_version_id: modpack_version_id.clone(),
                name: name.clone(),
                include_optional,
            };
            let task = state.control.begin_recorded("modpack", &project_id, "安装 Modrinth 整合包", display, retry)?;
            let result = install.await;
            forget_retry_when_kept(state, &task, &result);
            state.control.finish_with_result(&task, result.as_ref().map(|pack| &pack.instance));
            drop(_operation);
            let pack = result.map_err(crate::errors::expected)?;
            spawn_project_icon(&pack);
            Ok(pack)
        })
        .await
}

#[tauri::command]
pub async fn install_curseforge_modpack(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
    file_id: u64,
    name: Option<String>,
    include_optional: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<PackImportResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            crate::resource_request::project_id(&project_id)?;
            if file_id == 0 || file_id > u32::MAX as u64 {
                return Err("CurseForge 文件标识超出范围".into());
            }
            let _operation = state.operation.lock().await;
            let display = name.as_deref().map(str::trim).filter(|name| !name.is_empty());
            let retry = crate::downloads::RetryRequest::CurseforgeModpack {
                project_id: project_id.clone(),
                file_id,
                name: name.clone(),
                include_optional: include_optional.unwrap_or(false),
            };
            let task = state.control.begin_recorded("modpack", &project_id, "安装 CurseForge 整合包", display, retry)?;
            let result = install_curseforge_modpack_body(&app, &state, &project_id, file_id, name, include_optional.unwrap_or(false)).await;
            forget_retry_when_kept(&state, &task, &result);
            state.control.finish_with_result(&task, result.as_ref().map(|pack| &pack.instance));
            drop(_operation);
            let pack = result.map_err(crate::errors::expected)?;
            spawn_project_icon(&app, &state, &pack);
            Ok(pack)
        })
        .await
}

/// A CurseForge modpack install retried from the Downloads page: queued behind
/// the operation lock, then the same install as the interactive one. The
/// journal never holds a key, so the retry uses the saved or built-in one.
pub(crate) async fn run_queued_curseforge_modpack(
    app: AppHandle,
    state: Arc<LauncherState>,
    task: String,
    project_id: String,
    file_id: u64,
    name: Option<String>,
    include_optional: bool,
) {
    let result = state
        .control
        .run_queued(&state.operation, &task, || async {
            let result = install_curseforge_modpack_body(&app, &state, &project_id, file_id, name, include_optional).await;
            forget_retry_when_kept(&state, &task, &result);
            result.inspect(|pack| state.control.record_instance(&task, &pack.instance))
        })
        .await;
    if let Some(Ok(pack)) = result {
        spawn_project_icon(&app, &state, &pack);
    } else if let Some(Err(error)) = result {
        crate::launcher_log::log(&app, &state, "error", error);
    }
}

/// A Modrinth modpack install retried from the Downloads page: queued behind
/// the operation lock, then the same install as the interactive one.
pub(crate) async fn run_queued_modpack(
    app: AppHandle,
    state: Arc<LauncherState>,
    task: String,
    project_id: String,
    modpack_version_id: String,
    name: Option<String>,
    include_optional: bool,
) {
    let result = state
        .control
        .run_queued(&state.operation, &task, || async {
            let result = install_modrinth_modpack_body(&app, &state, &project_id, &modpack_version_id, name, include_optional).await;
            forget_retry_when_kept(&state, &task, &result);
            result.inspect(|pack| state.control.record_instance(&task, &pack.instance))
        })
        .await;
    if let Some(Ok(pack)) = result {
        spawn_project_icon(&app, &state, &pack);
    } else if let Some(Err(error)) = result {
        crate::launcher_log::log(&app, &state, "error", error);
    }
}

/// A failure after the pack was staged or published keeps those files; a
/// second run would make another copy, so such a task is not offered again.
fn forget_retry_when_kept<T>(state: &LauncherState, task: &str, result: &Result<T, String>) {
    if result.as_ref().err().is_some_and(|error| error.starts_with(PACK_STAGE_KEPT) || error.starts_with(PACK_FILES_KEPT)) {
        state.control.set_retry(task, None);
    }
}

pub(crate) const PACK_STAGE_KEPT: &str = "无法提交整合包，完整暂存目录保留在";
pub(crate) const PACK_FILES_KEPT: &str = "整合包文件已完整保留在";

async fn install_modrinth_modpack_body(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    project_id: &str,
    modpack_version_id: &str,
    name: Option<String>,
    include_optional: bool,
) -> Result<PackImportResult, String> {
    async {
        // A retried install reads these from the journal on disk, so both
        // callers pass this check before any request is built from them.
        identifier(project_id)?;
        identifier(modpack_version_id)?;
        // The operation lock is held from here to the dependency install, so
        // refusing now is final and saves downloading a pack that cannot install.
        crate::instance_guards::require_install_root_stopped(&state, &state.snapshot()?.config)?;
        let api = client(&state, false)?;
        let project: ApiProject =
            crate::resource_tasks::task_metadata(state, json_response(api.get(format!("{API}/project/{project_id}")))).await?;
        if project.project_type != "modpack" {
            return Err("所选项目不是整合包".into());
        }
        let version: ApiVersion =
            crate::resource_tasks::task_metadata(state, json_response(api.get(format!("{API}/version/{modpack_version_id}")))).await?;
        if version.project_id != project.id {
            return Err("整合包版本不属于所选项目".into());
        }
        let file = primary(&version)?;
        if !file.filename.to_ascii_lowercase().ends_with(".mrpack") {
            return Err(NOT_MRPACK.into());
        }
        let name = pack_display_name(name.as_deref().unwrap_or(&project.title));
        let directory = checked_absolute(&state.data_dir.join("pack-downloads"))?;
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        sweep_pack_downloads(&directory, std::time::Duration::from_secs(24 * 60 * 60));
        let archive = safe_join(&directory, &format!("{}.mrpack", uuid::Uuid::new_v4()))?;
        // The verified bytes stay in pack-cache; this copy only feeds the import.
        let _downloaded = RemoveOnDrop(archive.clone());
        fetch_verified(
            &state,
            &[file.url.clone()],
            &archive,
            file.size,
            &file.hashes,
        )
        .await?;
        let mut result = import_inner(
            Some(app),
            state,
            &archive,
            Some(name),
            None,
            include_optional,
            Some(PackOrigin::Modrinth {
                project_id: project.id,
                version_id: version.id,
                version_number: version.version_number,
            }),
        )
        .await?;
        result.icon_url = project.icon_url.as_str().map(str::to_owned);
        Ok(result)
    }
    .await
}

async fn install_curseforge_modpack_body(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    project_id: &str,
    file_id: u64,
    name: Option<String>,
    include_optional: bool,
) -> Result<PackImportResult, String> {
    // A retried install reads these from the journal on disk, so both callers
    // pass this check before any request is built from them.
    let project_id = crate::resource_request::project_id(project_id)?;
    if file_id == 0 || file_id > u32::MAX as u64 {
        return Err("CurseForge 文件标识超出范围".into());
    }
    // The operation lock is held from here to the dependency install, so
    // refusing now is final and saves downloading a pack that cannot install.
    crate::instance_guards::require_install_root_stopped(&state, &state.snapshot()?.config)?;
    // Never a key from the journal: a retry uses the saved or built-in key.
    let session = crate::curseforge_packs::CfSession::new(state, None)?;
    let (project, file, url) = curseforge_pack_file(state, &session, project_id, file_id).await?;
    let name = pack_display_name(name.as_deref().unwrap_or(&project.name));
    let sha1 = file.sha1.clone().ok_or("CurseForge 文件没有 SHA-1，无法校验")?;
    let directory = checked_absolute(&state.data_dir.join("pack-downloads"))?;
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    sweep_pack_downloads(&directory, std::time::Duration::from_secs(24 * 60 * 60));
    let archive = safe_join(&directory, &format!("{}.zip", uuid::Uuid::new_v4()))?;
    // The verified bytes stay in pack-cache; this copy only feeds the import.
    let _downloaded = RemoveOnDrop(archive.clone());
    fetch_verified(
        &state,
        &[url],
        &archive,
        file.size,
        &BTreeMap::from([("sha1".into(), sha1)]),
    )
    .await?;
    let mut result = import_inner(
        Some(app),
        state,
        &archive,
        Some(name),
        None,
        include_optional,
        Some(PackOrigin::Curseforge {
            project_id,
            file_id,
            version_number: file.label,
        }),
    )
    .await?;
    result.icon_url = project.icon_url;
    Ok(result)
}

#[cfg(test)]
pub(crate) mod tests;
