//! Reversible instance metadata changes, cloning, personal backups and restoration.

use crate::{
    errors::AppResult,
    file_inventory::{InventoryScope, collect_instance_files_controlled, copy_into_snapshot, sync_checkpoint},
    instance_backups::{ICON_EXTENSIONS, PendingIcon, release_unused_icon},
    instance_guards::{instance, instance_root, require_no_pending_restore, stopped_instance_directory},
    instance_profiles::validate_name, instance_records::replace_metadata, instance_scan::register,
    models::Instance,
    path_grants::{PathGrants, PathUse},
    staging::StagingDirectory, state::LauncherState,
    storage::{checked_absolute, safe_join},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{fs, path::{Path, PathBuf}, sync::Arc};
use tauri::State;

/// The runtime-reset and memory part of an instance update, in apply order.
pub(crate) fn runtime_memory_changes(
    reset_runtime: bool,
    max_memory_mb: Option<u32>,
    memory_mode: Option<String>,
    min_memory_mb: Option<u32>,
    clear_min_memory: bool,
    clear_max_memory: bool,
) -> Result<Vec<(String, Value)>, String> {
    let mut changes: Vec<(String, Value)> = Vec::new();
    if reset_runtime {
        for field in [
            "maxMemoryMb",
            "memoryMode",
            "minMemoryMb",
            "javaPath",
            "jvmArguments",
            "screenWidth",
            "screenHeight",
            "gameProxyMode",
        ] {
            changes.push((field.into(), Value::Null));
        }
    }
    if let Some(memory) = max_memory_mb {
        if !(512..=65536).contains(&memory) {
            return Err("实例内存需要在 512–65536 MB 之间".into());
        }
        changes.push(("maxMemoryMb".into(), json!(memory)));
    } else if clear_max_memory {
        changes.push(("maxMemoryMb".into(), Value::Null));
    }
    if let Some(mode) = memory_mode {
        if mode == "inherit" {
            changes.retain(|(key, _)| key != "maxMemoryMb");
            changes.push(("maxMemoryMb".into(), Value::Null));
            changes.push(("memoryMode".into(), Value::Null));
        } else {
            crate::memory::validate_mode(&mode)?;
            changes.push(("memoryMode".into(), json!(mode)));
        }
    }
    if clear_min_memory || min_memory_mb.is_some() {
        changes.push(("minMemoryMb".into(), json!(min_memory_mb)));
    }
    Ok(changes)
}

pub(crate) async fn update_instance_notes_inner(
    state: &LauncherState,
    instance_id: &str,
    notes: Option<String>,
    category: Option<String>,
) -> Result<Instance, String> {
    if notes.is_none() && category.is_none() {
        return Err("请至少提供备注或分类中的一项".into());
    }
    if let Some(ref cat) = category {
        if cat.chars().count() > 64 || cat.chars().any(char::is_control) {
            return Err("分类须少于 64 个可见字符".into());
        }
    }
    if let Some(ref text) = notes {
        if text.chars().count() > 4000 {
            return Err("备注须少于 4000 个字符".into());
        }
    }
    let _operation = state.operation.lock().await;
    require_no_pending_restore(state, instance_id)?;
    state.update(|data| {
        let target = data
            .instances
            .iter_mut()
            .find(|item| item.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        if let Some(cat) = category {
            let trimmed = cat.trim();
            target.category = if trimmed.is_empty() {
                "normal".into()
            } else {
                trimmed.to_owned()
            };
        }
        if let Some(text) = notes {
            target.notes = text;
        }
        Ok(target.clone())
    })
}

fn window_size_changes(
    changes: &mut Vec<(String, Value)>,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
    clear_window_size: bool,
) -> Result<(), String> {
    for (field, value, minimum) in [
        ("screenWidth", screen_width, 320),
        ("screenHeight", screen_height, 240),
    ] {
        if let Some(value) = value {
            if !(minimum..=16384).contains(&value) {
                return Err("实例窗口尺寸超出范围".into());
            }
            changes.push((field.into(), json!(value)));
        } else if clear_window_size {
            // An emptied box follows the launcher again; the other may keep its number.
            changes.push((field.into(), Value::Null));
        }
    }
    Ok(())
}

fn path_choice_changed(previous: Option<&str>, requested: &str) -> bool {
    !crate::storage::same_optional_profile_path(Some(requested), previous)
}

#[tauri::command]
pub async fn update_instance(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    name: Option<String>,
    category: Option<String>,
    notes: Option<String>,
    icon_path: Option<String>,
    max_memory_mb: Option<u32>,
    memory_mode: Option<String>,
    min_memory_mb: Option<u32>,
    clear_min_memory: Option<bool>,
    clear_max_memory: Option<bool>,
    java_path: Option<String>,
    jvm_arguments: Option<String>,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
    clear_window_size: Option<bool>,
    reset_runtime: Option<bool>,
    game_proxy_mode: Option<String>,
    request_id: Option<String>,
) -> crate::errors::AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let previous = instance(&state.snapshot()?, &instance_id)?;
            // Checked again under the lock; this one only spares a native dialog.
            require_no_pending_restore(&state, &instance_id)?;
            let java_path = if let Some(path) = java_path.filter(|path| path_choice_changed(previous.java_path.as_deref(), path)) {
                if path.trim().is_empty() { Some(path) }
                else {
                    let chosen = grants.choose_or_confirm(PathUse::Java, path.trim(), &window, true).await?;
                    Some(crate::storage::display_profile_path(&chosen))
                }
            } else { None };
            let _operation = state.operation.lock().await;
            require_no_pending_restore(&state, &instance_id)?;
            let current = instance(&state.snapshot()?, &instance_id)?;
            if !crate::storage::same_optional_profile_path(current.java_path.as_deref(), previous.java_path.as_deref())
                || !crate::storage::same_optional_profile_path(current.icon_path.as_deref(), previous.icon_path.as_deref())
            {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
            let mut changes = runtime_memory_changes(
                reset_runtime.unwrap_or(false),
                max_memory_mb,
                memory_mode,
                min_memory_mb,
                clear_min_memory.unwrap_or(false),
                clear_max_memory.unwrap_or(false),
            )?;
            if let Some(mode) = game_proxy_mode {
                let value = if mode == "default" {
                    Value::Null
                } else {
                    let config = state.snapshot()?.config;
                    crate::network::Settings::from_config(&config)
                        .and_then(|proxy| proxy.validate_game_save(&mode))
                        .map_err(crate::errors::AppError::from)?;
                    json!(mode)
                };
                changes.push(("gameProxyMode".into(), value));
            }
            let global = state.snapshot()?.config;
            let mut candidate = current.clone();
            replace_metadata(&mut candidate, &changes)?;
            crate::memory::validate_instance_memory(&global, &current, &candidate)?;
            if let Some(java) = java_path {
                let java = java.trim();
                if java.is_empty() {
                    changes.push(("javaPath".into(), Value::Null));
                } else {
                    let path = checked_absolute(Path::new(java))?;
                    if !path.is_file() {
                        return Err("所选 Java 可执行文件不存在".into());
                    }
                    changes.push(("javaPath".into(), json!(java)));
                }
            }
            if let Some(args) = jvm_arguments {
                if args.len() > 8192 || args.contains(['\0', '\r', '\n']) {
                    return Err("JVM 参数过长或包含非法字符".into());
                }
                crate::memory::validate_changed_heap_arguments(current.jvm_arguments.as_deref().unwrap_or(""), &args)?;
                changes.push((
                    "jvmArguments".into(),
                    if args.trim().is_empty() {
                        Value::Null
                    } else {
                        json!(args)
                    },
                ));
            }
            window_size_changes(&mut changes, screen_width, screen_height, clear_window_size.unwrap_or(false))?;
            if let Some(name) = name {
                validate_name(&name)?;
                changes.push(("name".into(), json!(name.trim())));
            }
            if let Some(category) = category {
                if category.chars().count() > 64 || category.chars().any(char::is_control) {
                    return Err("分类须少于 64 个可见字符".into());
                }
                changes.push(("category".into(), json!(category.trim())));
            }
            if let Some(notes) = notes {
                if notes.chars().count() > 4000 {
                    return Err("备注不能超过 4000 个字符".into());
                }
                changes.push(("notes".into(), json!(notes)));
            }
            // The icon picker grants a single save. Validate the other fields first.
            if let Some(icon) = icon_path.filter(|path| path_choice_changed(current.icon_path.as_deref(), path)) {
                if icon.trim().is_empty() {
                    changes.push(("iconPath".into(), Value::Null));
                } else {
                    let source = grants.consume(PathUse::InstanceIcon, &icon, &window)?;
                    return save_instance_changes(&state, &current, changes, Some(source));
                }
            }
            save_instance_changes(&state, &current, changes, None)
        })
        .await
}

fn save_instance_changes(
    state: &LauncherState,
    current: &Instance,
    mut changes: Vec<(String, Value)>,
    source: Option<PathBuf>,
) -> AppResult<Instance> {
    let mut pending = PendingIcon::default();
    if let Some(source) = source {
        let extension = source
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !ICON_EXTENSIONS.contains(&extension.as_str())
            || !source.is_file()
            || fs::metadata(&source).map_err(|e| e.to_string())?.len() > 2 * 1024 * 1024
        {
            return Err("图标须为不超过 2 MiB 的 PNG、JPEG、WebP 或 ICO 文件".into());
        }
        let root = checked_absolute(&state.data_dir.join("instance-icons"))?;
        fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let target = safe_join(&root, &format!("{}.{}", uuid::Uuid::new_v4(), extension))?;
        let copy_error = |e: std::io::Error| format!("保存实例图标失败：{e}");
        let mut input = fs::File::open(source).map_err(copy_error)?;
        let mut output = fs::File::create_new(&target).map_err(copy_error)?;
        pending.0 = Some(target.clone());
        std::io::copy(&mut input, &mut output).map_err(copy_error)?;
        changes.push(("iconPath".into(), json!(crate::storage::display_profile_path(&target))));
    }
    let (saved, previous) = state.update(|data| {
        let value = data.instances.iter_mut().find(|i| i.id == current.id).ok_or("实例不存在")?;
        let previous = value.icon_path.clone();
        replace_metadata(value, &changes)?;
        let saved = value.clone();
        Ok((saved, previous))
    }).map_err(crate::errors::expected)?;
    pending.0 = None;
    if saved.icon_path != previous {
        release_unused_icon(state, previous.as_deref());
    }
    Ok(saved)
}

pub(crate) async fn clone_instance_for_state_locked(
    state: &Arc<LauncherState>,
    instance_id: String,
    name: String,
) -> Result<Instance, String> {
    validate_name(&name)?;
    let task = state.control.begin_with_display("clone", &instance_id, &name, &name)?;
    let arc = state.clone();
    let result = tokio::task::spawn_blocking(move || clone_inner(&arc, &instance_id, &name))
        .await
        .unwrap_or_else(|e| Err(format!("克隆任务异常：{e}")));
    state.control.finish_with_result(&task, result.as_ref());
    result
}

fn clone_inner(state: &LauncherState, instance_id: &str, name: &str) -> Result<Instance, String> {
    require_no_pending_restore(state, instance_id)?;
    let data = state.snapshot()?;
    let mut old = instance(&data, instance_id)?;
    if old.game_folder.is_empty() {
        old.game_folder = data.config.game_directory;
    }
    let source = stopped_instance_directory(state, &old)?;
    crate::resource_transactions::require_no_resource_transaction(&source)?;
    let root = instance_root(&old.game_folder)?;
    let token = uuid::Uuid::new_v4().to_string();
    let staging = safe_join(&root, &format!(".clone-{token}"))?;
    let destination = safe_join(&root, &token)?;
    if crate::storage::directory_tail(&root, &source).is_some() {
        return Err(
            "共享游戏根目录不能直接作为独立实例克隆，请先导出个人备份。独立实例可正常克隆。".into(),
        );
    }
    let files = collect_instance_files_controlled(&source, Some(state))?;
    let mut staging = StagingDirectory::create_locked(staging)?;
    copy_into_snapshot(
        &source,
        staging.path(),
        &files,
        InventoryScope::Instance,
        Some(state),
    )?;
    sync_checkpoint(state)?;
    if let Err(error) = staging.publish(&destination) {
        let kept = crate::pack_staging::keep_unpublished_stage(staging.path());
        return Err(format!(
            "提交克隆失败，完整暂存副本保留在 {}：{error}",
            kept.display()
        ));
    }
    let mut value = old;
    replace_metadata(
        &mut value,
        &[
            ("id".into(), json!(token)),
            ("name".into(), json!(name.trim())),
            ("gameDirectory".into(), json!(destination.to_string_lossy())),
            ("createdAt".into(), json!(chrono::Utc::now().to_rfc3339())),
            ("lastPlayed".into(), Value::Null),
            ("lastPatchedLwjgl".into(), Value::Null),
            ("failedPatchedLwjglSha256".into(), Value::Null),
            ("totalPlayTime".into(), json!(0)),
            ("playDays".into(), json!({})),
        ],
    )?;
    register(&state, value).map_err(|error| {
        format!(
            "克隆文件已完整保留在 {}，登记失败：{error}",
            destination.display()
        )
    })
}

/// A recorded loader switch. `backup_id` names the backup taken before it, or
/// is null when none was needed (same loader and version), the switch left the
/// loader install unchanged, or the user chose to switch without one. The
/// instance fields stay flattened so existing callers still receive an
/// instance document, now with one extra `backupId` property.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceLoaderChange {
    #[serde(flatten)]
    pub instance: Instance,
    pub backup_id: Option<String>,
}

pub(crate) async fn update_instance_safe_settings(
    state: &LauncherState,
    instance_id: &str,
    name: Option<String>,
    category: Option<String>,
    notes: Option<String>,
    memory_mode: Option<String>,
    max_memory_mb: Option<u32>,
    min_memory_mb: Option<u32>,
    clear_min_memory: bool,
    screen_width: Option<u32>,
    screen_height: Option<u32>,
    game_proxy_mode: Option<String>,
    reset_runtime: bool,
) -> Result<Instance, String> {
    let _operation = state.operation.lock().await;
    require_no_pending_restore(state, instance_id)?;
    let current = instance(&state.snapshot()?, instance_id)?;
    let mut changes = runtime_memory_changes(
        reset_runtime,
        max_memory_mb,
        memory_mode,
        min_memory_mb,
        clear_min_memory,
        false,
    )?;
    if let Some(mode) = game_proxy_mode {
        let value = if mode == "default" {
            Value::Null
        } else {
            let config = state.snapshot()?.config;
            crate::network::Settings::from_config(&config)
                .and_then(|proxy| proxy.validate_game_save(&mode))
                .map_err(|error| error.code().to_owned())?;
            json!(mode)
        };
        changes.push(("gameProxyMode".into(), value));
    }
    let global = state.snapshot()?.config;
    let mut candidate = current.clone();
    replace_metadata(&mut candidate, &changes)?;
    crate::memory::validate_instance_memory(&global, &current, &candidate)?;
    for (field, value, minimum) in [
        ("screenWidth", screen_width, 320),
        ("screenHeight", screen_height, 240),
    ] {
        if let Some(value) = value {
            if !(minimum..=16384).contains(&value) {
                return Err("实例窗口尺寸超出范围".into());
            }
            changes.push((field.into(), json!(value)));
        }
    }
    if let Some(name) = name {
        validate_name(&name)?;
        changes.push(("name".into(), json!(name.trim())));
    }
    if let Some(category) = category {
        if category.chars().count() > 64 || category.chars().any(char::is_control) {
            return Err("分类须少于 64 个可见字符".into());
        }
        changes.push(("category".into(), json!(category.trim())));
    }
    if let Some(notes) = notes {
        if notes.chars().count() > 4000 {
            return Err("备注须少于 4000 个字符".into());
        }
        changes.push(("notes".into(), json!(notes)));
    }
    state.update(|data| {
        let value = data
            .instances
            .iter_mut()
            .find(|item| item.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        replace_metadata(value, &changes)?;
        Ok(value.clone())
    })
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod backup_recovery_tests;
