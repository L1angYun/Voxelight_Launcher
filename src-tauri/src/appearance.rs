use crate::path_grants::{PathGrants, PathUse};
use crate::{
    errors::{expected, AppResult},
    models::Config,
    storage::LauncherState,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use std::{fs, io::Write, path::Path, sync::Arc};
use tauri::State;
fn image(path: &Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err("背景图片需要本地绝对路径".into());
    }
    let metadata = fs::metadata(path).map_err(|e| format!("无法读取背景：{e}"))?;
    if !metadata.is_file() || metadata.len() > 12 * 1024 * 1024 {
        return Err("请选择不超过 12 MB 的背景图片".into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        if bytes.len() < 24 {
            return Err("PNG 图片不完整".into());
        }
        let w = u32::from_be_bytes(bytes[16..20].try_into().map_err(|_| "PNG尺寸错误")?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().map_err(|_| "PNG尺寸错误")?);
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 40_000_000 {
            return Err("背景图片尺寸过大".into());
        }
        "image/png"
    } else if bytes.starts_with(&[255, 216, 255]) {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        return Err("背景只支持 PNG、JPEG 或 WebP 图片".into());
    };
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}
fn get_launcher_background_inner(state: &LauncherState) -> Result<Option<String>, String> {
    state
        .snapshot()?
        .config
        .custom_background
        .map(|path| image(Path::new(&path)))
        .transpose()
}
/// Reads and encodes the image off the main thread: the home page asks for it
/// at every start, and an image can be several megabytes.
#[tauri::command]
pub async fn get_launcher_background(state: State<'_, Arc<LauncherState>>) -> AppResult<Option<String>> {
    let shared = state.inner().clone();
    tokio::task::spawn_blocking(move || get_launcher_background_inner(&shared))
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
        .map_err(expected)
}

fn set_launcher_background_inner(
    state: &LauncherState,
    path: Option<String>,
) -> Result<Config, String> {
    let path = path.map(|value| crate::storage::display_profile_path(Path::new(&value)));
    if let Some(path) = &path {
        image(Path::new(path))?;
    }
    state.update(|data| {
        data.config.custom_background = path;
        Ok(data.config.clone())
    })
}
#[tauri::command]
pub fn set_launcher_background(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    path: Option<String>,
) -> AppResult<Config> {
    let path = path.map(|value| grants.consume(PathUse::Background, &value, &window)).transpose()?
        .map(|value| crate::storage::display_profile_path(&value));
    set_launcher_background_inner(state.inner().as_ref(), path).map(Config::with_folder_availability).map_err(expected)
}

// New settings stay local until they are known to be portable.
fn portable_setting(name: &str) -> bool {
    matches!(name,
        "maxMemoryMb" | "memoryMode" | "minMemoryMb" | "versionIsolation" | "javaAutoDownload"
        | "downloadConcurrency" | "downloadLimitKib" | "downloadSource" | "screenWidth" | "screenHeight"
        | "theme" | "language" | "accentColor" | "accentSource" | "effects" | "worldScene"
        | "worldMaterial" | "soundEnabled" | "notificationsEnabled" | "ambientLightEnabled" | "ambientLightIntensity"
        | "backgroundBlur" | "backgroundDim" | "backgroundDrift" | "backgroundWorld" | "defaultSkin"
    )
}

pub(crate) fn export_launcher_config_inner(
    state: &LauncherState,
    path: String,
) -> Result<String, String> {
    let target = Path::new(&path);
    if !target.is_absolute()
        || target
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
    {
        return Err("请选择绝对路径的 JSON 配置文件".into());
    }
    let mut config = state.snapshot()?.config.saved_config();
    config.as_object_mut().ok_or("config 必须是对象")?.retain(|name, _| portable_setting(name));
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({"formatVersion":1,"config":config}))
        .map_err(|e| e.to_string())?;
    crate::path_grants::write_new_export(target, |file| file.write_all(&bytes))
        .map_err(|e| format!("无法创建预设文件（不会覆盖已有文件）：{e}"))?;
    Ok(path)
}
#[tauri::command]
pub fn export_launcher_config(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    path: String,
) -> AppResult<String> {
    let path = crate::storage::display_profile_path(&grants.consume(PathUse::PresetWrite, &path, &window)?);
    export_launcher_config_inner(state.inner(), path).map_err(expected)
}

fn read_config_preset(
    path: &str,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let target = Path::new(&path);
    if !target.is_absolute() {
        return Err("请选择本地配置文件".into());
    }
    if fs::metadata(target).map_err(|e| e.to_string())?.len() > 1024 * 1024 {
        return Err("配置文件过大".into());
    }
    let value: serde_json::Value =
        serde_json::from_slice(&fs::read(target).map_err(|e| e.to_string())?)
            .map_err(|e| format!("预设 JSON 无效：{e}"))?;
    if value["formatVersion"].as_u64() != Some(1) {
        return Err("请选择本启动器导出的配置预设".into());
    }
    let original = value["config"].as_object().ok_or("config 必须是对象")?;
    let migrated = crate::storage::migrate_state_json(serde_json::json!({
        "config": value["config"].clone(),
    }))?;
    let fields = migrated["config"].as_object().ok_or("config 必须是对象")?;
    // Import only settings the preset names and the export allowlist permits;
    // migration fills defaults for absent keys that must not reset the
    // player's current choices. The one migrated key derived from another is
    // the accent source of an older preset without one.
    let mut settings = serde_json::Map::new();
    for name in original.keys().filter(|name| portable_setting(name)) {
        if let Some(value) = fields.get(name) {
            settings.insert(name.clone(), value.clone());
        }
    }
    if original.contains_key("accentColor") && !original.contains_key("accentSource") {
        if let Some(value) = fields.get("accentSource") {
            settings.insert("accentSource".into(), value.clone());
        }
    }
    Ok(settings)
}

pub(crate) fn apply_preset_settings(
    config: &mut Config,
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let mut value = serde_json::to_value(&*config).map_err(|e| e.to_string())?;
    let fields = value.as_object_mut().ok_or("config 必须是对象")?;
    for (name, setting) in settings {
        if portable_setting(name) {
            fields.insert(name.clone(), setting.clone());
        }
    }
    let mut applied: Config = serde_json::from_value(value).map_err(|e| e.to_string())?;
    // Folder availability is a scan result, not a saved setting.
    for (after, before) in applied.game_folders.iter_mut().zip(&config.game_folders) {
        after.available = before.available;
    }
    *config = applied;
    Ok(())
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportedPreset {
    config: Config,
    heap_arguments_removed: bool,
}

#[cfg(test)]
fn import_launcher_config_inner(state: &LauncherState, path: String) -> Result<ImportedPreset, String> {
    let settings = read_config_preset(&path)?;
    let config = crate::commands::save_imported_preset_settings(state, &settings)?;
    Ok(ImportedPreset { config, heap_arguments_removed: false })
}

#[tauri::command]
pub async fn import_launcher_config(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    path: String,
    request_id: Option<String>,
) -> AppResult<ImportedPreset> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let path = crate::storage::display_profile_path(&grants.consume(PathUse::PresetRead, &path, &window)?);
            let settings = read_config_preset(&path)?;
            let config = crate::commands::save_imported_preset_settings(&state, &settings).map_err(expected)?;
            Ok(ImportedPreset { config: config.with_folder_availability(), heap_arguments_removed: false })
        })
        .await
}

#[cfg(test)]
mod tests;
