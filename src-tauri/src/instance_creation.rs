//! Creating an instance, also as a copy of another.

use crate::{
    errors::{AppResult, expected},
    instance_profiles::{copy_profile_base, copy_profile_metadata, default_instance_name, folder_name_taken, official_version_name, prepare_isolated_folders, profile_backup_token, require_non_official_folder_name, unique_unreserved_version_folder_name, validate_instance_name, vanilla_terminal_profile, write_instance_profile},
    loader_parents::LoaderParents, minecraft, models::Instance,
    state::{LauncherState, Shared},
    storage::{safe_join, validate_id, validate_version_folder_name},
};
use serde_json::Value;
use std::{path::Path, sync::Arc};
use tauri::AppHandle;

#[tauri::command]
pub fn create_instance(
    state: Shared<'_>,
    name: String,
    version_id: String,
) -> Result<Instance, String> {
    create_instance_inner(&state, name, version_id)
}

/// The assistant and MCP create entry point. It promotes an installed version
/// profile into `versions/<name>/` exactly like the window's create flow.
pub(crate) fn create_instance_inner(
    state: &LauncherState,
    name: String,
    version_id: String,
) -> Result<Instance, String> {
    let name = validate_instance_name(&name)?;
    create_instance_from_version_inner(state, Some(name), version_id)
}

/// `create_instance_inner` for a caller that already holds the operation lock
/// (the Lumen and MCP tool queues for it before checking its permission
/// again). The lock is not reentrant, so taking it here would always fail.
pub(crate) fn create_instance_locked(
    state: &LauncherState,
    name: String,
    version_id: String,
) -> Result<Instance, String> {
    let name = validate_instance_name(&name)?;
    create_instance_from_version_impl(state, Some(name), version_id, None)
}

#[tauri::command]
pub async fn suggest_instance_name(
    state: Shared<'_>,
    game_version: String,
    loader: String,
) -> AppResult<String> {
    validate_id(&game_version).map_err(expected)?;
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))
        .map_err(expected)?;
    Ok(default_instance_name(&root, &game_version, &loader))
}

/// Create and install a new instance in `versions/<name>/` with isolation on.
#[tauri::command]
pub async fn create_game_instance(
    app: AppHandle,
    state: Shared<'_>,
    name: Option<String>,
    game_version: String,
    loader: String,
    loader_version: String,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            create_game_instance_inner(&app, &state, name, game_version, loader, loader_version)
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn create_game_instance_inner(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    name: Option<String>,
    game_version: String,
    loader: String,
    loader_version: String,
) -> Result<Instance, String> {
    crate::loader_versions::refuse_unsupported_build(&loader, &game_version, &loader_version)?;
    let install_state = state.clone();
    let install_version = game_version.clone();
    let install_loader = loader.clone();
    let install = async move {
        if install_loader == "vanilla" {
            let (_, base) = minecraft::install(&install_state, app, &install_version).await?;
            let base_id = base["id"].as_str().filter(|id| !id.is_empty()).unwrap_or(&install_version).to_owned();
            Ok::<_, String>((base_id, install_version, String::new()))
        } else {
            // The loader install checks its destination before fetching the game.
            let installed = crate::loaders::install_loader_inner(
                &install_state,
                app,
                &install_loader,
                &install_version,
                &loader_version,
            )
            .await?;
            Ok((install_version, installed.version_id, installed.loader_version))
        }
    };
    create_game_instance_with(state, name, game_version, loader, install).await
}

/// The downloads-history kind of a create. It has no retry runner.
pub(crate) const CREATE_INSTANCE_TASK_KIND: &str = "instance-create";

/// Create a standard instance folder around an install step. Kept separate so
/// a behavioural test can supply the install instead of downloading a game.
pub(crate) async fn create_game_instance_with<F>(
    state: &Arc<LauncherState>,
    name: Option<String>,
    game_version: String,
    loader: String,
    install: F,
) -> Result<Instance, String>
where
    F: std::future::Future<Output = Result<(String, String, String), String>>,
{
    validate_id(&game_version)?;
    if !matches!(loader.as_str(), "vanilla" | "fabric" | "quilt" | "forge" | "neoforge") {
        return Err(crate::errors::INSTANCE_CREATE_UNSUPPORTED_LOADER.into());
    }
    crate::loader_versions::refuse_unsupported_build(&loader, &game_version, "")?;
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    let config = state.snapshot()?.config;
    let root = crate::instance_guards::require_install_root_stopped(state, &config)?;
    let name = match name.filter(|name| !name.trim().is_empty()) {
        Some(name) => validate_version_folder_name(&name)?,
        None => default_instance_name(&root, &game_version, &loader),
    };
    // The install creates versions/<game_version> for vanilla, but only when it
    // does not exist yet. Typing that id while the folder exists must not
    // reinstall over a user's shared instance and silently isolate it.
    let registers_vanilla_folder = loader == "vanilla" && name == game_version;
    crate::instance_guards::require_version_available(state, &root, &name)?;
    if loader != "vanilla" && name == game_version {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    if name != game_version && official_version_name(state, &config, &name) {
        return Err(crate::errors::INSTANCE_OFFICIAL_NAME.into());
    }
    if folder_name_taken(&root, &name) {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    let parents = LoaderParents::before_install(state, &root, &config.game_directory);
    // Not an "install" task: a retry of that kind (also an old row without a
    // payload) reinstalls only the vanilla version and creates no instance.
    // A failed create is started again from the create dialog.
    let task = state.control.begin_with_display(
        CREATE_INSTANCE_TASK_KIND,
        &game_version,
        &format!("创建实例 {name}"),
        &name,
    )?;
    let result = async {
        let (base_id, installed_id, detected_loader_version) = install.await?;
        // The install caches the official manifest; check the name again now
        // that the complete id list is available offline.
        if name != game_version && official_version_name(state, &config, &name) {
            return Err(crate::errors::INSTANCE_OFFICIAL_NAME.into());
        }
        if registers_vanilla_folder {
            crate::instance_guards::require_version_available(state, &root, &name)?;
        } else {
            write_instance_profile(state, &root, &name, &base_id, &installed_id, &loader)?;
        }
        let (detected_loader, detected_version) = if loader == "vanilla" {
            ("vanilla".to_owned(), String::new())
        } else {
            (loader.clone(), detected_loader_version)
        };
        let directory = safe_join(&root, &format!("versions/{name}"))?;
        if !safe_join(&directory, &format!("{name}.json"))?.is_file() {
            return Err("实例版本配置缺失，未登记实例".into());
        }
        // The intermediate loader profile stays on disk for launching. Hide it
        // only when this call created it; an existing folder may be the user's
        // own visible instance (for example the vanilla base of a named create).
        let derived_from = parents.derived_from(&installed_id, &name);
        state.update(|data| {
            if let Some(existing) = data.instances.iter_mut().find(|instance| {
                crate::models::matches_version_folder(instance, &config.game_directory, &name)
            }) {
                data.pending_named_isolations.remove(&existing.id);
                existing.hidden = false;
                existing.folder_missing_since = None;
                // A retry for the previous files must not follow a reused folder ID.
                existing.created_at = chrono::Utc::now().to_rfc3339();
                existing.version_id.clone_from(&name);
                crate::instance_records::set_version_directory(existing, &crate::storage::display_profile_path(&directory));
                existing.isolated = true;
                existing.loader = detected_loader;
                existing.loader_version = detected_version;
                existing.derived_from = derived_from;
                existing.issue = None;
                return Ok(existing.clone());
            }
            let id = crate::instance_records::version_instance_id(&config.game_directory, &name);
            if data.instances.iter().any(|instance| instance.id == id) {
                return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
            }
            let instance = Instance {
                id,
                name: name.clone(),
                version_id: name.clone(),
                game_directory: crate::storage::display_profile_path(&directory),
                created_at: chrono::Utc::now().to_rfc3339(),
                last_played: None,
                category: "normal".into(),
                loader: detected_loader,
                loader_version: detected_version,
                kind: "version".into(),
                game_folder: config.game_directory.clone(),
                isolated: true,
                hidden: false,
                folder_missing_since: None,
                issue: None,
                derived_from,
                ..Default::default()
            };
            data.instances.push(instance.clone());
            Ok(instance)
        })
    }
    .await;
    state.control.finish_with_result(&task, result.as_ref());
    if let Err(error) = &result {
        let line = format!(
            "{} [error] 创建实例失败：{error}\n",
            chrono::Utc::now().to_rfc3339()
        );
        let _ = crate::process_output::append_log(&state.data_dir.join("logs"), &line);
    }
    result
}

/// Promote an already installed profile (for example an imported OptiFine
/// installer) into a standard named instance folder.
#[tauri::command]
pub fn create_instance_from_version(
    state: Shared<'_>,
    name: Option<String>,
    version_id: String,
) -> AppResult<Instance> {
    create_instance_from_version_inner(&state, name, version_id).map_err(expected)
}

pub(crate) fn create_instance_from_version_inner(
    state: &LauncherState,
    name: Option<String>,
    version_id: String,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    create_instance_from_version_impl(state, name, version_id, None)
}

/// The same creation for callers that already hold the operation lock (the
/// resource create path queues for it before installing). `derived_from` is
/// the loader folder the caller's own install created for this instance (see
/// `LoaderParents`); promoting a profile that was already there passes `None`.
pub(crate) fn create_instance_from_version_impl(
    state: &LauncherState,
    name: Option<String>,
    version_id: String,
    derived_from: Option<String>,
) -> Result<Instance, String> {
    create_instance_from_version_with_registration(state, name, version_id, derived_from, |_, _| {})
}

/// The registration callback sees the final ID even when a retained row is revived.
pub(crate) fn create_instance_from_version_with_registration(
    state: &LauncherState,
    name: Option<String>,
    version_id: String,
    derived_from: Option<String>,
    registered: impl FnOnce(&mut crate::models::Persisted, &Instance),
) -> Result<Instance, String> {
    validate_id(&version_id)?;
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    // Creating a new folder from an installed profile only reads the shared
    // versions/ tree. Other instances may keep running; only an operation on
    // the same folder needs its game stopped.
    let (base, loader) = crate::version_context::version_context_for(state, &root, &version_id)?;
    let loader = loader.unwrap_or_else(|| "vanilla".into());
    let (_, loader_version) = crate::version_context::loader_context_for(state, &root, &version_id);
    let name = match name.filter(|name| !name.trim().is_empty()) {
        Some(name) => validate_version_folder_name(&name)?,
        None => default_instance_name(&root, &base, &loader),
    };
    if name != base {
        require_non_official_folder_name(state, &config, &name)?;
    }
    if folder_name_taken(&root, &name) {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    write_instance_profile(state, &root, &name, &base, &version_id, &loader)?;
    let directory = crate::storage::display_profile_path(
        &safe_join(&root, &format!("versions/{name}"))?,
    );
    let instance = Instance {
        id: crate::instance_records::version_instance_id(&config.game_directory, &name),
        name: name.clone(),
        version_id: name.clone(),
        game_directory: directory,
        created_at: chrono::Utc::now().to_rfc3339(),
        last_played: None,
        category: "normal".into(),
        loader,
        loader_version,
        kind: "version".into(),
        game_folder: config.game_directory.clone(),
        isolated: true,
        hidden: false,
        folder_missing_since: None,
        issue: None,
        derived_from: derived_from.filter(|parent| !parent.eq_ignore_ascii_case(&name)),
        ..Default::default()
    };
    crate::instance_scan::register_version_instance_with(state, instance, registered)
}

/// PCL's "copy version": copy the version folder to a new folder, rename the
/// JSON id, and register it as an isolated instance.
#[tauri::command]
pub async fn copy_instance(
    state: Shared<'_>,
    instance_id: String,
    name: Option<String>,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            copy_instance_inner(&state, &instance_id, name.as_deref())
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn copy_instance_inner(
    state: &Arc<LauncherState>,
    instance_id: &str,
    name: Option<&str>,
) -> Result<Instance, String> {
    let _guard = state.operation.lock().await;
    crate::instance_guards::require_no_pending_restore(state, instance_id)?;
    let data = state.snapshot()?;
    let mut source = data
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .cloned()
        .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
    if !source.is_version_folder() {
        let clone_name = match name.filter(|name| !name.trim().is_empty()) {
            Some(name) => name.to_owned(),
            None => format!("{} Copy", source.name),
        };
        return crate::instances::clone_instance_for_state_locked(state, instance_id.to_owned(), clone_name)
            .await;
    }
    // Only legacy records without an owner use the active game folder.
    if source.game_folder.is_empty() {
        source.game_folder.clone_from(&data.config.game_directory);
    }
    let root = crate::storage::configured_game_root(Path::new(&source.game_folder))?;
    let name = match name.filter(|name| !name.trim().is_empty()) {
        Some(name) => validate_version_folder_name(name)?,
        None => unique_unreserved_version_folder_name(
            state, &data.instances, &source.game_folder, &root, &format!("{} Copy", source.name), &source.version_id,
        ),
    };
    require_non_official_folder_name(state, &data.config, &name)?;
    crate::instance_guards::require_version_available(state, &root, &name)?;
    if folder_name_taken(&root, &name)
        || crate::instance_profiles::version_folder_name_registered(&data.instances, &source.game_folder, &name)
    {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    state.games.require_instance_stopped(instance_id)?;
    let source_dir = crate::storage::checked_absolute(&safe_join(
        &root,
        &format!("versions/{}", source.version_id),
    )?)?;
    state
        .games
        .require_directory_stopped(&source_dir, Some(instance_id), false)?;
    crate::resource_transactions::require_no_resource_transaction(&source_dir)?;
    let destination = safe_join(&root, &format!("versions/{name}"))?;
    if destination.exists() {
        return Err("实例文件夹名已存在，请换一个名称".into());
    }
    // File copying and profile rewriting are blocking work; keep them off the
    // async runtime. Everything happens in an owned staging directory and is
    // published with a single rename, so a failure never leaves a half copy.
    let task = state.control.begin_with_display("clone", instance_id, &name, &name)?;
    let worker = state.clone();
    let result = tokio::task::spawn_blocking(move || {
        copy_and_register(&worker, source, &root, name, &destination)
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()));
    state.control.finish_with_result(&task, result.as_ref());
    result
}

fn copy_and_register(
    state: &LauncherState,
    source: Instance,
    root: &Path,
    name: String,
    destination: &Path,
) -> Result<Instance, String> {
    let prepared = copy_version_folder(state, &source, root, &name)?;
    let profile_path = destination.join(format!("{name}.json"));
    let owned_key = crate::loader_switch::owned_profile_key(&profile_path);
    let profile_hash = crate::storage::sha256_bytes(&prepared.profile);
    let directory = crate::storage::display_profile_path(&destination);
    let icon_path = source.icon_path.as_deref().map(|path| {
        crate::instance_records::pack_icon_relative(
            Path::new(&source.game_directory),
            Path::new(path),
        )
        .map_or_else(
            || path.to_owned(),
            |relative| Path::new(&directory).join(relative).to_string_lossy().into_owned(),
        )
    });
    let source_for_record = source;
    let name_for_record = name;
    let registered = state.update(|data| {
        let id = crate::instance_records::version_instance_id(&source_for_record.game_folder, &name_for_record);
        crate::instance_scan::require_version_owner(
            &data.instances, &id, &source_for_record.game_folder, &name_for_record,
        )?;
        // A scan may already have registered the newly published copy.
        data.instances.retain(|instance| instance.id != id);
        data.owned_profiles.insert(owned_key.clone(), profile_hash.clone());
        let instance = Instance {
            id,
            name: name_for_record.clone(),
            version_id: name_for_record.clone(),
            game_directory: directory.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            last_played: None,
            last_patched_lwjgl: None,
            failed_patched_lwjgl_sha256: None,
            category: source_for_record.category.clone(),
            icon_path,
            notes: source_for_record.notes.clone(),
            max_memory_mb: source_for_record.max_memory_mb,
            memory_mode: source_for_record.memory_mode.clone(),
            min_memory_mb: source_for_record.min_memory_mb,
            java_path: source_for_record.java_path.clone(),
            jvm_arguments: source_for_record.jvm_arguments.clone(),
            game_proxy_mode: source_for_record.game_proxy_mode.clone(),
            screen_width: source_for_record.screen_width,
            screen_height: source_for_record.screen_height,
            total_play_time: 0,
            play_days: Default::default(),
            loader: source_for_record.loader.clone(),
            loader_version: source_for_record.loader_version.clone(),
            kind: "version".into(),
            game_folder: source_for_record.game_folder.clone(),
            isolated: true,
            hidden: false,
            folder_missing_since: None,
            issue: None,
            derived_from: None,
        };
        data.instances.push(instance.clone());
        Ok(instance)
    });
    match registered {
        Ok(instance) => Ok(instance),
        Err(error) => {
            // The record is the only reason the copy exists; never leave an
            // unregistered folder behind.
            let _ = std::fs::remove_dir_all(&destination);
            Err(format!("复制实例登记失败，已清理复制文件夹：{error}"))
        }
    }
}

#[cfg(test)]
pub(crate) static COPY_STAGE_HOOK: std::sync::Mutex<Option<(String, Box<dyn FnMut(&Path) + Send>)>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) fn set_copy_stage_hook(
    name: &str,
    hook: Option<Box<dyn FnMut(&Path) + Send>>,
) {
    *COPY_STAGE_HOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
        hook.map(|hook| (name.to_owned(), hook));
}

pub(crate) struct CopiedVersionFolder {
    profile: Vec<u8>,
}

/// Copy `versions/<source.version_id>/` into a staging folder, rewrite its
/// profile so the copy keeps the real Minecraft version, then publish it at
/// `versions/<name>/`.
pub(crate) fn copy_version_folder(
    state: &LauncherState,
    source: &Instance,
    root: &Path,
    name: &str,
) -> Result<CopiedVersionFolder, String> {
    let source_dir = crate::storage::checked_absolute(&safe_join(
        root,
        &format!("versions/{}", source.version_id),
    )?)?;
    let files = crate::file_inventory::collect_instance_files_controlled(&source_dir, Some(state))?;
    let staging_parent = safe_join(root, ".voxelight-staging")?;
    let staging = safe_join(&staging_parent, &format!(".copy-{}", uuid::Uuid::new_v4()))?;
    let mut staging = crate::staging::StagingDirectory::create_locked(staging)?;
    crate::file_inventory::copy_into_snapshot(
        &source_dir, staging.path(), &files, crate::file_inventory::InventoryScope::Instance, Some(state),
    )?;
    let profile_path = staging.path().join(format!("{}.json", source.version_id));
    let bytes = std::fs::read(&profile_path)
        .map_err(|error| format!("复制的实例缺少版本配置：{error}"))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|error| format!("版本配置无效：{error}"))?;
    // An official vanilla folder becomes the PCL-style child of that folder,
    // so the copy keeps its Minecraft version. A complete merged loader
    // profile from another launcher is copied as-is instead: adding
    // inheritsFrom would make the launch resolver concatenate the game
    // arguments and pass --username & co. twice. Anything else inherits the
    // real base found from its own fields.
    let config = state.snapshot()?.config;
    let normalized = crate::merged_profile::normalized(value.clone());
    let base = if vanilla_terminal_profile(state, &config, &value, &source.version_id) {
        Some(source.version_id.clone())
    } else if crate::merged_profile::is_complete(&normalized) {
        None
    } else {
        Some(copy_profile_base(root, source, name, &value)?)
    };
    let profile =
        Value::Object(copy_profile_metadata(&value, name, base.as_deref(), &source.version_id));
    let output = serde_json::to_vec_pretty(&profile).map_err(|error| error.to_string())?;
    std::fs::write(staging.path().join(format!("{name}.json")), &output)
        .map_err(|error| format!("无法写入复制实例的版本配置：{error}"))?;
    std::fs::remove_file(&profile_path)
        .map_err(|error| format!("无法整理复制实例的版本配置：{error}"))?;
    // The client JARs carry the version's name: the public one and the verified private copy.
    let mut clients = Vec::new();
    for folder in ["", ".voxelight-client/"] {
        let old = format!("{folder}{}.jar", source.version_id);
        let new = format!("{folder}{name}.jar");
        let (from, to) = (safe_join(staging.path(), &old)?, safe_join(staging.path(), &new)?);
        if from.is_file() && (folder.is_empty() || !to.exists()) {
            std::fs::rename(&from, &to)
                .map_err(|error| format!("无法整理复制实例的客户端文件：{error}"))?;
            clients.push((old, new));
        }
    }
    // A stale profile backup must not become part of a new copy.
    for file in &files {
        if profile_backup_token(&file.relative, &source.version_id).is_some() {
            std::fs::remove_file(safe_join(staging.path(), &file.relative)?)
                .map_err(|error| format!("无法整理复制实例的版本配置：{error}"))?;
        }
    }
    let mut expected: Vec<crate::file_inventory::FileRecord> = files
        .iter()
        .filter(|record| {
            !record.relative.eq_ignore_ascii_case(&format!("{}.json", source.version_id))
                && profile_backup_token(&record.relative, &source.version_id).is_none()
        })
        .cloned()
        .map(|mut record| {
            if let Some((_, new)) = clients.iter().find(|(old, _)| record.relative.eq_ignore_ascii_case(old)) {
                record.relative.clone_from(new);
            }
            record
        })
        .collect();
    expected.push(crate::file_inventory::FileRecord {
        relative: format!("{name}.json"),
        size: output.len() as u64,
        sha256: crate::storage::sha256_bytes(&output),
    });
    #[cfg(test)]
    {
        let mut hook = COPY_STAGE_HOOK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some((expected, mut run)) = hook.take() {
            if expected == name {
                run(staging.path());
            } else {
                *COPY_STAGE_HOOK
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some((expected, run));
            }
        }
    }
    crate::file_inventory::verify_staged_files(staging.path(), &expected, Some(state))?;
    prepare_isolated_folders(staging.path())?;
    let destination = safe_join(root, &format!("versions/{name}"))?;
    if destination.exists() {
        return Err("实例文件夹名已存在，请换一个名称".into());
    }
    crate::instance_guards::require_version_available(state, root, name)?;
    crate::test_points::at(&destination, "copy-publish");
    crate::file_inventory::sync_checkpoint(state)?;
    staging
        .publish(&destination)
        .map_err(|error| format!("无法提交复制实例文件夹：{error}"))?;
    Ok(CopiedVersionFolder { profile: output })
}
