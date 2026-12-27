//! The Downloads page: its commands, and starting a queued task again.

use crate::{
    downloads::{ClearUnfinishedResult, DownloadSnapshot, RetryRequest},
    errors::{AppResult, expected},
    minecraft, state::LauncherState,
};
use serde::Serialize;
use std::{path::Path, sync::Arc};
use tauri::{AppHandle, State};

/// The ids of the new tasks queued by retrying every failed one, and how many
/// failed tasks could not be queued (not retryable, or already retried).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RetryFailedResult {
    pub ids: Vec<String>,
    pub skipped: usize,
}

#[tauri::command]
pub async fn list_download_tasks(state: State<'_, Arc<LauncherState>>) -> AppResult<DownloadSnapshot> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        state.control.snapshot()
    }).await.map_err(|error| error.to_string().into())
}
#[tauri::command]
pub async fn set_download_paused(
    state: State<'_, Arc<LauncherState>>,
    task_id: String,
    paused: bool,
) -> AppResult<DownloadSnapshot> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        state.control.set_paused(&task_id, paused);
        state.control.snapshot()
    }).await.map_err(|error| error.to_string().into())
}
#[tauri::command]
pub async fn cancel_download_task(
    state: State<'_, Arc<LauncherState>>,
    task_id: String,
) -> AppResult<DownloadSnapshot> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        state.control.cancel(&task_id);
        state.control.snapshot()
    }).await.map_err(|error| error.to_string().into())
}
#[tauri::command]
pub async fn reserve_launch_task(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    request_id: Option<String>,
) -> AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            crate::storage::validate_id(&version_id)?;
            if let Some(id) = instance_id.as_deref() {
                crate::storage::validate_id(id)?;
            }
            let state = state.inner().clone();
            let task = tauri::async_runtime::spawn_blocking(move || {
                state.control.reserve_launch(&version_id, instance_id)
            });
            match task.await {
                Ok(result) => Ok(result?),
                Err(error) => Err(format!("启动任务预留失败：{error}").into()),
            }
        })
        .await
}

#[tauri::command]
pub async fn queue_install(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    request_id: Option<String>,
) -> Result<String, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            crate::storage::validate_id(&version_id)?;
            let id = state.control.enqueue_recorded(
                "install",
                &version_id,
                &format!("Minecraft {version_id}"),
                RetryRequest::Install { version_id: version_id.clone() },
            )?;
            spawn_install(app, state.inner().clone(), id.clone(), version_id);
            Ok(id)
        })
        .await
}
pub(crate) fn spawn_install(app: AppHandle, state: Arc<LauncherState>, id: String, version: String) {
    tauri::async_runtime::spawn(async move {
        let result = state.control.run_queued(&state.operation, &id, || minecraft::install(&state, &app, &version)).await;
        if let Some(Err(error)) = result {
            crate::launcher_log::log(&app, &state, "error", error);
        }
    });
}

/// Starts the runner for a retried task; the task is already queued.
pub(crate) fn spawn_retry(app: AppHandle, state: Arc<LauncherState>, id: String, request: RetryRequest) {
    match request {
        RetryRequest::Install { version_id } => spawn_install(app, state, id, version_id),
        RetryRequest::Loader { loader, game_version, loader_version } => {
            tauri::async_runtime::spawn(crate::loaders::run_queued_loader(app, state, id, loader, game_version, loader_version));
        }
        RetryRequest::ModrinthModpack { project_id, modpack_version_id, name, include_optional } => {
            tauri::async_runtime::spawn(crate::modpacks::run_queued_modpack(
                app,
                state,
                id,
                project_id,
                modpack_version_id,
                name,
                include_optional,
            ));
        }
        RetryRequest::CurseforgeModpack { project_id, file_id, name, include_optional } => {
            tauri::async_runtime::spawn(crate::modpacks::run_queued_curseforge_modpack(
                app,
                state,
                id,
                project_id,
                file_id,
                name,
                include_optional,
            ));
        }
        RetryRequest::Resource { request } => {
            tauri::async_runtime::spawn(crate::resources::run_queued_resource(app, state, id, request));
        }
    }
}
#[tauri::command]
pub async fn retry_download_task(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    task_id: String,
    request_id: Option<String>,
) -> AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            // Queued behind the operation lock like any other queued task; a request
            // for "latest" reuses the version the first attempt resolved.
            let (id, request) = state.control.queue_retry(&task_id).map_err(expected)?;
            spawn_retry(app, state.inner().clone(), id.clone(), request);
            Ok(id)
        })
        .await
}

pub(crate) fn clear_unfinished_downloads_for_state(
    state: &LauncherState,
    admit: impl FnOnce() -> bool,
) -> Result<ClearUnfinishedResult, String> {
    let game_root = state
        .snapshot()
        .ok()
        .and_then(|snapshot| crate::storage::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
    let stores = crate::part_store::startup_stores(&state.data_dir, game_root.as_deref());
    state.control.clear_history_if(&stores, false, None, admit)
}

/// Retries every failed task that can still run, in history order. The new
/// tasks wait for their turn exactly like single retries.
#[tauri::command]
pub async fn retry_failed_downloads(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    request_id: Option<String>,
) -> AppResult<RetryFailedResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let plan = state.control.queue_failed_retries().map_err(expected)?;
            let ids = plan.queued.iter().map(|(id, _)| id.clone()).collect();
            for (id, request) in plan.queued {
                spawn_retry(app.clone(), state.inner().clone(), id, request);
            }
            Ok(RetryFailedResult { ids, skipped: plan.skipped })
        })
        .await
}

/// Clears every finished history row (completed, failed and cancelled) and
/// the part files only they kept. Paused and interrupted rows stay. Refused
/// while a download is running or queued.
#[tauri::command]
pub async fn clear_download_history(
    expected_revision: u64,
    state: State<'_, Arc<LauncherState>>,
    request_id: Option<String>,
) -> AppResult<ClearUnfinishedResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let shared = state.inner().clone();
            tokio::task::spawn_blocking(move || {
                let game_root = shared
                    .snapshot()
                    .ok()
                    .and_then(|snapshot| crate::storage::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
                let stores = crate::part_store::startup_stores(&shared.data_dir, game_root.as_deref());
                shared.control.clear_history_if(&stores, true, Some(expected_revision), || true)
            })
            .await
            .map_err(|error| expected(error.to_string()))?
            .map_err(expected)
        })
        .await
}

/// Clears failed and cancelled history rows and the part files they kept.
/// Refused while a download is running or queued.
#[tauri::command]
pub async fn clear_unfinished_downloads(
    state: State<'_, Arc<LauncherState>>,
    request_id: Option<String>,
) -> AppResult<ClearUnfinishedResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let shared = state.inner().clone();
            tokio::task::spawn_blocking(move || {
                let game_root = shared
                    .snapshot()
                    .ok()
                    .and_then(|snapshot| crate::storage::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
                let stores = crate::part_store::startup_stores(&shared.data_dir, game_root.as_deref());
                shared.control.clear_unfinished(&stores)
            })
            .await
            .map_err(|error| expected(error.to_string()))?
            .map_err(expected)
        })
        .await
}
