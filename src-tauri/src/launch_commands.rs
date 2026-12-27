//! Installing a version and starting a game.

use crate::{
    errors::{AppResult, expected},
    minecraft,
    models::{InstallResult, InstalledVersion, JavaRuntime, LaunchResult},
    state::{LauncherState, Shared},
};
use serde_json::Value;
use std::sync::Arc;
use tauri::AppHandle;

#[tauri::command]
pub async fn list_versions(state: Shared<'_>, request_id: Option<String>) -> Result<Value, String> {
    state
        .request_ledger
        .snapshot(request_id.as_deref(), &state.data_dir, async {
            minecraft::list_versions(&state).await
        })
        .await
}

#[tauri::command]
pub async fn scan_versions(state: Shared<'_>, request_id: Option<String>) -> Result<Vec<InstalledVersion>, String> {
    scan_reply(&state.request_ledger, &state.data_dir, request_id.as_deref(), async {
        let scan_state = state.inner().clone();
        let report = tokio::task::spawn_blocking(move || {
            crate::instance_scan::sync_version_instances_reporting(&scan_state)
        })
        .await
        .map_err(|error| format!("扫描实例文件夹失败：{error}"))??;
        Ok(report.active_versions)
    }).await
}

pub(crate) async fn scan_reply(
    ledger: &crate::request_ledger::RequestLedger, directory: &std::path::Path, id: Option<&str>,
    run: impl std::future::Future<Output = Result<Vec<InstalledVersion>, String>>,
) -> Result<Vec<InstalledVersion>, String> {
    // The wire format omits loader details used only during the native scan.
    ledger.snapshot(id, directory, run).await
}

#[tauri::command]
pub async fn detect_java(state: Shared<'_>) -> Result<Vec<JavaRuntime>, String> {
    Ok(crate::java_runtimes::detect_java(&state.snapshot()?.config, &state.data_dir).await)
}

#[cfg(test)]
pub(crate) fn installed_loader(config: &crate::models::Config, version_id: &str) -> (String, String) {
    let Ok(root) = crate::storage::configured_game_root(std::path::Path::new(&config.game_directory)) else {
        return ("vanilla".into(), String::new());
    };
    crate::version_context::loader_context(&root, version_id)
}

pub(crate) async fn install_version_for_state(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    version_id: String,
) -> Result<InstallResult, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    install_version_for_state_locked(app, state, version_id).await
}

pub(crate) async fn install_version_for_state_locked(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    version_id: String,
) -> Result<InstallResult, String> {
    let task = state.control.begin_recorded(
        "install",
        &version_id,
        &format!("Minecraft {version_id}"),
        None,
        crate::downloads::RetryRequest::Install { version_id: version_id.clone() },
    )?;
    let result = minecraft::install(state, app, &version_id).await;
    state
        .control
        .finish(&task, result.as_ref().err().map(String::as_str));
    match result {
        Ok((result, _)) => Ok(result),
        Err(error) => {
            crate::launcher_log::log(app, state, "error", &error);
            Err(error)
        }
    }
}

pub(crate) async fn launch_instance_for_state(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    instance_id: &str,
    server_address: Option<String>,
) -> Result<LaunchResult, String> {
    let snapshot = state.snapshot()?;
    let instance = snapshot
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .cloned()
        .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
    let account = snapshot
        .accounts
        .iter()
        .find(|item| item.is_selected)
        .or_else(|| snapshot.accounts.first())
        .cloned()
        .ok_or_else(|| "请先在角色页面添加并选择一个玩家账号".to_owned())?;
    let task_id = state
        .control
        .reserve_launch(&instance.version_id, Some(instance.id.clone()))?;
    match crate::game_launch::launch(
        state.clone(),
        app.clone(),
        task_id.clone(),
        instance.version_id,
        Some(instance.id),
        Some(account.id),
        server_address,
        None,
        None,
        false,
    )
    .await
    {
        Ok(result) => Ok(result),
        Err(error) => {
            state.control.cancel(&task_id);
            crate::launcher_log::log(app, state, "error", &error);
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn install_version(
    app: AppHandle,
    state: Shared<'_>,
    version_id: String,
    request_id: Option<String>,
) -> AppResult<InstallResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            install_version_for_state(&app, &state, version_id)
                .await
                .map_err(expected)
        })
        .await
}

#[tauri::command]
pub async fn launch_game(
    app: AppHandle,
    state: Shared<'_>,
    task_id: String,
    version_id: String,
    instance_id: Option<String>,
    account_id: Option<String>,
    server_address: Option<String>,
    world_folder: Option<String>,
    world_snapshot: Option<String>,
    graphics_retry: Option<bool>,
    request_id: Option<String>,
) -> AppResult<LaunchResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let state = state.inner().clone();
            match crate::game_launch::launch(
                state.clone(),
                app.clone(),
                task_id,
                version_id,
                instance_id,
                account_id,
                server_address,
                world_folder,
                world_snapshot,
                graphics_retry.unwrap_or(false),
            )
            .await
            {
                Ok(result) => Ok(result),
                Err(error) => {
                    crate::launcher_log::log(&app, &state, "error", &error);
                    Err(expected(error))
                }
            }
        })
        .await
}
