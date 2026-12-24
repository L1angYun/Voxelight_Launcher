//! What the window asks about loaders.

use crate::{
    loader_installer::log_loader_error, loader_profiles::check_loader_destination,
    loader_versions::{LoaderVersion, loader_versions, refuse_unsupported_build},
    loaders::{LoaderInstallResult, install_loader_recorded, loader_retry},
    minecraft,
    optifine::{OptifineJarInfo, install_optifine_from_jar, optifine_version_mismatch, parse_optifine_installer_jar, refuse_online_optifine},
    path_grants::{PathGrants, PathUse},
    state::LauncherState,
};
use std::{path::Path, sync::Arc};
use tauri::{AppHandle, State};

#[tauri::command]
pub async fn list_loader_versions(
    state: State<'_, Arc<LauncherState>>,
    loader: String,
    game_version: String,
    request_id: Option<String>,
) -> Result<Vec<LoaderVersion>, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let mut versions = loader_versions(&state, &loader, &game_version, None).await?;
            versions.truncate(200);
            Ok(versions)
        })
        .await
}

/// The Minecraft version of an OptiFine import is the one its JAR names. An
/// existing instance must already be on that version, whatever the window
/// sent; a new version only has to match the version the user picked, if any.
pub(crate) fn check_optifine_target(
    state: &LauncherState,
    current: Option<&crate::models::Instance>,
    info: &OptifineJarInfo,
    expected_game_version: Option<&str>,
) -> Result<(), String> {
    let target = match current {
        Some(current) => crate::instance_profiles::resolve_instance_game_version(state, current)?,
        None => match expected_game_version.map(str::trim).filter(|value| !value.is_empty()) {
            Some(version) => version.to_owned(),
            None => info.mc_version.clone(),
        },
    };
    if target != info.mc_version {
        return Err(optifine_version_mismatch(&info.mc_version, &target));
    }
    // Importing into an instance switches its loader: refused before the task
    // starts when the instance's profile is shared, like any other switch.
    if let Some(current) = current {
        crate::instance_profiles::require_switchable_instance(state, current, &target)?;
    }
    let root = crate::storage::configured_game_root(Path::new(&state.snapshot()?.config.game_directory))?;
    check_loader_destination(&root, "optifine", &target, &info.edition)
}

/// `skip_backup` is the window's second, explicit choice after the backup
/// before switching an instance to OptiFine was refused.
#[tauri::command]
pub async fn install_optifine_installer(
    app: AppHandle,
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    path: String,
    expected_game_version: Option<String>,
    instance_id: Option<String>,
    skip_backup: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<LoaderInstallResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let source = grants.consume(PathUse::OptifineInstaller, &path, &window)?;
            let _guard = state
                .operation
                .try_lock()
                .map_err(|_| crate::errors::expected("已有安装或启动准备任务运行"))?;
            let mut current_instance = None;
            if let Some(ref id) = instance_id {
                crate::instance_guards::require_no_pending_restore(&state, id)?;
                let current = crate::instance_guards::instance(&state.snapshot()?, id)
                    .map_err(crate::errors::expected)?;
                crate::instance_guards::require_target_stopped(&state, &current.version_id, Some(id))?;
                current_instance = Some(current);
            }
            let root = crate::instance_guards::require_install_root_stopped(&state, &state.snapshot()?.config)
                .map_err(crate::errors::expected)?;
            let info = parse_optifine_installer_jar(&source).map_err(crate::errors::expected)?;
            check_optifine_target(
                &state,
                current_instance.as_ref(),
                &info,
                expected_game_version.as_deref(),
            )
            .map_err(crate::errors::expected)?;
            let task = state
                .control
                .begin_with_display(
                    "loader",
                    &info.mc_version,
                    &format!("安装 OptiFine {}", info.edition),
                    &format!("OptiFine {}", info.edition),
                )
                .map_err(crate::errors::expected)?;
            let result = async {
                let install = async {
                    let (_, base) = minecraft::install(&state, &app, &info.mc_version).await?;
                    install_optifine_from_jar(&state, &app, &source, &info, &root, &base).await
                };
                let Some(current) = current_instance.as_ref() else {
                    return install.await.map(|version_id| LoaderInstallResult {
                        version_id,
                        loader: "optifine".into(),
                        loader_version: info.edition.clone(),
                        backup_id: None,
                    });
                };
                // Switching an instance takes its backup before the install starts,
                // so a refused backup costs nothing.
                let change = crate::instance_loader::run_loader_switch(
                    state.inner(),
                    current,
                    crate::instance_loader::LoaderSwitchBackup::from_window(skip_backup),
                    "optifine",
                    &info.edition,
                    async { install.await.map(|id| (id, "optifine".to_owned(), info.edition.clone())) },
                )
                .await?;
                if let Some(backup_id) = &change.backup_id {
                    crate::launcher_log::log(
                        &app,
                        &state,
                        "info",
                        format!("已为实例 {} 创建加载器切换前备份 {backup_id}", change.instance.id),
                    );
                }
                Ok::<_, String>(LoaderInstallResult {
                    version_id: change.instance.version_id,
                    loader: "optifine".into(),
                    loader_version: info.edition.clone(),
                    backup_id: change.backup_id,
                })
            }
            .await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            if let Err(error) = &result {
                // A refused backup gives the choice back, so the window can offer to
                // switch without a backup without asking for the file again.
                if error.starts_with(crate::errors::instances::LOADER_BACKUP_FAILED_PREFIX) {
                    grants.restore(PathUse::OptifineInstaller, source.clone(), &window);
                }
                log_loader_error(&app, &state, error);
            }
            result.map_err(crate::errors::expected)
        })
        .await
}

#[tauri::command]
pub async fn install_loader(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    loader: String,
    game_version: String,
    loader_version: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<LoaderInstallResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            refuse_online_optifine(&loader).map_err(crate::errors::expected)?;
            refuse_unsupported_build(&loader, &game_version, &loader_version).map_err(crate::errors::expected)?;
            let _guard = state
                .operation
                .try_lock()
                .map_err(|_| "已有安装或启动准备任务运行")?;
            let task = state.control.begin_recorded(
                "loader",
                &game_version,
                &format!("安装 {loader}"),
                None,
                loader_retry(&loader, &game_version, &loader_version),
            )?;
            let result = install_loader_recorded(&state, &app, &task, &loader, &game_version, &loader_version).await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            if let Err(error) = &result {
                log_loader_error(&app, &state, error);
            }
            result.map_err(crate::errors::expected)
        })
        .await
}
