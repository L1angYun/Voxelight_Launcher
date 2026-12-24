//! Finding and installing newer files, and going back to the old ones.

use crate::{
    downloads::CANCELLED,
    errors::{AppError, AppResult, expected},
    instance_guards::target_running,
    resource_catalog::{ResourceInstall, local_resource_without_metadata, resource_target},
    resource_deletion::require_resource_stopped, resource_request::ResourceKind, state::LauncherState,
    version_context::resource_directory,
};
use serde::Serialize;
use std::{fs, path::{Path, PathBuf}, sync::Arc};

pub(crate) fn history_target(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
) -> Result<PathBuf, String> {
    resource_directory(&state.snapshot()?, version_id, instance_id, kind)
}

/// The update rows of one resource folder, from Modrinth and CurseForge.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUpdateCheck {
    pub updates: Vec<crate::resource_transactions::ResourceUpdate>,
    /// No CurseForge key is configured, so CurseForge files were not checked.
    pub curseforge_skipped: bool,
    /// Some CurseForge projects exhausted the file page limit.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub curseforge_incomplete: bool,
    /// CurseForge could not be checked. Any Modrinth rows are still available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_error: Option<String>,
    /// Modrinth could not be checked in full; CurseForge checked every file
    /// Modrinth did not identify.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modrinth_error: Option<String>,
}

/// A CurseForge failure keeps the Modrinth rows (reported beside them); a
/// cancel still ends the whole check.
pub(crate) fn curseforge_part(
    result: Result<(Vec<crate::resource_transactions::ResourceUpdate>, bool, bool), String>,
) -> AppResult<(Vec<crate::resource_transactions::ResourceUpdate>, bool, bool, Option<String>)> {
    match result {
        Ok((rows, skipped, incomplete)) => Ok((rows, skipped, incomplete, None)),
        Err(error) if error == CANCELLED => Err(expected(error)),
        Err(error) => Ok((Vec::new(), false, false, Some(error))),
    }
}

/// Counts the resource files the update check scans, including disabled ones.
pub(crate) fn count_resource_files(directory: &Path, kind: ResourceKind) -> usize {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| matches!(local_resource_without_metadata(entry.path(), kind), Ok(Some(_))))
        .count()
}

pub(crate) enum CheckOwner<'a> {
    Library,
    Assistant(Option<&'a crate::downloads::TurnReservations>),
}

pub(crate) fn check_target(version: &str, instance: Option<&str>) -> String {
    match instance {
        Some(id) => format!("instance:{id}"),
        None => format!("version:{version}"),
    }
}

#[tauri::command]
pub fn cancel_resource_checks(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) {
    state.control.cancel_resource_checks(&check_target(&version_id, instance_id.as_deref()));
}

#[tauri::command]
pub async fn check_resource_updates(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    request_id: Option<String>,
) -> AppResult<ResourceUpdateCheck> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            check_resource_updates_for_state(&state, version_id, instance_id, resource_type, CheckOwner::Library)
                .await
                .map(|(check, _)| check)
        })
        .await
}

/// The Library update check and Lumen's read-only tool share this path: the
/// same task registration, cancellation, Modrinth and CurseForge checks.
pub(crate) async fn check_resource_updates_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    owner: CheckOwner<'_>,
) -> AppResult<(ResourceUpdateCheck, usize)> {
    let kind = ResourceKind::parse(&resource_type)?;
    // Register all three kinds before they queue behind the same operation lock.
    let target = match owner {
        CheckOwner::Library => check_target(&version_id, instance_id.as_deref()),
        CheckOwner::Assistant(_) => "lumen".into(),
    };
    let task = state.control.enqueue("resource-check", &target, "检查资源更新")?;
    if let CheckOwner::Assistant(Some(turn)) = owner {
        turn.track(&state.control, &task, None);
    }
    let _operation = state.control.wait_for_turn(&state.operation, &task).await.map_err(expected)?;
    if !state.control.activate(&task) {
        state.control.cancel(&task);
        return Err(expected(CANCELLED));
    }
    let result: AppResult<(ResourceUpdateCheck, usize)> = state.control.during_cancellable_io(async {
        let target = resource_target(state, &version_id, instance_id.as_deref(), kind)?;
        let checked_files = count_resource_files(&target.directory, kind);
        let (mut updates, identified, modrinth_error) = crate::resource_transactions::updates(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
        )
        .await
        .map_err(expected)?;
        // Modrinth wins: a file it identified never gets a CurseForge row.
        let curseforge = crate::curseforge_updates::curseforge_updates(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
            &resource_type,
            &identified,
        )
        .await;
        // A cancel is never reported as a finished check, whatever CurseForge answered.
        state.control.checkpoint().await.map_err(expected)?;
        let (curseforge, curseforge_skipped, curseforge_incomplete, curseforge_error) = curseforge_part(curseforge)?;
        updates.extend(curseforge);
        Ok((ResourceUpdateCheck { updates, curseforge_skipped, curseforge_incomplete, curseforge_error, modrinth_error }, checked_files))
    }).await.unwrap_or_else(|error| Err(expected(error)));
    state.control.finish(&task, result.as_ref().err().map(|error| error.code.as_str()));
    result
}

#[tauri::command]
pub async fn update_resource(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
    new_version_id: String,
    source: Option<String>,
    new_file_id: Option<u64>,
    request_id: Option<String>,
) -> AppResult<ResourceInstall> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            update_resource_for_state(
                state.inner(),
                version_id,
                instance_id,
                resource_type,
                file_name,
                new_version_id,
                source,
                new_file_id,
            )
            .await
        })
        .await
}

/// The Library update command and Lumen's Controlled write tool share this
/// path, including the stopped-instance check, task registration and history.
pub(crate) async fn update_resource_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
    new_version_id: String,
    source: Option<String>,
    new_file_id: Option<u64>,
) -> AppResult<ResourceInstall> {
    let kind = ResourceKind::parse(&resource_type)?;
    let _operation = state.operation.lock().await;
    require_resource_stopped(state, &version_id, instance_id.as_deref())?;
    let task = state
        .control
        .begin("resource-update", &file_name, "更新资源及必需前置")?;
    let result: AppResult<ResourceInstall> = async {
        let target = resource_target(state, &version_id, instance_id.as_deref(), kind)?;
        match source.as_deref() {
            None | Some("modrinth") => {}
            Some("curseforge") => {
                let new_file_id = new_file_id.ok_or_else(|| expected("CurseForge 文件标识无效"))?;
                return crate::curseforge_updates::update_one(
                    state,
                    &target.directory,
                    &target.minecraft,
                    target.loader.as_deref(),
                    target.detected_loader.as_deref(),
                    kind,
                    &resource_type,
                    &file_name,
                    new_file_id,
                )
                .await;
            }
            Some(_) => return Err(expected("资源来源无效")),
        }
        crate::resource_transactions::update_one(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
            &file_name,
            &new_version_id,
        )
        .await
        .map_err(expected)
    }
    .await;
    state.control.finish(
        &task,
        result
            .as_ref()
            .err()
            .map(|error| error.detail.as_deref().unwrap_or(&error.code)),
    );
    result
}

#[tauri::command]
pub async fn list_resource_update_history(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
) -> Result<Vec<crate::resource_transactions::ResourceHistory>, String> {
    let kind = ResourceKind::parse(&resource_type)?;
    let _operation = state.operation.lock().await;
    let directory = history_target(&state, &version_id, instance_id.as_deref(), kind)?;
    crate::resource_transactions::history(&directory)
}

#[tauri::command]
pub async fn rollback_resource_update(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    update_id: String,
    request_id: Option<String>,
) -> AppResult<crate::resource_transactions::RollbackResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            require_resource_stopped(&state, &version_id, instance_id.as_deref())?;
            let directory = history_target(&state, &version_id, instance_id.as_deref(), kind)?;
            crate::resource_transactions::rollback(&directory, &update_id).map_err(expected)
        })
        .await
}

/// Gives the space of finished updates back. Interrupted ones stay, since they may still need recovering.
#[tauri::command]
pub async fn clear_resource_update_history(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    request_id: Option<String>,
) -> AppResult<crate::resource_history::ClearedHistory> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            // An unfinished restore checks the folder against its record, history included.
            require_resource_stopped(&state, &version_id, instance_id.as_deref())?;
            let directory = history_target(&state, &version_id, instance_id.as_deref(), kind)?;
            tokio::task::spawn_blocking(move || crate::resource_history::clear(&directory))
                .await
                .map_err(|error| expected(error.to_string()))?
                .map_err(expected)
        })
        .await
}

pub(crate) fn recover_resource_update_inner(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
    update_id: &str,
    running: &[crate::running_games::RunningGame],
) -> AppResult<crate::resource_transactions::RollbackResult> {
    let data = state.snapshot()?;
    let directory = resource_directory(&data, version_id, instance_id, kind)?;
    if target_running(&data, version_id, instance_id, running) {
        return Err(AppError::new(crate::errors::RESOURCE_RECOVERY_RUNNING)
            .with_detail("此目标的游戏仍在运行，请先退出游戏再恢复资源。"));
    }
    if let Some(instance) = crate::instance_paths::target_instance(&data, version_id, instance_id)? {
        crate::instance_guards::require_no_pending_restore(state, &instance.id)?;
    } else {
        crate::instance_guards::require_version_available(state, Path::new(&data.config.game_directory), version_id)?;
    }
    crate::resource_transactions::recover_one(&directory, update_id)
}

#[tauri::command]
pub async fn recover_resource_update(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    update_id: String,
    request_id: Option<String>,
) -> AppResult<crate::resource_transactions::RollbackResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            let running = state.games.snapshot()?;
            recover_resource_update_inner(
                &state,
                &version_id,
                instance_id.as_deref(),
                kind,
                &update_id,
                &running,
            )
        })
        .await
}
