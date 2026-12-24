//! Reading and saving the settings.

use crate::{errors::{AppResult, expected}, models::Config, state::{LauncherState, Shared}};
use serde_json::Value;
use std::path::Path;
use tauri::State;

#[tauri::command]
pub fn get_config(state: Shared<'_>) -> Result<Config, String> {
    Ok(state.snapshot()?.config.with_folder_availability())
}

pub(crate) fn validate_default_skin(skin: &str) -> Result<(), String> {
    if ["steve", "alex"].contains(&skin) {
        Ok(())
    } else {
        Err("默认角色仅支持 steve 或 alex".into())
    }
}

/// Both tours acknowledge the same content release, even on beta builds.
/// Keep this independent of the install lock and of any Settings draft.
pub(crate) fn set_tour_completed_inner(state: &LauncherState, completed: bool) -> Result<Config, String> {
    state.update(|data| {
        // Replaying setup after a downgrade must not replace a newer acknowledgement.
        let seen = data.config.tour_version.as_deref().unwrap_or("0.7");
        if !completed {
            data.config.tour_version = None;
        } else if !data.config.tour_completed || seen.split(['.', '-', '+']).take(2).eq(["0", "7"]) {
            data.config.tour_version = Some("0.8".into());
        }
        data.config.tour_completed = completed;
        Ok(data.config.clone())
    })
}

#[tauri::command]
pub fn set_tour_completed(state: Shared<'_>, completed: bool) -> AppResult<Config> {
    set_tour_completed_inner(&state, completed).map(Config::with_folder_availability).map_err(expected)
}

pub(crate) fn mark_patched_lwjgl_notice_shown_inner(state: &LauncherState) -> Result<Config, String> {
    state.update(|data| {
        data.config.patched_lwjgl_notice_shown = true;
        Ok(data.config.clone())
    })
}

#[tauri::command]
pub fn mark_patched_lwjgl_notice_shown(state: Shared<'_>) -> AppResult<Config> {
    mark_patched_lwjgl_notice_shown_inner(&state).map(Config::with_folder_availability).map_err(expected)
}

#[tauri::command]
pub async fn save_config(
    window: tauri::WebviewWindow,
    grants: State<'_, crate::path_grants::PathGrants>,
    state: Shared<'_>, mut config: Config, preserve_appearance: Option<bool>,
    request_id: Option<String>,
) -> AppResult<Config> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let previous = state.snapshot()?.config;
            let preserve_appearance = preserve_appearance.unwrap_or(false);
            if preserve_appearance {
                // Scoped nonvisual writes ignore the incoming visual snapshot, so
                // an unrelated background change does not trigger a path prompt.
                keep_saved_appearance(&mut config, &previous);
            }
            crate::path_grants::authorize_changed_config_paths(
                &window,
                &grants,
                &previous,
                &mut config,
                &state.data_dir,
            )
            .await?;
            reject_inherited_tls(&config, &state.snapshot()?.instances)?;
            save_approved_config_with_scope(&state, config, Some(&previous), preserve_appearance).map(Config::with_folder_availability).map_err(expected)
        })
        .await
}

/// Names the instances that would inherit an https:// proxy.
pub(crate) fn reject_inherited_tls(config: &Config, instances: &[crate::models::Instance]) -> AppResult<()> {
    let names = crate::network::instances_blocking_tls(config, instances)?;
    if names.is_empty() {
        return Ok(());
    }
    Err(crate::errors::AppError::new("proxy.tlsInheritanceInstances").with_param("instances", names.join("、")))
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearancePatch {
    theme: Option<String>,
    language: Option<String>,
    effects: Option<String>,
    world_scene: Option<String>,
    world_material: Option<String>,
    world_weather: Option<String>,
    #[serde(default, deserialize_with = "named")]
    weather_place: Option<Option<crate::models::WeatherPlace>>,
    accent_source: Option<String>,
    accent_color: Option<String>,
    sound_enabled: Option<bool>,
    notifications_enabled: Option<bool>,
    default_skin: Option<String>,
    ambient_light_enabled: Option<bool>,
    ambient_light_intensity: Option<u8>,
    background_blur: Option<u8>,
    background_dim: Option<u8>,
    background_drift: Option<bool>,
    background_world: Option<bool>,
}

impl AppearancePatch {
    fn is_empty(&self) -> bool {
        self.theme.is_none()
            && self.language.is_none()
            && self.effects.is_none()
            && self.world_scene.is_none()
            && self.world_material.is_none()
            && self.world_weather.is_none()
            && self.weather_place.is_none()
            && self.accent_source.is_none()
            && self.accent_color.is_none()
            && self.sound_enabled.is_none()
            && self.notifications_enabled.is_none()
            && self.default_skin.is_none()
            && self.ambient_light_enabled.is_none()
            && self.ambient_light_intensity.is_none()
            && self.background_blur.is_none()
            && self.background_dim.is_none()
            && self.background_drift.is_none()
            && self.background_world.is_none()
    }

    fn apply(&self, config: &mut Config) {
        if let Some(value) = self.theme.as_ref() {
            config.theme.clone_from(value);
        }
        if let Some(value) = self.language.as_ref() {
            config.language.clone_from(value);
        }
        if let Some(value) = self.effects.as_ref() {
            config.effects.clone_from(value);
        }
        if let Some(value) = self.world_scene.as_ref() {
            config.world_scene.clone_from(value);
        }
        if let Some(value) = self.world_weather.as_ref() {
            config.world_weather.clone_from(value);
        }
        if let Some(value) = self.weather_place.as_ref() {
            config.weather_place.clone_from(value);
        }
        if let Some(value) = self.world_material.as_ref() {
            config.world_material.clone_from(value);
        }
        if let Some(value) = self.accent_source.as_ref() {
            config.accent_source.clone_from(value);
        }
        if let Some(value) = self.accent_color.as_ref() {
            config.accent_color.clone_from(value);
        }
        if let Some(value) = self.sound_enabled {
            config.sound_enabled = value;
        }
        if let Some(value) = self.notifications_enabled {
            config.notifications_enabled = value;
        }
        if let Some(value) = self.default_skin.as_ref() {
            config.default_skin.clone_from(value);
        }
        if let Some(value) = self.ambient_light_enabled {
            config.ambient_light_enabled = value;
        }
        if let Some(value) = self.ambient_light_intensity {
            config.ambient_light_intensity = value;
        }
        if let Some(value) = self.background_blur {
            config.background_blur = value;
        }
        if let Some(value) = self.background_dim {
            config.background_dim = value;
        }
        if let Some(value) = self.background_drift {
            config.background_drift = value;
        }
        if let Some(value) = self.background_world {
            config.background_world = value;
        }
    }

    fn validate(&self) -> Result<(), String> {
        // Reuse the existing validator, but validate only patch values. A
        // hand-edited legacy field must not block an unrelated appearance save.
        let mut values = Config::default();
        self.apply(&mut values);
        validate_visual_preferences(&values)?;
        if !["horizon", "massif"].contains(&values.world_scene.as_str()) {
            return Err("不支持的世界场景".into());
        }
        if values.world_weather != "local" && !crate::weather::KINDS.contains(&values.world_weather.as_str()) {
            return Err("不支持的世界天气".into());
        }
        if values.weather_place.as_ref().is_some_and(|place| !place.valid()) {
            return Err("天气地点无效".into());
        }
        if !["lattice", "solid"].contains(&values.world_material.as_str()) {
            return Err("不支持的世界材质".into());
        }
        Ok(())
    }
}

#[tauri::command]
pub fn save_appearance_config(state: Shared<'_>, patch: AppearancePatch) -> AppResult<Config> {
    save_appearance_config_inner(&state, patch).map(Config::with_folder_availability).map_err(expected)
}

pub(crate) fn save_appearance_config_inner(
    state: &LauncherState,
    patch: AppearancePatch,
) -> Result<Config, String> {
    if patch.is_empty() {
        return Ok(state.snapshot()?.config);
    }
    patch.validate()?;
    // Apply only named appearance fields to the latest persisted configuration.
    // Network/launch operations may hold their own lock while this small write
    // proceeds. No game files, credential fields, or download limits change.
    state.update(|data| {
        patch.apply(&mut data.config);
        Ok(data.config.clone())
    })
}

#[cfg(test)]
pub(crate) fn save_config_inner(state: &LauncherState, config: Config) -> Result<Config, String> {
    save_approved_config(state, config, None)
}

#[cfg(test)]
pub(crate) fn save_approved_config(state: &LauncherState, config: Config, approved_against: Option<&Config>) -> Result<Config, String> {
    save_approved_config_with_scope(state, config, approved_against, false)
}

pub(crate) fn keep_saved_appearance(config: &mut Config, saved: &Config) {
    config.theme.clone_from(&saved.theme);
    config.language.clone_from(&saved.language);
    config.effects.clone_from(&saved.effects);
    config.world_scene.clone_from(&saved.world_scene);
    config.world_material.clone_from(&saved.world_material);
    config.world_weather.clone_from(&saved.world_weather);
    config.weather_place.clone_from(&saved.weather_place);
    config.accent_source.clone_from(&saved.accent_source);
    config.accent_color.clone_from(&saved.accent_color);
    config.sound_enabled = saved.sound_enabled;
    config.notifications_enabled = saved.notifications_enabled;
    config.custom_background.clone_from(&saved.custom_background);
    config.default_skin.clone_from(&saved.default_skin);
    config.ambient_light_enabled = saved.ambient_light_enabled;
    config.ambient_light_intensity = saved.ambient_light_intensity;
    config.background_blur = saved.background_blur;
    config.background_dim = saved.background_dim;
    config.background_drift = saved.background_drift;
    config.background_world = saved.background_world;
}

pub(crate) fn save_approved_config_with_scope(state: &LauncherState, config: Config, approved_against: Option<&Config>, preserve_appearance: bool) -> Result<Config, String> {
    save_config_candidate(state, config, approved_against, preserve_appearance, None)
}

pub(crate) fn save_imported_preset_settings(
    state: &LauncherState,
    settings: &serde_json::Map<String, Value>,
) -> Result<Config, String> {
    let mut config = state.snapshot()?.config;
    apply_preset_settings(&mut config, settings)?;
    save_config_candidate(state, config, None, false, Some(settings))
}

pub(crate) fn prepare_config_for_save(config: &mut Config, preserve_appearance: bool) -> Result<(), String> {
    config.java_path = config.java_path.trim().to_owned();
    config.proxy_host = config.proxy_host.trim().to_owned();
    crate::network::Settings::validate_save(config)
        .map_err(|error| error.code().to_owned())?;
    if !preserve_appearance {
        validate_visual_preferences(config)?;
    }
    if !Path::new(&config.game_directory).is_absolute() {
        return Err("游戏目录必须是绝对路径".into());
    }
    if config.game_directory.contains('\0') || config.java_path.contains('\0') {
        return Err("路径包含非法字符".into());
    }
    for folder in &config.game_folders {
        if folder.path.is_empty()
            || !Path::new(&folder.path).is_absolute()
            || folder.path.contains('\0')
        {
            return Err("游戏目录必须是绝对路径".into());
        }
        if folder.label.chars().count() > 60 || folder.label.chars().any(char::is_control) {
            return Err("游戏目录名称需要为 1–60 个可显示字符".into());
        }
    }
    crate::memory::validate_mode(&config.memory_mode)?;
    crate::memory::validate_min(&config.memory_mode, config.min_memory_mb, config.max_memory_mb)?;
    if !(512..=65536).contains(&config.max_memory_mb) {
        return Err("最大内存需要在 512–65536 MB 之间".into());
    }
    if !(1..=16).contains(&config.download_concurrency) {
        return Err("下载并发需要在 1–16 之间".into());
    }
    if config.jvm_arguments.len() > 8192 || config.jvm_arguments.contains(['\0', '\r', '\n']) {
        return Err("JVM 参数过长或包含非法字符".into());
    }
    if !config.microsoft_client_id.trim().is_empty()
        && uuid::Uuid::parse_str(config.microsoft_client_id.trim()).is_err()
    {
        return Err("Microsoft Client ID 应为应用注册获得的 UUID".into());
    }
    if config.download_limit_kib > 1024 * 1024
        || !(320..=16384).contains(&config.screen_width)
        || !(240..=16384).contains(&config.screen_height)
    {
        return Err("限速或窗口尺寸超出范围".into());
    }
    if !["official", "auto", "bmclapi"].contains(&config.download_source.as_str()) {
        return Err("下载源无效".into());
    }
    if config.assistant_base_url.chars().any(char::is_control) {
        return Err(crate::errors::assistant::ASSISTANT_INVALID_BASE_URL.into());
    }
    config.assistant_base_url = config.assistant_base_url.trim().to_owned();
    config.assistant_model = config.assistant_model.trim().to_owned();
    Ok(())
}

pub(crate) fn validate_rebased_config(
    state: &LauncherState,
    config: &mut Config,
    previous: &Config,
) -> Result<(), String> {
    config.game_directory = config.game_directory.trim().to_owned();
    for folder in &mut config.game_folders {
        folder.path = folder.path.trim().to_owned();
        folder.label = folder.label.trim().to_owned();
    }
    config.normalize_game_folders();
    if crate::path_grants::game_folder_roots_changed(
        &previous.game_folder_roots(),
        &config.game_folder_roots(),
    ) {
        crate::path_grants::validate_game_folder_layout(
            &config.game_folder_roots(),
            &state.data_dir,
        )
        .map_err(|error| error.detail.unwrap_or(error.code))?;
    }
    prepare_config_for_save(config, false)?;
    crate::assistant::profiles::merge_settings(&state.data_dir, previous, config)?;
    crate::assistant::validate_config(config)?;
    crate::network::forget_stale_credentials(&state.data_dir, previous, config)
        .map_err(|error| error.code().to_owned())?;
    Ok(())
}

pub(crate) fn save_config_candidate(
    state: &LauncherState,
    mut config: Config,
    approved_against: Option<&Config>,
    preserve_appearance: bool,
    preset_settings: Option<&serde_json::Map<String, Value>>,
) -> Result<Config, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后修改配置")?;
    if preset_settings.is_none() {
        config.game_directory = config.game_directory.trim().to_owned();
        for folder in &mut config.game_folders {
            folder.path = folder.path.trim().to_owned();
            folder.label = folder.label.trim().to_owned();
        }
        config.normalize_game_folders();
        // Nested folders and the launcher data directory can never be game roots.
        // A profile that already had one can still save unrelated settings; the
        // rule is enforced whenever the folder list changes.
        let folder_list_changed = {
            let previous = match approved_against {
                Some(previous) => previous.clone(),
                None => state.snapshot()?.config,
            };
            crate::path_grants::game_folder_roots_changed(
                &previous.game_folder_roots(),
                &config.game_folder_roots(),
            )
        };
        if folder_list_changed {
            crate::path_grants::validate_game_folder_layout(
                &config.game_folder_roots(),
                &state.data_dir,
            )
            .map_err(|error| error.detail.unwrap_or(error.code))?;
        }
        prepare_config_for_save(&mut config, preserve_appearance)?;
        crate::assistant::profiles::merge_settings(&state.data_dir, &state.snapshot()?.config, &mut config)?;
        crate::assistant::validate_config(&config)?;
        // The operation lock keeps the saved proxy address as read here.
        crate::network::forget_stale_credentials(&state.data_dir, &state.snapshot()?.config, &config)
            .map_err(|error| error.code().to_owned())?;
    }
    #[cfg(test)]
    if preset_settings.is_some() {
        if let Some(hook) = PRESET_BEFORE_UPDATE_HOOK.with(|slot| slot.borrow_mut().take()) {
            hook();
        }
    }
    let mut replaced = None;
    let saved = state.update(|data| {
        if let Some(settings) = preset_settings {
            // Apply under the final state lock on top of the latest saved
            // config so changes made while an import ran are not reverted.
            let mut latest = data.config.clone();
            apply_preset_settings(&mut latest, settings)?;
            validate_rebased_config(state, &mut latest, &data.config)?;
            config = latest;
        }
        if let Some(approved) = approved_against {
            let approval_current = if preserve_appearance {
                approved.game_directory == data.config.game_directory
                    && approved.game_folders == data.config.game_folders
                    && approved.java_path == data.config.java_path
            } else {
                crate::path_grants::approved_config_is_current(approved, &data.config)
            };
            if !approval_current {
                return Err(crate::errors::STORAGE_STATE_CHANGED.into());
            }
        }
        if preserve_appearance {
            // An appearance save can interleave after the native path dialog.
            keep_saved_appearance(&mut config, &data.config);
        }
        // Only set_launcher_update_preferences changes these: it waits for a
        // running update download and clears a check made with another source or channel.
        config.check_for_updates = data.config.check_for_updates;
        config.update_source.clone_from(&data.config.update_source);
        config.update_channel.clone_from(&data.config.update_channel);
        // Only set_tour_completed changes this: a Settings page opened before
        // the tour ended, or an imported preset, must not bring it back.
        config.tour_completed = data.config.tour_completed;
        config.tour_version.clone_from(&data.config.tour_version);
        // Only the UI that displayed the first-use notice can acknowledge it.
        config.patched_lwjgl_notice_shown = data.config.patched_lwjgl_notice_shown;
        let previous = approved_against.unwrap_or(&data.config);
        if previous.jvm_arguments != data.config.jvm_arguments && config.jvm_arguments == previous.jvm_arguments {
            return Err(crate::errors::STORAGE_STATE_CHANGED.into());
        }
        crate::memory::validate_changed_heap_arguments(&previous.jvm_arguments, &config.jvm_arguments)?;
        // Re-checked under the state lock: an instance may have changed since the command looked.
        if !crate::network::instances_blocking_tls(&config, &data.instances)
            .map_err(|error| error.code().to_owned())?
            .is_empty()
        {
            return Err(crate::errors::network::Error::TlsInheritance.code().to_owned());
        }
        if data.config.use_patched_lwjgl && !config.use_patched_lwjgl {
            // An older game may still exit after the player switches the setting back on.
            data.patched_lwjgl_generation = data.patched_lwjgl_generation.wrapping_add(1);
            for instance in &mut data.instances {
                instance.failed_patched_lwjgl_sha256 = None;
            }
        }
        replaced = Some(std::mem::replace(&mut data.config, config.clone()));
        Ok(config)
    })?;
    // Only once the new address is saved: a failed save keeps the old one in
    // use, and it needs its password.
    if let Some(previous) = replaced {
        if crate::network::forget_abandoned_credentials(&state.data_dir, &previous, &saved).is_err() {
            eprintln!("[voxelight/network] the credentials of the previous proxy address could not be deleted");
        }
    }
    // Game-setting saves own operation; publish rate only from durable state.
    state.control.set_limit(saved.download_limit_kib);
    state.control.set_concurrency(saved.download_concurrency);
    Ok(saved)
}

pub(crate) fn validate_visual_preferences(config: &Config) -> Result<(), String> {
    validate_default_skin(&config.default_skin)?;
    if !["dark", "light", "system"].contains(&config.theme.as_str()) {
        return Err("不支持的主题".into());
    }

    if !config.accent_color.starts_with('#')
        || config.accent_color.len() != 7
        || !config.accent_color[1..]
            .bytes()
            .all(|c| c.is_ascii_hexdigit())
    {
        return Err("强调色需要为 #RRGGBB".into());
    }
    if !["lite", "full"].contains(&config.effects.as_str()) {
        return Err("特效级别仅支持精简或完全".into());
    }
    if !["voxelight", "system", "custom"].contains(&config.accent_source.as_str()) {
        return Err("强调色来源无效".into());
    }
    if ![
        "system", "zh-CN", "zh-TW", "en-US", "ja-JP", "ko-KR", "ru-RU", "es-ES",
    ]
    .contains(&config.language.as_str())
    {
        return Err("暂不支持所选界面语言".into());
    }
    if config.ambient_light_intensity > 100 {
        return Err("环境光强度需要在 0–100 之间".into());
    }
    if config.background_blur > 24 {
        return Err("背景模糊需要在 0–24 之间".into());
    }
    if config.background_dim > 80 {
        return Err("背景压暗需要在 0–80 之间".into());
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    pub(crate) static PRESET_BEFORE_UPDATE_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

/// Tells a field set to null from one the patch leaves alone.
pub(crate) fn named<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(value: D) -> Result<Option<Option<T>>, D::Error> {
    serde::Deserialize::deserialize(value).map(Some)
}

// New settings stay local until they are known to be portable.
pub(crate) fn portable_setting(name: &str) -> bool {
    matches!(name,
        "maxMemoryMb" | "memoryMode" | "minMemoryMb" | "versionIsolation" | "javaAutoDownload"
        | "downloadConcurrency" | "downloadLimitKib" | "downloadSource" | "screenWidth" | "screenHeight"
        | "theme" | "language" | "accentColor" | "accentSource" | "effects" | "worldScene"
        | "worldMaterial" | "soundEnabled" | "notificationsEnabled" | "ambientLightEnabled" | "ambientLightIntensity"
        | "backgroundBlur" | "backgroundDim" | "backgroundDrift" | "backgroundWorld" | "defaultSkin"
    )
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
