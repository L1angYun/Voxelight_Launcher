//! The mods and packs an instance has: listing, switching and deleting them.

use crate::{
    errors::{AppResult, expected},
    models::Persisted,
    resource_catalog::{LocalResource, local_resource_without_metadata},
    resource_deletion::{delete_batch_using, require_resource_stopped},
    resource_downloads::same_name_error, resource_request::ResourceKind, state::LauncherState,
    storage::{safe_join, validate_id},
    version_context::{reject_links, resource_directory},
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, fs, path::{Path, PathBuf}, sync::Arc};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeleteResourcesResult {
    pub deleted: Vec<String>,
}

pub(crate) fn local_resource(path: PathBuf, kind: ResourceKind) -> Result<Option<LocalResource>, String> {
    let Some((mut resource, metadata)) = local_resource_without_metadata(path, kind)? else {
        return Ok(None);
    };
    resource.metadata = matches!(kind, ResourceKind::Mod)
        .then(|| crate::mod_metadata::cached_metadata(Path::new(&resource.path), &metadata)).flatten();
    Ok(Some(resource))
}

pub(crate) async fn list_local_resources_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
) -> Result<Vec<LocalResource>, String> {
    let kind = ResourceKind::parse(&resource_type)?;
    let directory = resource_directory(
        &state.snapshot()?,
        &version_id,
        instance_id.as_deref(),
        kind,
    )?;
    tokio::task::spawn_blocking(move || list_local_resources_blocking(&directory, kind))
        .await
        .map_err(|_| "资源目录读取任务意外中止")?
}

pub(crate) fn move_toggled_resource(source: &Path, target: &Path) -> Result<(), String> {
    crate::storage::retry_transient_io(|| crate::storage::publish_archive_file(source, target))
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists || target.exists() {
                same_name_error(&target.file_name().unwrap_or_default().to_string_lossy())
            } else {
                "切换资源状态失败，请检查文件是否被游戏占用".into()
            }
        })
}

pub(crate) async fn toggle_resource_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
) -> Result<LocalResource, String> {
    let kind = ResourceKind::parse(&resource_type)?;
    validate_id(&file_name)?;
    let target = {
        let _operation = state.local_game_operation(|| {
            crate::version_context::resource_game(&state.snapshot()?, &version_id, instance_id.as_deref())
        }).await;
        require_resource_stopped(state, &version_id, instance_id.as_deref())
            .map_err(|error| error.detail.unwrap_or(error.code))?;
        let directory = resource_directory(
            &state.snapshot()?,
            &version_id,
            instance_id.as_deref(),
            kind,
        )?;
        crate::resource_transactions::require_no_pending(&directory)?;
        reject_links(&directory)?;
        let source = safe_join(&directory, &file_name)?;
        let (resource, _) =
            local_resource_without_metadata(source.clone(), kind)?.ok_or("请选择有效的资源文件")?;
        let target_name = if resource.enabled {
            format!("{file_name}.disabled")
        } else {
            file_name[..file_name.len() - 9].to_owned()
        };
        validate_id(&target_name)?;
        let target = safe_join(&directory, &target_name)?;
        move_toggled_resource(&source, &target)?;
        target
    };
    tokio::task::spawn_blocking(move || local_resource(target, kind))
        .await
        .map_err(|_| "资源状态无法读取".to_owned())??
        .ok_or_else(|| "资源状态无法读取".to_owned())
}

#[tauri::command]
pub async fn list_local_resources(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
) -> AppResult<Vec<LocalResource>> {
    list_local_resources_inner(state, version_id, instance_id, resource_type)
        .await
        .map_err(expected)
}

pub(crate) async fn list_local_resources_inner(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
) -> Result<Vec<LocalResource>, String> {
    let kind = ResourceKind::parse(&resource_type)?;
    let directory = resource_directory(
        &state.snapshot()?,
        &version_id,
        instance_id.as_deref(),
        kind,
    )?;
    tokio::task::spawn_blocking(move || list_local_resources_blocking(&directory, kind))
        .await.map_err(|_| "资源目录读取任务意外中止")?
}

pub(crate) fn list_local_resources_blocking(
    directory: &Path, kind: ResourceKind,
) -> Result<Vec<LocalResource>, String> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    reject_links(directory)?;
    let mut result = Vec::new();
    for entry in fs::read_dir(&directory).map_err(|_| "无法读取资源目录，请检查访问权限")?
    {
        let entry = entry.map_err(|_| "读取资源目录失败")?;
        if let Some(resource) = local_resource(entry.path(), kind)? {
            result.push(resource);
        }
    }
    result.sort_by_key(|resource| resource.file_name.to_ascii_lowercase());
    Ok(result)
}

#[tauri::command]
pub async fn read_local_mod_icon(
    state: tauri::State<'_, Arc<LauncherState>>, version_id: String, instance_id: Option<String>, file_name: String,
) -> AppResult<Option<String>> {
    let data = state.snapshot()?;
    tokio::task::spawn_blocking(move || read_local_mod_icon_blocking(&data, &version_id, instance_id.as_deref(), &file_name))
        .await.map_err(|_| expected("模组图标读取任务意外中止"))?.map_err(expected)
}

pub(crate) fn read_local_mod_icon_blocking(
    data: &Persisted, version_id: &str, instance_id: Option<&str>, file_name: &str,
) -> Result<Option<String>, String> {
    validate_id(file_name)?;
    let original = if file_name.to_ascii_lowercase().ends_with(".disabled") {
        &file_name[..file_name.len() - ".disabled".len()]
    } else { file_name };
    if !ResourceKind::Mod.accepts(original) { return Ok(None); }
    let directory = resource_directory(data, version_id, instance_id, ResourceKind::Mod)?;
    reject_links(&directory)?;
    let path = safe_join(&directory, file_name)?;
    Ok(crate::mod_metadata::read_icon(&path))
}

#[tauri::command]
pub async fn toggle_resource(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
    request_id: Option<String>,
) -> AppResult<LocalResource> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            validate_id(&file_name)?;
            let target = {
                let _operation = state.local_game_operation(|| {
                    crate::version_context::resource_game(&state.snapshot()?, &version_id, instance_id.as_deref())
                }).await;
                // Enabling or disabling is a write to the game directory.
                require_resource_stopped(&state, &version_id, instance_id.as_deref())?;
                let directory = resource_directory(
                    &state.snapshot()?,
                    &version_id,
                    instance_id.as_deref(),
                    kind,
                )?;
                crate::resource_transactions::require_no_pending(&directory)?;
                reject_links(&directory)?;
                let source = safe_join(&directory, &file_name)?;
                let (resource, _) = local_resource_without_metadata(source.clone(), kind)?.ok_or("请选择有效的资源文件")?;
                let target_name = if resource.enabled {
                    format!("{file_name}.disabled")
                } else {
                    file_name[..file_name.len() - 9].to_owned()
                };
                validate_id(&target_name)?;
                let target = safe_join(&directory, &target_name)?;
                move_toggled_resource(&source, &target)?;
                target
            };
            // Metadata may open the archive; do that off the async worker and outside the lock.
            tokio::task::spawn_blocking(move || local_resource(target, kind))
                .await
                .map_err(|_| expected("资源状态无法读取"))??
                .ok_or_else(|| expected("资源状态无法读取"))
        })
        .await
}

/// Reject an empty or unbounded batch and fold case-insensitive duplicates
/// before the writer takes the operation lock.
pub(crate) fn delete_file_names(file_names: Vec<String>) -> Result<Vec<String>, String> {
    if file_names.is_empty() {
        return Err("请选择要删除的资源文件".into());
    }
    if file_names.len() > 500 {
        return Err("一次最多删除 500 个资源文件".into());
    }
    let mut seen = HashSet::new();
    let mut names = Vec::with_capacity(file_names.len());
    for name in file_names {
        validate_id(&name)?;
        if seen.insert(name.to_ascii_lowercase()) {
            names.push(name);
        }
    }
    Ok(names)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteResourceGroup {
    pub(crate) resource_type: String,
    pub(crate) file_names: Vec<String>,
}

#[tauri::command]
pub async fn delete_local_resources(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    groups: Vec<DeleteResourceGroup>,
    request_id: Option<String>,
) -> AppResult<DeleteResourcesResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            delete_local_resources_inner(&state, version_id, instance_id, groups).await
        })
        .await
}

/// Validate every folder before staging the first file.
pub(crate) async fn delete_local_resources_inner(
    state: &LauncherState,
    version_id: String,
    instance_id: Option<String>,
    groups: Vec<DeleteResourceGroup>,
) -> AppResult<DeleteResourcesResult> {
    if groups.is_empty() {
        return Err("请选择要删除的资源文件".into());
    }
    let mut folders = HashSet::new();
    let mut selection = Vec::new();
    for group in groups {
        let kind = ResourceKind::parse(&group.resource_type)?;
        if !folders.insert(kind.folder()) {
            return Err("请选择有效的资源文件".into());
        }
        selection.push((kind, delete_file_names(group.file_names)?));
    }
    let _operation = state.operation.lock().await;
    require_resource_stopped(state, &version_id, instance_id.as_deref())?;
    let data = state.snapshot()?;
    let logs = state.data_dir.join("logs");
    tokio::task::spawn_blocking(move || -> AppResult<DeleteResourcesResult> {
        let mut paths = Vec::new();
        let mut file_names = Vec::new();
        for (kind, names) in selection {
            let directory = resource_directory(&data, &version_id, instance_id.as_deref(), kind)?;
            crate::resource_transactions::require_no_pending(&directory)?;
            reject_links(&directory)?;
            for file_name in names {
                let path = safe_join(&directory, &file_name)?;
                reject_links(&path)?;
                let Some((_, metadata)) = local_resource_without_metadata(path.clone(), kind)? else {
                    return Err(expected(format!("请选择有效的资源文件：{file_name}")));
                };
                if cfg!(windows) && metadata.permissions().readonly() {
                    return Err(expected(format!("无法删除资源文件：{file_name}")));
                }
                paths.push((path, kind));
                file_names.push(file_name);
            }
        }
        if paths.len() == 1 {
            fs::remove_file(&paths[0].0).map_err(|_| format!("无法删除资源文件：{}", file_names[0]))?;
            return Ok(DeleteResourcesResult { deleted: file_names });
        }
        delete_batch_using(&logs, &paths, &file_names, &folders, |from, to| {
            crate::storage::retry_transient_io(|| crate::storage::publish_archive_file(from, to))
        })?;
        Ok(DeleteResourcesResult { deleted: file_names })
    })
    .await
    .map_err(|_| expected("资源删除任务意外中止"))?
}
