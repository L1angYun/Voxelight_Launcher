//! Changing the loader or the game version of an instance, with a backup to go back to.

use crate::{
    disk_space::available_space,
    errors::{AppResult, instances::LOADER_BACKUP_FAILED_PREFIX},
    instance_backups::{InstanceBackup, discard_backup, loader_switch_backup, prune_loader_switch_backups},
    instance_guards::{instance, require_no_pending_restore},
    instance_profiles::resolve_instance_game_version,
    instance_records::{EffectiveLoader, effective_loader, replace_metadata},
    instances::InstanceLoaderChange,
    loader_switch::{owned_profile_key, set_loader_parent},
    models::{Instance, LoaderSwitchIntent},
    state::LauncherState,
    storage::{sha256_bytes, validate_id},
};
use serde_json::json;
use std::{path::Path, sync::Arc};
use tauri::State;

/// Whether a loader switch takes its backup. Only the window's confirmed
/// second choice skips it; the assistant and MCP never do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LoaderSwitchBackup {
    Required,
    SkippedByUser,
    StandaloneFabric(crate::standalone_fabric::Update),
}

impl LoaderSwitchBackup {
    /// The window's `skipBackup` flag: only an explicit `true` skips.
    pub(crate) fn from_window(skip_backup: Option<bool>) -> Self {
        if skip_backup == Some(true) {
            Self::SkippedByUser
        } else {
            Self::Required
        }
    }
}

pub(crate) fn normalize_target_loader(loader: &str) -> Result<String, String> {
    let normalized = loader.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "vanilla" | "fabric" | "quilt" | "forge" | "neoforge" | "optifine" => Ok(normalized),
        _ => Err("不支持的加载器；请选择原版、Fabric、Quilt、Forge、NeoForge 或 OptiFine".into()),
    }
}

/// The loader metadata write. Only record_loader_change calls it, after the
/// loader is installed and its pre-switch backup (if any) is on disk. Return
/// whether the installed version or the child's own profile changed.
pub(crate) fn apply_instance_loader_update(
    state: &LauncherState,
    instance_id: &str,
    new_version_id: &str,
    new_loader: &str,
    new_loader_version: &str,
    parents: &crate::loader_parents::LoaderParents,
) -> Result<(Instance, bool), String> {
    apply_instance_loader_update_using(
        state, instance_id, new_version_id, new_loader, new_loader_version, parents,
        || {},
    )
}

pub(crate) fn apply_instance_loader_update_using(
    state: &LauncherState,
    instance_id: &str,
    new_version_id: &str,
    new_loader: &str,
    new_loader_version: &str,
    parents: &crate::loader_parents::LoaderParents,
    before_commit: impl FnOnce(),
) -> Result<(Instance, bool), String> {
    validate_id(new_version_id)?;
    let normalized_loader = normalize_target_loader(new_loader)?;
    if normalized_loader != "vanilla" {
        validate_id(new_loader_version)?;
    }
    let current = instance(&state.snapshot()?, instance_id)?;
    let installs = |loader: &EffectiveLoader| loader.kind == normalized_loader && loader.build == new_loader_version;
    let switchable = current.is_version_folder() && normalized_loader != "vanilla";
    // The build the instance had before: a repair. Its own profile stays, apart from the loader's libraries in it.
    let repaired = switchable.then_some(parents.loader.as_ref()).flatten().filter(|loader| installs(loader));
    // The parent was replaced in place: the child follows it, and the build did change.
    let keep_child = repaired.is_some()
        || switchable && effective_loader(&current).is_some_and(|loader| !loader.embedded && installs(&loader));
    let refreshed = match repaired {
        Some(loader) if loader.embedded => {
            let root = crate::storage::configured_game_root(Path::new(&current.game_folder))?;
            crate::instance_profiles::refresh_loader_libraries(state, &root, &current, new_version_id, &normalized_loader)?
                .map(|profile| (root, profile))
        }
        _ => None,
    };
    if repaired.is_some() && refreshed.is_none()
        && current.loader == normalized_loader && current.loader_version == new_loader_version
    {
        return Ok((current, false));
    }
    let derived_from = if keep_child {
        current.derived_from.clone()
    } else {
        parents.after_switch(&current, new_version_id)
    };
    let effective_version_id = if current.is_version_folder() {
        current.version_id.as_str()
    } else {
        new_version_id
    };
    validate_id(effective_version_id)?;
    let changes = vec![
        ("versionId".into(), json!(effective_version_id)),
        ("loader".into(), json!(normalized_loader)),
        (
            "loaderVersion".into(),
            json!(if normalized_loader == "vanilla" { "" } else { new_loader_version }),
        ),
    ];
    let prepare = |path: &Path, original: &[u8], replacement: &[u8]| {
        let intent = LoaderSwitchIntent {
            profile: owned_profile_key(path),
            original: sha256_bytes(original),
            replacement: sha256_bytes(replacement),
            loader: normalized_loader.clone(),
            loader_version: if normalized_loader == "vanilla" { String::new() } else { new_loader_version.into() },
            derived_from: derived_from.clone(),
        };
        state.update(|data| {
            data.pending_loader_switches.insert(instance_id.into(), intent);
            Ok(())
        })
    };
    let commit = |profile: Option<(&Path, &[u8])>| {
        before_commit();
        state.update(|data| {
            data.pending_loader_switches.remove(instance_id);
            if let Some((path, bytes)) = profile {
                data.owned_profiles.insert(owned_profile_key(path), sha256_bytes(bytes));
            }
            let index = data
                .instances
                .iter()
                .position(|i| i.id == instance_id)
                .ok_or("实例不存在")?;
            replace_metadata(&mut data.instances[index], &changes)?;
            set_loader_parent(data, index, derived_from.clone());
            let updated = data.instances[index].clone();
            let changed = if current.is_version_folder() {
                repaired.is_none()
            } else {
                installed_loader(&updated) != installed_loader(&current)
            };
            Ok((updated, changed))
        })
    };
    let result = if let Some(update) = &parents.standalone {
        update.replace(
            state, &current, new_version_id, new_loader_version, prepare,
            |path, bytes| commit(Some((path, bytes))),
        )
    } else if let Some((root, profile)) = &refreshed {
        crate::instance_profiles::replace_version_folder_profile(
            root, &current.version_id, profile, prepare, |path, bytes| commit(Some((path, bytes))),
        )
    } else if current.is_version_folder() && !keep_child {
        crate::instance_profiles::rewrite_version_folder_profile_with(
            state, &current, new_version_id, &normalized_loader, prepare,
            |path, bytes| commit(Some((path, bytes))),
        )
    } else {
        return commit(None);
    };
    if result.as_ref().is_err_and(|error| !error.starts_with(crate::errors::LOADER_ROLLBACK_FAILED_PREFIX)) {
        let _ = state.update(|data| {
            data.pending_loader_switches.remove(instance_id);
            Ok(())
        });
    }
    result
}

/// Files are kept during a loader switch, but worlds opened with a different
/// loader can permanently lose modded blocks, items, entities and inventories.
/// Reinstalling the loader and version the instance already uses changes
/// neither, so it needs no backup. An empty or "latest" version may resolve to
/// another build, so it counts as a change; when it resolves to the build the
/// instance already has, record_loader_change removes that backup again.
pub(crate) fn loader_switch_needs_backup(
    current: &Instance,
    target_loader: &str,
    target_version: &str,
) -> bool {
    let (_, current_loader, current_version) = installed_loader(current);
    let target_loader = target_loader.trim().to_ascii_lowercase();
    if target_loader == "vanilla" {
        return current_loader != target_loader;
    }
    let target_version = target_version.trim();
    if target_version.is_empty() || target_version == "latest" {
        return true;
    }
    if current.is_version_folder() {
        return !effective_loader(current).is_some_and(|loader| loader.kind == target_loader && loader.build == target_version);
    }
    current_loader != target_loader || target_version != current_version
}

/// A cancelled backup is the user's Cancel, not a backup failure; every other
/// error keeps its reason behind the prefix that errors.rs turns into a code.
pub(crate) fn loader_backup_error(error: String) -> String {
    if error == crate::downloads::CANCELLED {
        error
    } else {
        format!("{LOADER_BACKUP_FAILED_PREFIX}{error}")
    }
}

/// The backup taken before a loader switch, before anything is downloaded or
/// installed: a refusal costs nothing, and the reason reaches the user.
pub(crate) async fn backup_before_loader_change(
    state: &Arc<LauncherState>,
    value: &Instance,
) -> Result<InstanceBackup, String> {
    let state = state.clone();
    let value = value.clone();
    tokio::task::spawn_blocking(move || loader_switch_backup(&state, &value, &available_space))
        .await
        .map_err(|e| format!("备份任务异常：{e}"))
        .and_then(|result| result)
        .map_err(loader_backup_error)
}

/// The loader install a registration names, as a switch compares it: the
/// version id, the loader (empty is vanilla) and, for a loader, its version.
pub(crate) fn installed_loader(value: &Instance) -> (&str, String, &str) {
    let loader = match value.loader.trim().to_ascii_lowercase() {
        loader if loader.is_empty() => "vanilla".to_owned(),
        loader => loader,
    };
    let version = if loader == "vanilla" { "" } else { value.loader_version.trim() };
    (value.version_id.trim(), loader, version)
}

/// The only writer for a loader change. `installed` is the outcome of the
/// install (version id, loader, loader version). Only a switch that changed
/// the loader install keeps its backup, and only then are older pre-switch
/// backups pruned, never the one it took. A failed rollback keeps the backup
/// because the profile may no longer match the registration.
pub(crate) async fn record_loader_change(
    state: &Arc<LauncherState>,
    current: &Instance,
    backup: Option<InstanceBackup>,
    parents: &crate::loader_parents::LoaderParents,
    installed: Result<(String, String, String), String>,
) -> Result<InstanceLoaderChange, String> {
    let result = installed.and_then(|(new_version_id, new_loader, new_loader_version)| {
        apply_instance_loader_update(
            state,
            &current.id,
            &new_version_id,
            &new_loader,
            &new_loader_version,
            parents,
        )
    });
    let changed = matches!(&result, Ok((_, true)));
    let mut backup_id = None;
    if let Some(backup) = backup {
        if let Err(error) = &result {
            if error.starts_with(crate::errors::LOADER_ROLLBACK_FAILED_PREFIX) {
                return Err(format!("{error}{}{}", crate::errors::LOADER_ROLLBACK_BACKUP_SEPARATOR, backup.path));
            }
        }
        if changed {
            backup_id = Some(backup.id.clone());
        }
        let state = state.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if changed {
                prune_loader_switch_backups(&state, &backup.instance_id, &backup.id).map(|_| ())
            } else if backup.reused {
                Ok(())
            } else {
                discard_backup(&state, &backup)
            }
        })
        .await;
    }
    Ok(InstanceLoaderChange {
        instance: result?.0,
        backup_id,
    })
}

/// Every loader switch, from the window, the assistant or an OptiFine import:
/// the backup first, then `install`, then the record. `install` is a future,
/// so nothing in it runs until the backup is on disk; a refused or cancelled
/// backup returns before it starts, with nothing downloaded or run. `install`
/// yields the new version id, loader and loader version.
pub(crate) async fn run_loader_switch(
    state: &Arc<LauncherState>,
    current: &Instance,
    backup: LoaderSwitchBackup,
    target_loader: &str,
    target_version: &str,
    install: impl std::future::Future<Output = Result<(String, String, String), String>>,
) -> Result<InstanceLoaderChange, String> {
    let snapshot = if matches!(backup, LoaderSwitchBackup::StandaloneFabric(_))
        || (backup == LoaderSwitchBackup::Required && loader_switch_needs_backup(current, target_loader, target_version))
    {
        Some(backup_before_loader_change(state, current).await?)
    } else {
        None
    };
    // What versions/ holds before the install, to tell a loader folder this
    // switch creates from one that was already there.
    let mut parents = crate::loader_parents::LoaderParents::before_active_install(state);
    if let LoaderSwitchBackup::StandaloneFabric(update) = backup {
        parents.standalone = Some(update);
    } else {
        parents.loader = current.is_version_folder().then(|| effective_loader(current)).flatten();
    }
    record_loader_change(state, current, snapshot, &parents, install.await).await
}

/// What a loader switch was asked to do, checked before anything starts.
pub(crate) struct LoaderSwitchPlan {
    standalone: Option<crate::standalone_fabric::Update>,
    current: Instance,
    pub(crate) target_loader: String,
    pub(crate) game_version: String,
    pub(crate) requested_version: String,
}

/// Every refusal a loader switch can give before its task starts. OptiFine is
/// refused here for the window and the assistant alike: it is never
/// downloaded, only imported from a JAR the user picked.
pub(crate) fn plan_loader_switch(
    state: &LauncherState,
    instance_id: &str,
    loader: &str,
    loader_version: Option<String>,
) -> AppResult<LoaderSwitchPlan> {
    let target_loader = normalize_target_loader(loader)?;
    crate::optifine::refuse_online_optifine(&target_loader)?;
    require_no_pending_restore(state, instance_id)?;
    let current = instance(&state.snapshot()?, instance_id)?;
    crate::instance_profiles::require_isolated_instance(&current)?;
    crate::instance_guards::require_target_stopped(state, &current.version_id, Some(instance_id))?;
    let root = crate::instance_guards::require_install_root_stopped(state, &state.snapshot()?.config)?;
    let game_version = resolve_instance_game_version(state, &current)?;
    let requested_version = loader_version.unwrap_or_default().trim().to_owned();
    crate::loader_versions::refuse_unsupported_build(&target_loader, &game_version, &requested_version)?;
    let standalone = match crate::instance_profiles::require_switchable_instance(state, &current, &game_version) {
        Ok(()) => None,
        Err(reason) if reason == crate::errors::INSTANCE_LOADER_SWITCH_SHARED && target_loader == "fabric" => {
            Some(crate::standalone_fabric::Update::inspect(state, &current, &game_version)?)
        }
        Err(reason) => return Err(crate::errors::expected(reason)),
    };
    if target_loader != "vanilla" && !requested_version.is_empty() && requested_version != "latest" {
        validate_id(&requested_version)?;
        crate::loader_profiles::check_loader_destination(&root, &target_loader, &game_version, &requested_version)?;
    }
    Ok(LoaderSwitchPlan {
        standalone,
        current,
        target_loader,
        game_version,
        requested_version,
    })
}

/// One loader switch from the window or the assistant, run as a loader task.
pub(crate) async fn switch_instance_loader(
    app: &tauri::AppHandle,
    state: &Arc<LauncherState>,
    plan: LoaderSwitchPlan,
    backup: LoaderSwitchBackup,
) -> Result<InstanceLoaderChange, String> {
    let LoaderSwitchPlan {
        standalone,
        current,
        target_loader,
        game_version,
        requested_version,
    } = plan;
    let backup = standalone.map(LoaderSwitchBackup::StandaloneFabric).unwrap_or(backup);
    let task = state.control.begin_with_display(
        "loader",
        &game_version,
        &format!("更换实例加载器 {}", current.name),
        &current.name,
    )?;
    let install = async {
        if target_loader == "vanilla" {
            crate::minecraft::install(state, app, &game_version)
                .await
                .map(|_| (game_version.clone(), "vanilla".to_owned(), String::new()))
        } else {
            crate::loaders::install_loader_inner(
                state,
                app,
                &target_loader,
                &game_version,
                &requested_version,
            )
            .await
            .map(|installed| (installed.version_id, installed.loader, installed.loader_version))
        }
    };
    let result = run_loader_switch(
        state,
        &current,
        backup,
        &target_loader,
        &requested_version,
        install,
    )
    .await;
    state
        .control
        .finish(&task, result.as_ref().err().map(String::as_str));
    result
}

/// `skip_backup` is the window's second, explicit choice after a backup was
/// refused: the switch then goes ahead without one.
#[tauri::command]
pub async fn change_instance_loader(
    app: tauri::AppHandle,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    loader: String,
    loader_version: Option<String>,
    skip_backup: Option<bool>,
    request_id: Option<String>,
) -> AppResult<InstanceLoaderChange> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _operation = state
                .operation
                .try_lock()
                .map_err(|_| crate::errors::expected("已有安装或启动准备任务运行"))?;
            let plan = plan_loader_switch(&state, &instance_id, &loader, loader_version)?;
            let mandatory = plan.standalone.is_some();
            let backup = LoaderSwitchBackup::from_window(skip_backup);
            switch_instance_loader(&app, state.inner(), plan, backup)
                .await
                .map_err(|reason| {
                    if mandatory && reason.starts_with(LOADER_BACKUP_FAILED_PREFIX) {
                        crate::errors::expected(reason).with_param("backupRequired", true)
                    } else {
                        crate::errors::expected(reason)
                    }
                })
        })
        .await
}
