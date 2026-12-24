//! Writing an instance to a ZIP file.

use crate::{
    file_inventory::collect_instance_files_controlled,
    instance_backups::{BackupManifest, write_archive_controlled},
    instance_guards::{instance, require_no_pending_restore_for, stopped_instance_directory},
    path_grants::{PathGrants, PathUse},
    state::LauncherState, storage::checked_absolute,
};
use std::{path::Path, sync::Arc};
use tauri::State;

#[tauri::command]
pub async fn export_instance_zip(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    output_path: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let output_path = crate::storage::display_profile_path(&grants.consume(PathUse::InstanceArchive, &output_path, &window)?);
            let _operation = state.operation.lock().await;
            let label = instance(&state.snapshot()?, &instance_id)?.name;
            let task = state
                .control
                .begin_with_display("backup", &instance_id, "导出个人实例备份", &label)?;
            let arc = state.inner().clone();
            let result =
                tokio::task::spawn_blocking(move || export_zip_inner(&arc, &instance_id, &output_path))
                    .await
                    .unwrap_or_else(|e| Err(format!("导出任务异常：{e}")));
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result.map_err(crate::errors::expected)
        })
        .await
}

pub(crate) fn export_zip_inner(
    state: &LauncherState,
    instance_id: &str,
    output_path: &str,
) -> Result<String, String> {
    let value = instance(&state.snapshot()?, instance_id)?;
    require_no_pending_restore_for(state, &value)?;
    crate::instance_profiles::require_isolated_instance(&value)?;
    let source = stopped_instance_directory(state, &value)?;
    let output = checked_absolute(&crate::storage::to_process_path(Path::new(output_path))?)?;
    if output
        .extension()
        .and_then(|s| s.to_str())
        .is_none_or(|s| !s.eq_ignore_ascii_case("zip"))
    {
        return Err("个人备份导出路径必须以 .zip 结尾".into());
    }
    if crate::storage::directory_tail(&output, &source).is_some() {
        return Err("备份文件不能写入正在备份的实例目录".into());
    }
    let files = collect_instance_files_controlled(&source, Some(state))?;
    let dependencies = crate::instance_dependencies::export_dependencies(state, &value)?;
    let manifest = BackupManifest {
        format_version: 1,
        instance: value,
        created_at: chrono::Utc::now().to_rfc3339(),
        files: files.clone(),
        dependencies,
        loader_switch: false,
    };
    write_archive_controlled(
        &source,
        &output,
        &files,
        "launcher-backup.json",
        &serde_json::to_vec(&manifest).map_err(|e| e.to_string())?,
        Some(state),
    )?;
    Ok(output.to_string_lossy().into_owned())
}
