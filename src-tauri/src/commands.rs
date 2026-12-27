use crate::{
    client_id::builtin_client_id, instance_profiles::active_folder_instances,
    state::{LauncherState, Shared},
};
use serde_json::{Value, json};
use std::sync::Arc;

#[tauri::command]
pub async fn bootstrap(state: Shared<'_>, request_id: Option<String>) -> Result<Value, String> {
    state
        .request_ledger
        .snapshot(request_id.as_deref(), &state.data_dir, async {
            bootstrap_inner(state.inner()).await
        })
        .await
}

pub(crate) async fn bootstrap_inner(state: &Arc<LauncherState>) -> Result<Value, String> {
    // Every version folder is an instance. One scan per configured folder
    // supplies both the instance records and the installed-version list. All
    // of it walks or deletes folders, so it runs on the blocking pool, never on
    // an async worker.
    let scan_state = state.clone();
    let (report, data) = tokio::task::spawn_blocking(move || {
        // Bootstrap runs on every reload. Disposable staging is swept once,
        // and only while no import, copy, restore or install owns the
        // operation lock.
        crate::pack_cleanup::cleanup_stale_pack_staging_at_startup(&scan_state);
        crate::instance_conversion::recover_pending_conversions(&scan_state);
        let report = crate::instance_scan::sync_version_instances_reporting(&scan_state);
        let data = scan_state.snapshot().and_then(|mut data| {
            if data.config.assistant.is_none() {
                // The first Settings draft needs the migrated profile and its normalized
                // mirror together. A failed migration can retry on the next status read.
                if let Err(error) = crate::assistant::profiles::list(&scan_state) {
                    eprintln!("[voxelight/assistant] profile migration deferred: {error}");
                }
                data = scan_state.snapshot()?;
            }
            data.config = data.config.with_folder_availability();
            Ok(data)
        });
        (report, data)
    })
    .await
    .map_err(|error| format!("扫描实例文件夹失败：{error}"))?;
    let installed_versions = match report {
        Ok(report) => report.active_versions,
        Err(error) => {
            // A broken profile must not stop the launcher from starting: the
            // error is logged and the stored instance records stay usable.
            eprintln!("[voxelight/instances] scan failed: {error}");
            let line = format!(
                "{} [error] 扫描实例文件夹失败：{error}\n",
                chrono::Utc::now().to_rfc3339()
            );
            let _ = crate::process_output::append_log(&state.data_dir.join("logs"), &line);
            Vec::new()
        }
    };
    let data = data?;
    // One list for the active game folder. Records from other folders stay in
    // state.json and reappear when the user switches back.
    let instances = if data.config.game_folders.iter().any(|folder| folder.active && !folder.available) {
        Vec::new()
    } else {
        active_folder_instances(&data)
    };
    Ok(json!({
        "config": data.config, "accounts": data.accounts,
        "instances": instances,
        "installedVersions": installed_versions,
        "capabilities": bootstrap_capabilities(builtin_client_id()),
        "storage":state.storage_status(),
    }))
}

fn bootstrap_capabilities(builtin: Option<&str>) -> Value {    let note = if builtin.is_some() {
        "离线账号用于离线游戏和支持离线角色的服务器"
    } else {
        "Microsoft 设备授权需先配置本项目合法的 Client ID；离线账号用于离线游戏和支持离线角色的服务器"
    };
    json!({
            "vanillaInstall": true, "vanillaLaunch": true, "offlineAccounts": true,
            "microsoftLogin": true, "authlibLogin": true, "modLoaders": true,
            "microsoftBuiltinClientId": builtin.is_some(),
            "launcherPrerelease": crate::updates::current_is_prerelease(),
            "bedrock": false,
            "notes": [note],
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod scoped_settings_save_tests;
