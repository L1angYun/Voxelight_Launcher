//! The screenshots of an instance.

use crate::{
    content::{content_entry_name, game_root, png_data},
    errors::AppResult, state::LauncherState,
    storage::{safe_join, validate_id},
};
use serde::Serialize;
use std::{fs, path::Path, sync::Arc};
use tauri::State;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub file_name: String,
    pub size_bytes: u64,
    pub modified_at: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotData {
    pub file_name: String,
    pub data_url: String,
}

#[tauri::command]
pub async fn list_screenshots(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> Result<Vec<Screenshot>, String> {
    let (game, _) = game_root(&state, &version_id, instance_id.as_deref())?;
    let root = safe_join(&game, "screenshots")?;
    list_screenshots_in_root(&root)
}

pub(crate) fn list_screenshots_in_root(root: &Path) -> Result<Vec<Screenshot>, String> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())?.take(5000) {
        let entry = entry.map_err(|e| e.to_string())?;
        let Some(file_name) = content_entry_name(&entry) else { continue };
        if !file_name.to_ascii_lowercase().ends_with(".png") {
            continue;
        }
        let path = safe_join(root, &file_name)?;
        let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
        if metadata.is_file() {
            result.push(Screenshot {
                file_name,
                size_bytes: metadata.len(),
                modified_at: metadata
                    .modified()
                    .ok()
                    .map(|time| chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339()),
            });
        }
    }
    result.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
    result.truncate(200);
    Ok(result)
}

#[tauri::command]
pub async fn read_screenshot(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    file_name: String,
) -> AppResult<ScreenshotData> {
    let (game, _) = game_root(&state, &version_id, instance_id.as_deref())?;
    validate_id(&file_name)?;
    if !file_name.to_ascii_lowercase().ends_with(".png") {
        return Err("只能预览 screenshots 目录中的 PNG".into());
    }
    let path = safe_join(&game, &format!("screenshots/{file_name}"))?;
    let data_url = tokio::task::spawn_blocking(move || png_data(&path, 20 * 1024 * 1024))
        .await
        .map_err(|e| e.to_string())??;
    Ok(ScreenshotData { file_name, data_url })
}
