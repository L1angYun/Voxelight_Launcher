//! The entry of a resource in the download list.

use crate::{
    downloads::CANCELLED,
    errors::{AppError, AppResult},
    resource_request::{ResourceRequest, validate_resource_request},
    state::LauncherState,
};
use std::{future::Future, sync::Arc};

pub(crate) fn finish_resource_task(state: &LauncherState, task: &str, error: Option<&AppError>) {
    state.control.finish(task, error.map(|error| error.detail.as_deref().unwrap_or(&error.code)));
}

#[tauri::command]
pub async fn reserve_resource_task(
    state: tauri::State<'_, Arc<LauncherState>>,
    request: ResourceRequest,
    request_id: Option<String>,
) -> AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            validate_resource_request(&request)?;
            Ok(state.control.reserve_resource(request)?)
        })
        .await
}

pub(crate) async fn with_reserved_resource_task<T>(
    state: &LauncherState,
    id: &str,
    request: ResourceRequest,
    task: impl Future<Output = AppResult<T>>,
) -> AppResult<T> {
    state.control.claim_resource(id, request)?;
    let _operation = state.control.wait_for_turn(&state.operation, id).await?;
    if !state.control.activate(id) {
        return Err(CANCELLED.into());
    }
    let result = async {
        state.control.checkpoint().await?;
        task.await
    }.await;
    finish_resource_task(state, id, result.as_ref().err());
    result
}

/// Only task-owned lookups follow pause and cancellation. Include the whole body read.
pub(crate) async fn task_metadata<T, E: From<String>>(
    state: &LauncherState,
    request: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    state.control.checkpoint().await?;
    state.control.during_cancellable_io(request).await?
}
