use crate::{
    client_id::builtin_client_id,
    errors::{expected, AppResult},
    minecraft,
    models::*,
    storage::{offline_uuid, safe_join, valid_username, validate_id, LauncherState},
};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

type Shared<'a> = State<'a, Arc<LauncherState>>;

/// Visible instances of the active game folder. Legacy managed records have no
/// game folder and stay visible everywhere, as before.
pub(crate) fn active_folder_instances(data: &Persisted) -> Vec<Instance> {
    crate::instances::visible_instances(data)
        .into_iter()
        .filter(|instance| {
            instance.game_folder.is_empty()
                || crate::models::same_game_folder_path(
                    &instance.game_folder,
                    &data.config.game_directory,
                )
        })
        .collect()
}

#[tauri::command]
pub async fn bootstrap(state: Shared<'_>, request_id: Option<String>) -> Result<Value, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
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
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&scan_state);
        crate::instances::recover_pending_conversions(&scan_state);
        let report = crate::instances::sync_version_instances_reporting(&scan_state);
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

#[tauri::command]
pub fn get_config(state: Shared<'_>) -> Result<Config, String> {
    Ok(state.snapshot()?.config.with_folder_availability())
}

fn validate_default_skin(skin: &str) -> Result<(), String> {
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

fn mark_patched_lwjgl_notice_shown_inner(state: &LauncherState) -> Result<Config, String> {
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
fn reject_inherited_tls(config: &Config, instances: &[crate::models::Instance]) -> AppResult<()> {
    let names = crate::network::instances_blocking_tls(config, instances)?;
    if names.is_empty() {
        return Ok(());
    }
    Err(crate::errors::AppError::new("proxy.tlsInheritanceInstances").with_param("instances", names.join("、")))
}

/// Tells a field set to null from one the patch leaves alone.
fn named<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(value: D) -> Result<Option<Option<T>>, D::Error> {
    serde::Deserialize::deserialize(value).map(Some)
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
    weather_place: Option<Option<crate::weather::WeatherPlace>>,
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

fn save_appearance_config_inner(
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

fn keep_saved_appearance(config: &mut Config, saved: &Config) {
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

fn save_approved_config_with_scope(state: &LauncherState, config: Config, approved_against: Option<&Config>, preserve_appearance: bool) -> Result<Config, String> {
    save_config_candidate(state, config, approved_against, preserve_appearance, None)
}

pub(crate) fn save_imported_preset_settings(
    state: &LauncherState,
    settings: &serde_json::Map<String, Value>,
) -> Result<Config, String> {
    let mut config = state.snapshot()?.config;
    crate::appearance::apply_preset_settings(&mut config, settings)?;
    save_config_candidate(state, config, None, false, Some(settings))
}

fn prepare_config_for_save(config: &mut Config, preserve_appearance: bool) -> Result<(), String> {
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

fn validate_rebased_config(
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

#[cfg(test)]
thread_local! {
    pub(crate) static PRESET_BEFORE_UPDATE_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        std::cell::RefCell::new(None);
}

fn save_config_candidate(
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
            crate::appearance::apply_preset_settings(&mut latest, settings)?;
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

fn validate_visual_preferences(config: &Config) -> Result<(), String> {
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

#[tauri::command]
pub async fn list_versions(state: Shared<'_>, request_id: Option<String>) -> Result<Value, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            minecraft::list_versions(&state).await
        })
        .await
}

#[tauri::command]
pub async fn scan_versions(state: Shared<'_>, request_id: Option<String>) -> Result<Vec<InstalledVersion>, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let scan_state = state.inner().clone();
            let report = tokio::task::spawn_blocking(move || {
                crate::instances::sync_version_instances_reporting(&scan_state)
            })
            .await
            .map_err(|error| format!("扫描实例文件夹失败：{error}"))??;
            Ok(report.active_versions)
        })
        .await
}

/// Switch the active game folder. The renderer may only select a folder that is
/// already configured, so this never turns a typed path into a trusted root.
#[tauri::command]
pub fn set_active_game_folder(state: Shared<'_>, path: String) -> AppResult<Config> {
    set_active_game_folder_inner(&state, &path).map(Config::with_folder_availability).map_err(expected)
}

pub(crate) fn set_active_game_folder_inner(
    state: &LauncherState,
    path: &str,
) -> Result<Config, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err(crate::errors::GAME_FOLDER_NOT_FOUND.into());
    }
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后切换游戏目录")?;
    let saved = state.update(|data| {
        data.config.normalize_game_folders();
        if !data
            .config
            .game_folders
            .iter()
            .any(|folder| crate::models::same_game_folder_path(&folder.path, path))
        {
            return Err(crate::errors::GAME_FOLDER_NOT_FOUND.to_string());
        }
        data.config.game_directory = path.to_owned();
        data.config.normalize_game_folders();
        Ok(data.config.clone())
    })?;
    Ok(saved)
}

/// Open one configured game folder without making it the active folder.
#[tauri::command]
pub async fn open_game_folder(
    app: AppHandle,
    state: Shared<'_>,
    path: String,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let directory = game_folder_to_open(&state.snapshot()?.config, &path).map_err(expected)?;
            app.opener()
                .open_path(crate::storage::display_profile_path(&directory), None::<&str>)
                .map_err(|error| {
                    eprintln!("[voxelight/game-folders] could not open {}: {error}", directory.display());
                    expected(format!(
                        "{}{}",
                        crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX,
                        crate::errors::GAME_FOLDER_OPEN_FAILED
                    ))
                })
        })
        .await
}

/// The configured folder `path` names, ready to open. A failure carries a
/// reason code the interface translates, never system text.
fn game_folder_to_open(config: &Config, path: &str) -> Result<PathBuf, String> {
    if !config
        .game_folders
        .iter()
        .any(|folder| crate::models::same_game_folder_path(&folder.path, path))
    {
        return Err(crate::errors::GAME_FOLDER_NOT_FOUND.into());
    }
    crate::processes::configured_game_root(Path::new(path)).map_err(|error| {
        eprintln!("[voxelight/game-folders] unusable folder {path}: {error}");
        format!(
            "{}{}",
            crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX,
            crate::errors::GAME_FOLDER_INVALID_PATH
        )
    })
}

/// One rail row's instance count. Bootstrap only returns the active folder's
/// instances, so the folder list asks for the numbers it cannot derive.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameFolderCount {
    pub path: String,
    pub available: bool,
    pub instances: usize,
}

#[tauri::command]
pub fn list_game_folder_counts(state: Shared<'_>) -> AppResult<Vec<GameFolderCount>> {
    list_game_folder_counts_inner(state.inner().as_ref())
}

pub(crate) fn list_game_folder_counts_inner(
    state: &LauncherState,
) -> AppResult<Vec<GameFolderCount>> {
    let data = state.snapshot()?;
    let visible = crate::instances::visible_instances(&data);
    let config = data.config.with_folder_availability();
    Ok(config
        .game_folders
        .iter()
        .map(|folder| {
            let current = crate::models::same_game_folder_path(
                &folder.path,
                &config.game_directory,
            );
            let instances = visible
                .iter()
                .filter(|instance| {
                    if instance.game_folder.is_empty() {
                        // A legacy record belongs to the folder that is open.
                        current
                    } else {
                        crate::models::same_game_folder_path(
                            &instance.game_folder,
                            &folder.path,
                        )
                    }
                })
                .count();
            GameFolderCount {
                path: folder.path.clone(),
                available: folder.available,
                instances,
            }
        })
        .collect())
}

/// Voxelight's own files inside a game folder. Game data, worlds, profiles and
/// other launchers' files are never in this list.
const GAME_FOLDER_SETTINGS_FILES: &[&str] = &["icon.png", "icon.jpg", "icon.webp"];
const GAME_FOLDER_SETTINGS_DIRECTORY: &str = ".voxelight-icon";

/// Older callers omit nextActive and save the folder list separately.
///
/// Deletes only:
/// - `versions/<instance>/.voxelight-icon/{icon.png,icon.jpg,icon.webp}` that
///   Voxelight copied from a modpack;
/// - the matching custom icon files under the launcher's `instance-icons`
///   directory;
/// - the folder's instance records and, when nextActive is supplied, its
///   entry in the configured folder list.
///
/// The folder itself, `versions/`, profiles, worlds, mods, staging and cache
/// directories are left untouched.
#[tauri::command]
pub async fn remove_game_folder_settings(
    state: Shared<'_>,
    path: String,
    next_active: Option<String>,
    request_id: Option<String>,
) -> AppResult<Value> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let state = state.inner().clone();
            tokio::task::spawn_blocking(move || remove_game_folder_settings_inner(&state, &path, next_active.as_deref()))
                .await
                .map_err(|error| expected(format!("清理游戏文件夹设置失败：{error}")))?
                .map_err(expected)
        })
        .await
}

fn remove_game_folder_settings_inner(
    state: &Arc<LauncherState>,
    path: &str,
    next_active: Option<&str>,
) -> Result<Value, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后清理游戏文件夹设置".to_owned())?;
    let (root, instances) = state.update(|data| {
        let config = &mut data.config;
        let path = config.game_folders.iter()
            .find(|folder| same_game_folder_path(&folder.path, path))
            .ok_or(crate::errors::GAME_FOLDER_NOT_FOUND)?.path.clone();
        let root = PathBuf::from(&path);
        if !root.is_absolute() {
            return Err(crate::errors::GAME_FOLDER_NOT_FOUND.into());
        }
        if let Some(next) = next_active {
            config.game_folders.retain(|folder| !same_game_folder_path(&folder.path, &path));
            let successor = config.game_folders.iter()
                .find(|folder| same_game_folder_path(&folder.path, next))
                .ok_or(crate::errors::GAME_FOLDER_NOT_FOUND)?;
            if same_game_folder_path(&config.game_directory, &path) {
                config.game_directory.clone_from(&successor.path);
            }
            config.normalize_game_folders();
        }
        let instances = data.instances.extract_if(.., |instance| {
            !instance.game_folder.is_empty() && same_game_folder_path(&instance.game_folder, &path)
        }).collect::<Vec<_>>();
        for instance in &instances {
            crate::instances::require_no_pending_restore_for(state, instance)?;
        }
        Ok((root, instances))
    })?;

    let mut deleted = Vec::new();
    let versions = root.join("versions");
    if let Ok(entries) = std::fs::read_dir(&versions) {
        for entry in entries.flatten() {
            let icon_dir = entry.path().join(GAME_FOLDER_SETTINGS_DIRECTORY);
            let Ok(metadata) = std::fs::symlink_metadata(&icon_dir) else {
                continue;
            };
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            for name in GAME_FOLDER_SETTINGS_FILES {
                let icon = icon_dir.join(name);
                let Ok(file) = std::fs::symlink_metadata(&icon) else {
                    continue;
                };
                if !file.is_file() || file.file_type().is_symlink() {
                    continue;
                }
                match std::fs::remove_file(&icon) {
                    Ok(()) => deleted.push(icon.to_string_lossy().into_owned()),
                    Err(error) => eprintln!("[voxelight/game-folders] could not remove {}: {error}", icon.display()),
                }
            }
            // The directory is Voxelight's; remove it only once its known
            // files are gone and nothing the user put there remains.
            let _ = std::fs::remove_dir(&icon_dir);
        }
    }

    let icon_root = state.data_dir.join("instance-icons");
    for instance in &instances {
        let Some(icon) = instance.icon_path.as_deref() else {
            continue;
        };
        if !matches!(crate::instances::icon_is_referenced(state, icon), Ok(false)) {
            continue;
        }
        let icon = Path::new(icon);
        if icon.parent() != Some(icon_root.as_path()) {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(icon) else {
            continue;
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            continue;
        }
        match std::fs::remove_file(icon) {
            Ok(()) => deleted.push(icon.to_string_lossy().into_owned()),
            Err(error) => eprintln!("[voxelight/game-folders] could not remove {}: {error}", icon.display()),
        }
    }
    let removed = instances.len();
    Ok(json!({ "deleted": deleted, "instances": removed }))
}

#[tauri::command]
pub async fn detect_java(state: Shared<'_>) -> Result<Vec<JavaRuntime>, String> {
    Ok(minecraft::detect_java(&state.snapshot()?.config, &state.data_dir).await)
}

#[cfg(test)]
fn installed_loader(config: &Config, version_id: &str) -> (String, String) {
    let Ok(root) = crate::processes::configured_game_root(Path::new(&config.game_directory)) else {
        return ("vanilla".into(), String::new());
    };
    crate::resources::loader_context(&root, version_id)
}

#[tauri::command]
pub fn create_instance(
    state: Shared<'_>,
    name: String,
    version_id: String,
) -> Result<Instance, String> {
    create_instance_inner(&state, name, version_id)
}

/// The assistant and MCP create entry point. It promotes an installed version
/// profile into `versions/<name>/` exactly like the window's create flow.
pub(crate) fn create_instance_inner(
    state: &LauncherState,
    name: String,
    version_id: String,
) -> Result<Instance, String> {
    let name = validate_instance_name(&name)?;
    create_instance_from_version_inner(state, Some(name), version_id)
}

/// `create_instance_inner` for a caller that already holds the operation lock
/// (the Lumen and MCP tool queues for it before checking its permission
/// again). The lock is not reentrant, so taking it here would always fail.
pub(crate) fn create_instance_locked(
    state: &LauncherState,
    name: String,
    version_id: String,
) -> Result<Instance, String> {
    let name = validate_instance_name(&name)?;
    create_instance_from_version_impl(state, Some(name), version_id, None)
}

pub(crate) fn validate_instance_name(name: &str) -> Result<String, String> {
    let name = name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err("实例名需要为 1–80 个可显示字符".into());
    }
    Ok(name)
}

const MAX_FOLDER_CHARS: usize = 64;
const MAX_FOLDER_BYTES: usize = crate::storage::MAX_ID_BYTES - ".json".len();

/// The folder name must also fit the matching profile filename.
pub(crate) fn validate_version_folder_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.contains(';') || name.len() > MAX_FOLDER_BYTES || name.chars().count() > MAX_FOLDER_CHARS {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_INVALID.into());
    }
    validate_id(name).map_err(|_| crate::errors::INSTANCE_FOLDER_NAME_INVALID.to_owned())?;
    Ok(name.to_owned())
}

/// Shared by every path that creates a `versions/<folder>`: a named instance
/// with an official id and a different base stops the launch resolver's chain.
pub(crate) fn official_version_name(
    state: &LauncherState,
    config: &Config,
    name: &str,
) -> bool {
    minecraft::cached_official_version_ids(state, &config.download_source).contains(name)
}

/// Copy, conversion and imports may not create a folder whose name is an
/// official Minecraft version. The create paths keep their narrower rule so a
/// vanilla install may still use the id the installer is creating.
pub(crate) fn require_non_official_folder_name(
    state: &LauncherState,
    config: &Config,
    name: &str,
) -> Result<(), String> {
    if official_version_name(state, config, name) {
        Err(crate::errors::INSTANCE_OFFICIAL_NAME.into())
    } else {
        Ok(())
    }
}

pub(crate) fn folder_name_taken(root: &Path, name: &str) -> bool {
    let Ok(versions) = safe_join(root, "versions") else {
        return true;
    };
    let Ok(entries) = std::fs::read_dir(versions) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case(name)
    })
}

fn default_loader_label(loader: &str) -> &'static str {
    match loader {
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        "optifine" => "OptiFine",
        _ => "",
    }
}

pub(crate) fn default_instance_name(
    root: &Path,
    game_version: &str,
    loader: &str,
) -> String {
    let label = default_loader_label(loader);
    let base = if label.is_empty() {
        game_version.to_owned()
    } else {
        format!("{game_version}-{label}")
    };
    unique_version_folder_name(root, &base, "instance")
}

/// The profile value for a standard instance folder: a child of the official
/// vanilla version, as PCL and HMCL write. Loader metadata (libraries, main
/// class, arguments) is copied from the installed loader profile.
pub(crate) fn instance_profile_value(
    root: &Path,
    name: &str,
    game_version: &str,
    installed_id: &str,
    loader: &str,
) -> Result<Value, String> {
    let vanilla = || json!({ "id": name, "inheritsFrom": game_version });
    if installed_id == game_version {
        return Ok(vanilla());
    }
    let path = safe_join(root, &format!("versions/{installed_id}/{installed_id}.json"))?;
    let installed = std::fs::read(&path)
        .map_err(|error| format!("无法读取加载器配置：{error}"))
        .and_then(|bytes| {
            serde_json::from_slice::<Value>(&bytes).map_err(|error| format!("加载器配置无效：{error}"))
        });
    let normalized = installed.clone().map(crate::merged_profile::normalized).unwrap_or_default();
    // A complete version already holds the vanilla arguments. The new folder
    // continues that version instead of adding them a second time.
    if crate::merged_profile::is_complete(&normalized) {
        return Ok(json!({ "id": name, "inheritsFrom": installed_id }));
    }
    if loader == "vanilla" {
        return Ok(vanilla());
    }
    let mut profile = installed?;
    // A child of a loader version has the loader only through that parent.
    let parent = crate::merged_profile::parent(&normalized, installed_id).unwrap_or(game_version);
    if let Some(object) = profile.as_object_mut() {
        object.insert("id".into(), json!(name));
        object.insert("inheritsFrom".into(), json!(parent));
        object.remove("jar");
    }
    Ok(profile)
}

/// Write `versions/<name>/<name>.json` under `directory`. `root` is the game
/// folder used for the ownership key, which may differ while a pack is staged.
pub(crate) fn write_instance_profile_at(
    state: &LauncherState,
    root: &Path,
    directory: &Path,
    name: &str,
    game_version: &str,
    installed_id: &str,
    loader: &str,
) -> Result<(), String> {
    let profile = instance_profile_value(root, name, game_version, installed_id, loader)?;
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|error| error.to_string())?;
    write_instance_profile_bytes(directory, name, &bytes)?;
    let ownership_path = safe_join(&safe_join(root, &format!("versions/{name}"))?, &format!("{name}.json"))?;
    crate::instances::remember_owned_profile(state, &ownership_path, &bytes)
}

pub(crate) fn write_instance_profile_bytes(
    directory: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let path = safe_join(directory, &format!("{name}.json"))?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("无法写入实例版本配置：{error}"))?;
    use std::io::Write;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("无法写入实例版本配置：{error}"))
}

/// Write the profile that makes `<root>/versions/<name>/` a launchable child of
/// the official vanilla version, as PCL and HMCL do. The folder and file are
/// created exclusively and the file's hash is recorded so later launches can
/// trust it.
pub(crate) fn write_instance_profile(    state: &LauncherState,
    root: &Path,
    name: &str,
    game_version: &str,
    installed_id: &str,
    loader: &str,
) -> Result<(), String> {
    crate::instances::require_version_available(state, root, name)?;
    let directory = safe_join(root, &format!("versions/{name}"))?;
    std::fs::create_dir(&directory)
        .map_err(|error| format!("无法创建实例文件夹（同名文件夹已存在？）：{error}"))?;
    write_instance_profile_at(
        state,
        root,
        &directory,
        name,
        game_version,
        installed_id,
        loader,
    )
}

#[cfg(test)]
pub(crate) fn rewrite_version_folder_profile(
    state: &LauncherState,
    instance: &Instance,
    installed_id: &str,
    loader: &str,
) -> Result<String, String> {
    rewrite_version_folder_profile_with(state, instance, installed_id, loader, |_, _, _| Ok(()), |path, bytes| {
        crate::instances::remember_owned_profile(state, path, bytes)?;
        Ok(instance.version_id.clone())
    })
}

/// The owner hash and registration must commit together after the live rename.
pub(crate) fn rewrite_version_folder_profile_with<T>(
    state: &LauncherState,
    instance: &Instance,
    installed_id: &str,
    loader: &str,
    prepare: impl FnOnce(&Path, &[u8], &[u8]) -> Result<(), String>,
    commit: impl FnOnce(&Path, &[u8]) -> Result<T, String>,
) -> Result<T, String> {
    let config = state.snapshot()?.config;
    let root = crate::processes::configured_game_root(Path::new(&instance.game_folder))
        .or_else(|_| crate::processes::configured_game_root(Path::new(&config.game_directory)))?;
    let folder = &instance.version_id;
    let profile = version_folder_profile_value(state, &root, folder, installed_id, loader)?;
    replace_version_folder_profile(&root, folder, &profile, prepare, commit)
}

/// Write the loader's own parts of `installed_id` into an instance that already
/// runs that build: its libraries. Arguments and everything else stay. `None`
/// when the instance has them all, and nothing is written.
pub(crate) fn refresh_loader_libraries(
    state: &LauncherState,
    root: &Path,
    instance: &Instance,
    installed_id: &str,
    loader: &str,
) -> Result<Option<Value>, String> {
    let folder = &instance.version_id;
    let installed = version_folder_profile_value(state, root, folder, installed_id, loader)?;
    let path = safe_join(root, &format!("versions/{folder}/{folder}.json"))?;
    let mut profile = crate::minecraft::parse_json(&crate::minecraft::read_local_profile(&path, folder)?)?;
    let before = profile.clone();
    if let (Some(own), Some(fresh)) = (profile["libraries"].as_array_mut(), installed["libraries"].as_array()) {
        // Old profiles list a JAR and its natives under one name.
        let named = |list: &[Value], name: &Value| list.iter().filter(|entry| entry["name"] == *name).cloned().collect::<Vec<_>>();
        for library in fresh {
            let name = &library["name"];
            let wanted = named(fresh, name);
            if named(own, name) != wanted {
                let at = own.iter().position(|entry| entry["name"] == *name).unwrap_or(own.len());
                own.retain(|entry| entry["name"] != *name);
                own.splice(at..at, wanted);
            }
        }
    }
    Ok((profile != before).then_some(profile))
}

pub(crate) fn replace_version_folder_profile<T>(
    root: &Path,
    folder: &str,
    profile: &Value,
    prepare: impl FnOnce(&Path, &[u8], &[u8]) -> Result<(), String>,
    commit: impl FnOnce(&Path, &[u8]) -> Result<T, String>,
) -> Result<T, String> {
    validate_version_folder_name(folder)?;
    require_child_version(root, folder)?;
    replace_checked_profile(root, folder, profile, None, prepare, commit)
}

#[path = "standalone_fabric.rs"]
pub(crate) mod standalone_fabric;

fn replace_checked_profile<T>(
    root: &Path,
    folder: &str,
    profile: &Value,
    expected: Option<&str>,
    prepare: impl FnOnce(&Path, &[u8], &[u8]) -> Result<(), String>,
    commit: impl FnOnce(&Path, &[u8]) -> Result<T, String>,
) -> Result<T, String> {
    let directory = safe_join(root, &format!("versions/{folder}"))?;
    let path = safe_join(&directory, &format!("{folder}.json"))?;
    let existing = std::fs::read(&path).map_err(|error| format!("无法读取实例版本配置：{error}"))?;
    if expected.is_some_and(|hash| crate::instances::sha256_bytes(&existing) != hash) {
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    let current: Value = serde_json::from_slice(&existing)
        .map_err(|error| format!("实例版本配置无效：{error}"))?;
    if !current["id"].as_str().is_some_and(|id| crate::instances::same_version_folder(root, id, folder)) {
        return Err("实例版本配置的 ID 与其文件夹不一致，已保留原文件".into());
    }
    let bytes = serde_json::to_vec_pretty(profile).map_err(|error| error.to_string())?;
    prepare(&path, &existing, &bytes)?;
    if expected.is_some() && std::fs::read(&path).ok().as_ref() != Some(&existing) {
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    replace_profile_bytes(&directory, folder, &bytes)?;
    commit(&path, &bytes).map_err(|error| {
        let rollback = match std::fs::read(&path) {
            Ok(live) if live == existing => Ok(()),
            Ok(live) if live == bytes => replace_profile_bytes(&directory, folder, &existing),
            Ok(_) => Err(crate::errors::STORAGE_STATE_CHANGED.to_owned()),
            Err(read) => Err(read.to_string()),
        };
        match rollback {
            Ok(()) => error,
            Err(reason) => format!("{}{reason}（{error}）", crate::errors::LOADER_ROLLBACK_FAILED_PREFIX),
        }
    })
}

/// Rewrite a version folder's profile inside a staging copy. No backup is
/// written there: the copied folder either publishes with this profile in the
/// expected file list or the whole stage is discarded.
pub(crate) fn rewrite_version_folder_profile_at(
    state: &LauncherState,
    instance: &Instance,
    directory: &Path,
    installed_id: &str,
    loader: &str,
) -> Result<String, String> {
    let folder = instance.version_id.clone();
    validate_version_folder_name(&folder)?;
    let config = state.snapshot()?.config;
    let root = crate::processes::configured_game_root(Path::new(&instance.game_folder))
        .or_else(|_| crate::processes::configured_game_root(Path::new(&config.game_directory)))?;
    let profile = version_folder_profile_value(state, &root, &folder, installed_id, loader)?;
    write_version_folder_profile_at(state, &root, directory, &folder, &profile)?;
    Ok(folder)
}

fn version_folder_profile_value(
    state: &LauncherState,
    root: &Path,
    folder: &str,
    installed_id: &str,
    loader: &str,
) -> Result<Value, String> {
    let base = crate::resources::version_context_for(state, root, installed_id)
        .map(|(base, _)| base)
        .unwrap_or_else(|_| installed_id.to_owned());
    require_own_version_profile(state, root, folder, &base)?;
    instance_profile_value(root, folder, &base, installed_id, loader)
}

/// A loader switch rewrites `versions/<folder>/<folder>.json` in place, which
/// is only safe for an instance's own profile. It is refused for an official
/// version id (the vanilla profile every instance of that version inherits), a
/// profile whose base is the folder itself (a complete standalone profile; the
/// rewrite would make it inherit from itself) and a folder that other version
/// folders or managed instances inherit from. It is also refused for a loader
/// installer's own folder (see `loader_installer_folder`).
pub(crate) fn require_own_version_profile(
    state: &LauncherState,
    root: &Path,
    folder: &str,
    base: &str,
) -> Result<(), String> {
    let data = state.snapshot()?;
    if base.eq_ignore_ascii_case(folder)
        || official_version_name(state, &data.config, folder)
        || !dependant_names(&data, root, folder)?.is_empty()
    {
        return Err(crate::errors::INSTANCE_LOADER_SWITCH_SHARED.into());
    }
    if loader_installer_folder(&data, root, folder) {
        return Err(crate::errors::INSTANCE_LOADER_SWITCH_INSTALLER_FOLDER.into());
    }
    Ok(())
}

/// Whether `versions/<folder>/` is the output of a loader installer, such as
/// `fabric-loader-0.16.9-1.21.1` installed from Downloads. The next install of
/// that loader, which every create or import with it runs, rewrites
/// `<folder>.json` without a backup, so a loader switched in place there would
/// silently launch the old loader again. Such a folder is named the way the
/// Fabric, Quilt, Forge, NeoForge and OptiFine installers name what they
/// install; a profile Voxelight's own installer wrote also counts when the
/// folder name carries its loader version and Voxelight did not write it as
/// an instance's own profile.
pub(crate) fn loader_installer_folder(data: &Persisted, root: &Path, folder: &str) -> bool {
    if installer_shaped_folder_name(folder) {
        return true;
    }
    let Ok(path) = safe_join(root, &format!("versions/{folder}/{folder}.json")) else {
        return false;
    };
    let Some(profile) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return false;
    };
    let metadata = &profile["launcherMetadata"];
    let loader_version = metadata["loaderVersion"].as_str().unwrap_or_default().to_ascii_lowercase();
    metadata["officialVanillaBase"].is_string()
        && !loader_version.is_empty()
        && folder.to_ascii_lowercase().contains(&loader_version)
        && !crate::instances::profile_is_owned(data, &path)
}

/// The version ids the loader installers write: `fabric-loader-<loader>-<mc>`,
/// `quilt-loader-<loader>-<mc>`, `neoforge-21.1.77`, `<mc>-forge-47.2.0` (also
/// the older `1.7.10-Forge10.13.4.1614-1.7.10`) and `<mc>-OptiFine_HD_U_J1`.
/// A default instance name such as `1.21.1-Forge`, `1.21.1-Forge-2` or
/// `1.21.1-OptiFine` carries no loader version and does not match. Those ids
/// are made of version strings only, so a name with a space, such as the
/// default copy name `fabric-loader-0.16.9-1.21.1 Copy`, is never one of them.
fn installer_shaped_folder_name(folder: &str) -> bool {
    if !folder
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._+-".contains(character))
    {
        return false;
    }
    let name = folder.to_ascii_lowercase();
    let starts_with_digit = |text: &str| text.starts_with(|character: char| character.is_ascii_digit());
    if name.starts_with("fabric-loader-") || name.starts_with("quilt-loader-") {
        return true;
    }
    if name.strip_prefix("neoforge-").is_some_and(starts_with_digit) {
        return true;
    }
    let Some((minecraft, rest)) = name.split_once('-') else {
        return false;
    };
    if !starts_with_digit(minecraft) {
        return false;
    }
    if let Some(edition) = rest.strip_prefix("optifine_") {
        return !edition.is_empty();
    }
    rest.strip_prefix("neoforge")
        .or_else(|| rest.strip_prefix("forge"))
        .map(|version| version.strip_prefix('-').unwrap_or(version))
        .is_some_and(|version| starts_with_digit(version) && version.contains('.'))
}

/// The installer always writes to the active game folder.
pub(crate) fn require_active_loader_folder(config: &Config, instance: &Instance) -> Result<(), String> {
    if instance.is_version_folder() && !same_game_folder_path(&instance.game_folder, &config.game_directory) {
        return Err("实例不存在，请刷新实例列表".into());
    }
    Ok(())
}

/// The same refusal for a version-folder instance before its loader switch
/// takes a backup or installs anything. `base` is the Minecraft version the
/// instance resolves to now.
pub(crate) fn require_switchable_instance(
    state: &LauncherState,
    instance: &Instance,
    base: &str,
) -> Result<(), String> {
    if !instance.is_version_folder() {
        return Ok(());
    }
    let config = state.snapshot()?.config;
    require_active_loader_folder(&config, instance)?;
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    require_child_version(&root, &instance.version_id)?;
    require_own_version_profile(state, &root, &instance.version_id, base)
}

/// A complete version holds the only copy of its arguments and libraries, so
/// the generic child writer must never replace it. Standalone Fabric updates
/// edit only known entries in a checked copy of the original profile.
fn require_child_version(root: &Path, folder: &str) -> Result<(), String> {
    match crate::resources::version_context(root, folder) {
        Ok((end, _)) if end.eq_ignore_ascii_case(folder) => Err(crate::errors::INSTANCE_LOADER_SWITCH_SHARED.into()),
        _ => Ok(()),
    }
}

/// Write one profile into a live or staged version folder with a same-volume
/// replace. The old profile is never left beside it as a stray `.backup-*`.
/// Ownership is recorded for the live `<root>/versions/<folder>/<folder>.json`
/// where the profile is published, never for the staging copy's path.
fn write_version_folder_profile_at(
    state: &LauncherState,
    root: &Path,
    directory: &Path,
    folder: &str,
    profile: &Value,
) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(profile).map_err(|error| error.to_string())?;
    replace_profile_bytes(directory, folder, &bytes)?;
    let published = safe_join(&safe_join(root, &format!("versions/{folder}"))?, &format!("{folder}.json"))?;
    crate::instances::remember_owned_profile(state, &published, &bytes)
}

fn replace_profile_bytes(directory: &Path, folder: &str, bytes: &[u8]) -> Result<(), String> {
    let path = safe_join(directory, &format!("{folder}.json"))?;
    let temporary = safe_join(directory, &format!(".profile-{}.tmp", uuid::Uuid::new_v4()))?;
    std::fs::write(&temporary, bytes).map_err(|error| format!("无法写入实例版本配置：{error}"))?;
    if let Err(error) = std::fs::rename(&temporary, &path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("无法更新实例版本配置：{error}"));
    }
    Ok(())
}

/// Turn a pack or instance display name into a safe, unique version folder name.
pub(crate) fn unique_version_folder_name(root: &Path, desired: &str, fallback: &str) -> String {
    unique_version_folder_name_unless(root, desired, fallback, |_| false)
}

/// As `unique_version_folder_name`, also passing over the names `reserved`
/// holds although no folder has them now.
pub(crate) fn unique_version_folder_name_unless(
    root: &Path,
    desired: &str,
    fallback: &str,
    reserved: impl Fn(&str) -> bool,
) -> String {
    let taken = |name: &str| folder_name_taken(root, name) || reserved(name);
    let mut cleaned = [desired, fallback].into_iter().find_map(|name| {
        let mut stem = String::new();
        for mut character in name.trim().chars().take(MAX_FOLDER_CHARS) {
            if character.is_control() || "<>:\"/\\|?*;".contains(character) {
                character = '-';
            }
            if stem.len() + character.len_utf8() > MAX_FOLDER_BYTES {
                break;
            }
            stem.push(character);
        }
        validate_version_folder_name(stem.trim_end_matches(['.', ' '])).ok()
    }).unwrap_or_else(|| "instance".into());
    if !taken(&cleaned) {
        return cleaned;
    }
    for suffix in 2..=999 {
        let suffix = format!("-{suffix}");
        while cleaned.len() + suffix.len() > MAX_FOLDER_BYTES
            || cleaned.chars().count() + suffix.len() > MAX_FOLDER_CHARS
        {
            cleaned.pop();
        }
        let candidate = format!("{cleaned}{suffix}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    uuid::Uuid::new_v4().to_string()
}

#[tauri::command]
pub async fn suggest_instance_name(
    state: Shared<'_>,
    game_version: String,
    loader: String,
) -> AppResult<String> {
    validate_id(&game_version).map_err(expected)?;
    let config = state.snapshot()?.config;
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))
        .map_err(expected)?;
    Ok(default_instance_name(&root, &game_version, &loader))
}

/// Create and install a new instance in `versions/<name>/` with isolation on.
#[tauri::command]
pub async fn create_game_instance(
    app: AppHandle,
    state: Shared<'_>,
    name: Option<String>,
    game_version: String,
    loader: String,
    loader_version: String,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            create_game_instance_inner(&app, &state, name, game_version, loader, loader_version)
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn create_game_instance_inner(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    name: Option<String>,
    game_version: String,
    loader: String,
    loader_version: String,
) -> Result<Instance, String> {
    crate::loaders::refuse_unsupported_build(&loader, &game_version, &loader_version)?;
    let install_state = state.clone();
    let install_version = game_version.clone();
    let install_loader = loader.clone();
    let install = async move {
        if install_loader == "vanilla" {
            let (_, base) = minecraft::install(&install_state, app, &install_version).await?;
            let base_id = base["id"].as_str().filter(|id| !id.is_empty()).unwrap_or(&install_version).to_owned();
            Ok::<_, String>((base_id, install_version, String::new()))
        } else {
            // The loader install checks its destination before fetching the game.
            let installed = crate::loaders::install_loader_inner(
                &install_state,
                app,
                &install_loader,
                &install_version,
                &loader_version,
            )
            .await?;
            Ok((install_version, installed.version_id, installed.loader_version))
        }
    };
    create_game_instance_with(state, name, game_version, loader, install).await
}

/// The downloads-history kind of a create. It has no retry runner.
pub(crate) const CREATE_INSTANCE_TASK_KIND: &str = "instance-create";

/// What `versions/` held before an install, and which version folders were
/// visible instances. A create, import or loader switch hides the loader
/// folder its install produced behind the named instance it publishes, but
/// only a folder that install created: an existing one may be the user's own
/// visible instance or another instance's parent.
#[derive(Default)]
pub(crate) struct LoaderParents {
    known: bool,
    folders: std::collections::HashSet<String>,
    visible: std::collections::HashSet<String>,
    /// For a loader switch: what the instance started with before it.
    pub(crate) loader: Option<crate::instances::EffectiveLoader>,
    pub(crate) standalone: Option<standalone_fabric::Update>,
}

impl LoaderParents {
    /// Taken before the install starts. An unreadable folder or state hides
    /// nothing afterwards.
    pub(crate) fn before_install(state: &LauncherState, root: &Path, game_folder: &str) -> Self {
        let Ok(data) = state.snapshot() else {
            return Self::default();
        };
        let folders = match safe_join(root, "versions").map(std::fs::read_dir) {
            Ok(Ok(entries)) => entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_ascii_lowercase))
                .collect(),
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
            _ => return Self::default(),
        };
        let visible = data
            .instances
            .iter()
            .filter(|instance| {
                instance.is_version_folder()
                    && !instance.hidden
                    && instance.folder_missing_since.is_none()
                    && same_game_folder_path(&instance.game_folder, game_folder)
            })
            .map(|instance| instance.version_id.to_ascii_lowercase())
            .collect();
        Self { known: true, folders, visible, loader: None, standalone: None }
    }

    /// `before_install` for the active game folder, where every install goes.
    pub(crate) fn before_active_install(state: &LauncherState) -> Self {
        let Ok(config) = state.snapshot().map(|data| data.config) else {
            return Self::default();
        };
        match crate::processes::configured_game_root(Path::new(&config.game_directory)) {
            Ok(root) => Self::before_install(state, &root, &config.game_directory),
            Err(_) => Self::default(),
        }
    }

    /// The `derivedFrom` of the instance in `versions/<folder>/` whose install
    /// produced `installed_id`: that id when the install created the folder.
    pub(crate) fn derived_from(&self, installed_id: &str, folder: &str) -> Option<String> {
        let lower = installed_id.to_ascii_lowercase();
        (self.known
            && !installed_id.is_empty()
            && !installed_id.eq_ignore_ascii_case(folder)
            && !self.folders.contains(&lower)
            && !self.visible.contains(&lower))
        .then(|| installed_id.to_owned())
    }

    /// Reinstalling the same parent keeps the existing link.
    pub(crate) fn after_switch(&self, current: &Instance, installed_id: &str) -> Option<String> {
        if !current.is_version_folder() || current.derived_from.as_deref()
            .is_some_and(|parent| parent.eq_ignore_ascii_case(installed_id))
        {
            current.derived_from.clone()
        } else {
            self.derived_from(installed_id, &current.version_id)
        }
    }
}

/// Create a standard instance folder around an install step. Kept separate so
/// a behavioural test can supply the install instead of downloading a game.
pub(crate) async fn create_game_instance_with<F>(
    state: &Arc<LauncherState>,
    name: Option<String>,
    game_version: String,
    loader: String,
    install: F,
) -> Result<Instance, String>
where
    F: std::future::Future<Output = Result<(String, String, String), String>>,
{
    validate_id(&game_version)?;
    if !matches!(loader.as_str(), "vanilla" | "fabric" | "quilt" | "forge" | "neoforge") {
        return Err(crate::errors::INSTANCE_CREATE_UNSUPPORTED_LOADER.into());
    }
    crate::loaders::refuse_unsupported_build(&loader, &game_version, "")?;
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    let config = state.snapshot()?.config;
    let root = minecraft::require_install_root_stopped(state, &config)?;
    let name = match name.filter(|name| !name.trim().is_empty()) {
        Some(name) => validate_version_folder_name(&name)?,
        None => default_instance_name(&root, &game_version, &loader),
    };
    // The install creates versions/<game_version> for vanilla, but only when it
    // does not exist yet. Typing that id while the folder exists must not
    // reinstall over a user's shared instance and silently isolate it.
    let registers_vanilla_folder = loader == "vanilla" && name == game_version;
    crate::instances::require_version_available(state, &root, &name)?;
    if loader != "vanilla" && name == game_version {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    if name != game_version && official_version_name(state, &config, &name) {
        return Err(crate::errors::INSTANCE_OFFICIAL_NAME.into());
    }
    if folder_name_taken(&root, &name) {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    let parents = LoaderParents::before_install(state, &root, &config.game_directory);
    // Not an "install" task: a retry of that kind (also an old row without a
    // payload) reinstalls only the vanilla version and creates no instance.
    // A failed create is started again from the create dialog.
    let task = state.control.begin_with_display(
        CREATE_INSTANCE_TASK_KIND,
        &game_version,
        &format!("创建实例 {name}"),
        &name,
    )?;
    let result = async {
        let (base_id, installed_id, detected_loader_version) = install.await?;
        // The install caches the official manifest; check the name again now
        // that the complete id list is available offline.
        if name != game_version && official_version_name(state, &config, &name) {
            return Err(crate::errors::INSTANCE_OFFICIAL_NAME.into());
        }
        if registers_vanilla_folder {
            crate::instances::require_version_available(state, &root, &name)?;
        } else {
            write_instance_profile(state, &root, &name, &base_id, &installed_id, &loader)?;
        }
        let (detected_loader, detected_version) = if loader == "vanilla" {
            ("vanilla".to_owned(), String::new())
        } else {
            (loader.clone(), detected_loader_version)
        };
        let directory = safe_join(&root, &format!("versions/{name}"))?;
        if !safe_join(&directory, &format!("{name}.json"))?.is_file() {
            return Err("实例版本配置缺失，未登记实例".into());
        }
        // The intermediate loader profile stays on disk for launching. Hide it
        // only when this call created it; an existing folder may be the user's
        // own visible instance (for example the vanilla base of a named create).
        let derived_from = parents.derived_from(&installed_id, &name);
        state.update(|data| {
            if let Some(existing) = data.instances.iter_mut().find(|instance| {
                crate::instances::matches_version_folder(instance, &config.game_directory, &name)
            }) {
                existing.hidden = false;
                existing.folder_missing_since = None;
                existing.version_id.clone_from(&name);
                crate::instances::set_version_directory(existing, &crate::storage::display_profile_path(&directory));
                existing.isolated = true;
                existing.loader = detected_loader;
                existing.loader_version = detected_version;
                existing.derived_from = derived_from;
                existing.issue = None;
                return Ok(existing.clone());
            }
            let id = crate::instances::version_instance_id(&config.game_directory, &name);
            // A stale record with the same identity belongs to a folder that
            // once used this name; replace it instead of duplicating the id.
            data.instances.retain(|instance| instance.id != id);
            let instance = Instance {
                id,
                name: name.clone(),
                version_id: name.clone(),
                game_directory: crate::storage::display_profile_path(&directory),
                created_at: chrono::Utc::now().to_rfc3339(),
                last_played: None,
                category: "normal".into(),
                loader: detected_loader,
                loader_version: detected_version,
                kind: "version".into(),
                game_folder: config.game_directory.clone(),
                isolated: true,
                hidden: false,
                folder_missing_since: None,
                issue: None,
                derived_from,
                ..Default::default()
            };
            data.instances.push(instance.clone());
            Ok(instance)
        })
    }
    .await;
    state.control.finish_with_result(&task, result.as_ref());
    if let Err(error) = &result {
        let line = format!(
            "{} [error] 创建实例失败：{error}\n",
            chrono::Utc::now().to_rfc3339()
        );
        let _ = crate::process_output::append_log(&state.data_dir.join("logs"), &line);
    }
    result
}

/// Promote an already installed profile (for example an imported OptiFine
/// installer) into a standard named instance folder.
#[tauri::command]
pub fn create_instance_from_version(
    state: Shared<'_>,
    name: Option<String>,
    version_id: String,
) -> AppResult<Instance> {
    create_instance_from_version_inner(&state, name, version_id).map_err(expected)
}

pub(crate) fn create_instance_from_version_inner(
    state: &LauncherState,
    name: Option<String>,
    version_id: String,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    create_instance_from_version_impl(state, name, version_id, None)
}

/// The same creation for callers that already hold the operation lock (the
/// resource create path queues for it before installing). `derived_from` is
/// the loader folder the caller's own install created for this instance (see
/// `LoaderParents`); promoting a profile that was already there passes `None`.
pub(crate) fn create_instance_from_version_impl(
    state: &LauncherState,
    name: Option<String>,
    version_id: String,
    derived_from: Option<String>,
) -> Result<Instance, String> {
    validate_id(&version_id)?;
    let config = state.snapshot()?.config;
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    // Creating a new folder from an installed profile only reads the shared
    // versions/ tree. Other instances may keep running; only an operation on
    // the same folder needs its game stopped.
    let (base, loader) = crate::resources::version_context_for(state, &root, &version_id)?;
    let loader = loader.unwrap_or_else(|| "vanilla".into());
    let (_, loader_version) = crate::resources::loader_context_for(state, &root, &version_id);
    let name = match name.filter(|name| !name.trim().is_empty()) {
        Some(name) => validate_version_folder_name(&name)?,
        None => default_instance_name(&root, &base, &loader),
    };
    if name != base {
        require_non_official_folder_name(state, &config, &name)?;
    }
    if folder_name_taken(&root, &name) {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    write_instance_profile(state, &root, &name, &base, &version_id, &loader)?;
    let directory = crate::storage::display_profile_path(
        &safe_join(&root, &format!("versions/{name}"))?,
    );
    let instance = Instance {
        id: crate::instances::version_instance_id(&config.game_directory, &name),
        name: name.clone(),
        version_id: name.clone(),
        game_directory: directory,
        created_at: chrono::Utc::now().to_rfc3339(),
        last_played: None,
        category: "normal".into(),
        loader,
        loader_version,
        kind: "version".into(),
        game_folder: config.game_directory.clone(),
        isolated: true,
        hidden: false,
        folder_missing_since: None,
        issue: None,
        derived_from: derived_from.filter(|parent| !parent.eq_ignore_ascii_case(&name)),
        ..Default::default()
    };
    crate::instances::register_version_instance(state, instance)
}

/// PCL's "copy version": copy the version folder to a new folder, rename the
/// JSON id, and register it as an isolated instance.
#[tauri::command]
pub async fn copy_instance(
    state: Shared<'_>,
    instance_id: String,
    name: Option<String>,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            copy_instance_inner(&state, &instance_id, name.as_deref())
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn copy_instance_inner(
    state: &Arc<LauncherState>,
    instance_id: &str,
    name: Option<&str>,
) -> Result<Instance, String> {
    let _guard = state.operation.lock().await;
    crate::instances::require_no_pending_restore(state, instance_id)?;
    let data = state.snapshot()?;
    let source = data
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .cloned()
        .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
    if !source.is_version_folder() {
        let clone_name = match name.filter(|name| !name.trim().is_empty()) {
            Some(name) => name.to_owned(),
            None => format!("{} Copy", source.name),
        };
        return crate::instances::clone_instance_for_state_locked(state, instance_id.to_owned(), clone_name)
            .await;
    }
    let root = crate::processes::configured_game_root(Path::new(&source.game_folder))
        .or_else(|_| crate::processes::configured_game_root(Path::new(&data.config.game_directory)))?;
    let name = match name.filter(|name| !name.trim().is_empty()) {
        Some(name) => validate_version_folder_name(name)?,
        None => unique_version_folder_name(&root, &format!("{} Copy", source.name), &source.version_id),
    };
    require_non_official_folder_name(state, &data.config, &name)?;
    crate::instances::require_version_available(state, &root, &name)?;
    if folder_name_taken(&root, &name) {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    state.games.require_instance_stopped(instance_id)?;
    let source_dir = crate::instances::checked_absolute(&safe_join(
        &root,
        &format!("versions/{}", source.version_id),
    )?)?;
    state
        .games
        .require_directory_stopped(&source_dir, Some(instance_id), false)?;
    let destination = safe_join(&root, &format!("versions/{name}"))?;
    if destination.exists() {
        return Err("实例文件夹名已存在，请换一个名称".into());
    }
    // File copying and profile rewriting are blocking work; keep them off the
    // async runtime. Everything happens in an owned staging directory and is
    // published with a single rename, so a failure never leaves a half copy.
    let copy_state = state.clone();
    let copy_source = source.clone();
    let copy_name = name.clone();
    let staging_root = root.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        copy_version_folder(&copy_state, &copy_source, &staging_root, &copy_name)
    })
    .await
    .map_err(|error| format!("复制实例任务异常：{error}"))??;
    let profile_path = destination.join(format!("{name}.json"));
    let owned_key = crate::instances::owned_profile_key(&profile_path);
    let profile_hash = crate::instances::sha256_bytes(&prepared.profile);
    let directory = crate::storage::display_profile_path(&destination);
    let icon_path = source.icon_path.as_deref().map(|path| {
        crate::instance_icon::pack_icon_relative(
            Path::new(&source.game_directory),
            Path::new(path),
        )
        .map_or_else(
            || path.to_owned(),
            |relative| Path::new(&directory).join(relative).to_string_lossy().into_owned(),
        )
    });
    let source_for_record = source.clone();
    let name_for_record = name.clone();
    let registered = state.update(|data| {
        let id = crate::instances::version_instance_id(&source_for_record.game_folder, &name_for_record);
        // A stale record for a folder that vanished keeps this id for its
        // 30-day grace period. Replace it instead of storing a duplicate id.
        data.instances.retain(|instance| instance.id != id);
        data.owned_profiles.insert(owned_key.clone(), profile_hash.clone());
        let instance = Instance {
            id,
            name: name_for_record.clone(),
            version_id: name_for_record.clone(),
            game_directory: directory.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            last_played: None,
            last_patched_lwjgl: None,
            failed_patched_lwjgl_sha256: None,
            category: source_for_record.category.clone(),
            icon_path,
            notes: source_for_record.notes.clone(),
            max_memory_mb: source_for_record.max_memory_mb,
            memory_mode: source_for_record.memory_mode.clone(),
            min_memory_mb: source_for_record.min_memory_mb,
            java_path: source_for_record.java_path.clone(),
            jvm_arguments: source_for_record.jvm_arguments.clone(),
            game_proxy_mode: source_for_record.game_proxy_mode.clone(),
            screen_width: source_for_record.screen_width,
            screen_height: source_for_record.screen_height,
            total_play_time: 0,
            play_days: Default::default(),
            loader: source_for_record.loader.clone(),
            loader_version: source_for_record.loader_version.clone(),
            kind: "version".into(),
            game_folder: source_for_record.game_folder.clone(),
            isolated: true,
            hidden: false,
            folder_missing_since: None,
            issue: None,
            derived_from: None,
        };
        data.instances.push(instance.clone());
        Ok(instance)
    });
    match registered {
        Ok(instance) => Ok(instance),
        Err(error) => {
            // The record is the only reason the copy exists; never leave an
            // unregistered folder behind.
            let _ = std::fs::remove_dir_all(&destination);
            Err(format!("复制实例登记失败，已清理复制文件夹：{error}"))
        }
    }
}

#[cfg(test)]
static COPY_STAGE_HOOK: std::sync::Mutex<Option<(String, Box<dyn FnMut(&Path) + Send>)>> =
    std::sync::Mutex::new(None);

#[cfg(test)]
pub(crate) fn set_copy_stage_hook(
    name: &str,
    hook: Option<Box<dyn FnMut(&Path) + Send>>,
) {
    *COPY_STAGE_HOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
        hook.map(|hook| (name.to_owned(), hook));
}

struct CopiedVersionFolder {
    profile: Vec<u8>,
}

// A scan can discover the published folder before its registration is saved.
pub(crate) fn prepare_isolated_folders(directory: &Path) -> Result<(), String> {
    for name in ["saves", "mods"] {
        std::fs::create_dir_all(safe_join(directory, name)?)
            .map_err(|error| format!("无法创建实例目录 {name}：{error}"))?;
    }
    Ok(())
}

/// Copy `versions/<source.version_id>/` into a staging folder, rewrite its
/// profile so the copy keeps the real Minecraft version, then publish it at
/// `versions/<name>/`.
fn copy_version_folder(
    state: &LauncherState,
    source: &Instance,
    root: &Path,
    name: &str,
) -> Result<CopiedVersionFolder, String> {
    let source_dir = crate::instances::checked_absolute(&safe_join(
        root,
        &format!("versions/{}", source.version_id),
    )?)?;
    let files = crate::instances::collect_instance_files_controlled(&source_dir, None)?;
    let staging_parent = safe_join(root, ".voxelight-staging")?;
    let staging = safe_join(&staging_parent, &format!(".copy-{}", uuid::Uuid::new_v4()))?;
    let mut staging = crate::instances::StagingDirectory::create_locked(staging)?;
    crate::instances::copy_into_owned_directory(&source_dir, staging.path(), &files)?;
    let profile_path = staging.path().join(format!("{}.json", source.version_id));
    let bytes = std::fs::read(&profile_path)
        .map_err(|error| format!("复制的实例缺少版本配置：{error}"))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|error| format!("版本配置无效：{error}"))?;
    // An official vanilla folder becomes the PCL-style child of that folder,
    // so the copy keeps its Minecraft version. A complete merged loader
    // profile from another launcher is copied as-is instead: adding
    // inheritsFrom would make the launch resolver concatenate the game
    // arguments and pass --username & co. twice. Anything else inherits the
    // real base found from its own fields.
    let config = state.snapshot()?.config;
    let normalized = crate::merged_profile::normalized(value.clone());
    let base = if vanilla_terminal_profile(state, &config, &value, &source.version_id) {
        Some(source.version_id.clone())
    } else if crate::merged_profile::is_complete(&normalized) {
        None
    } else {
        Some(copy_profile_base(root, source, name, &value)?)
    };
    let profile =
        Value::Object(copy_profile_metadata(&value, name, base.as_deref(), &source.version_id));
    let output = serde_json::to_vec_pretty(&profile).map_err(|error| error.to_string())?;
    std::fs::write(staging.path().join(format!("{name}.json")), &output)
        .map_err(|error| format!("无法写入复制实例的版本配置：{error}"))?;
    std::fs::remove_file(&profile_path)
        .map_err(|error| format!("无法整理复制实例的版本配置：{error}"))?;
    // The client JARs carry the version's name: the public one and the verified private copy.
    let mut clients = Vec::new();
    for folder in ["", ".voxelight-client/"] {
        let old = format!("{folder}{}.jar", source.version_id);
        let new = format!("{folder}{name}.jar");
        let (from, to) = (safe_join(staging.path(), &old)?, safe_join(staging.path(), &new)?);
        if from.is_file() && (folder.is_empty() || !to.exists()) {
            std::fs::rename(&from, &to)
                .map_err(|error| format!("无法整理复制实例的客户端文件：{error}"))?;
            clients.push((old, new));
        }
    }
    // A stale profile backup must not become part of a new copy.
    for file in &files {
        if profile_backup_token(&file.relative, &source.version_id).is_some() {
            std::fs::remove_file(safe_join(staging.path(), &file.relative)?)
                .map_err(|error| format!("无法整理复制实例的版本配置：{error}"))?;
        }
    }
    let mut expected: Vec<crate::instances::FileRecord> = files
        .iter()
        .filter(|record| {
            !record.relative.eq_ignore_ascii_case(&format!("{}.json", source.version_id))
                && profile_backup_token(&record.relative, &source.version_id).is_none()
        })
        .cloned()
        .map(|mut record| {
            if let Some((_, new)) = clients.iter().find(|(old, _)| record.relative.eq_ignore_ascii_case(old)) {
                record.relative.clone_from(new);
            }
            record
        })
        .collect();
    expected.push(crate::instances::FileRecord {
        relative: format!("{name}.json"),
        size: output.len() as u64,
        sha256: crate::instances::sha256_bytes(&output),
    });
    #[cfg(test)]
    {
        let mut hook = COPY_STAGE_HOOK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some((expected, mut run)) = hook.take() {
            if expected == name {
                run(staging.path());
            } else {
                *COPY_STAGE_HOOK
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                    Some((expected, run));
            }
        }
    }
    crate::instances::verify_staged_files(staging.path(), &expected)?;
    prepare_isolated_folders(staging.path())?;
    let destination = safe_join(root, &format!("versions/{name}"))?;
    if destination.exists() {
        return Err("实例文件夹名已存在，请换一个名称".into());
    }
    crate::instances::require_version_available(state, root, name)?;
    staging
        .publish(&destination)
        .map_err(|error| format!("无法提交复制实例文件夹：{error}"))?;
    Ok(CopiedVersionFolder { profile: output })
}

/// An official vanilla folder: a terminal profile without a loader whose main
/// class is the vanilla client's, or whose folder is an official version id.
/// A copy of it inherits it, exactly like a PCL or HMCL child, instead of
/// becoming a standalone profile named after the copy.
fn vanilla_terminal_profile(
    state: &LauncherState,
    config: &Config,
    profile: &Value,
    source_id: &str,
) -> bool {
    if profile.get("inheritsFrom").is_some() || crate::resources::detect_loader(profile).is_some() {
        return false;
    }
    matches!(
        profile["mainClass"].as_str(),
        Some("net.minecraft.client.main.Main" | "net.minecraft.client.Minecraft")
    ) || official_version_name(state, config, source_id)
}

/// The real Minecraft version of the copied profile. A merged or vanilla
/// standalone profile has no `inheritsFrom`; writing one keeps the chain and
/// makes the copy launch as the same game version instead of its folder name.
fn copy_profile_base(
    root: &Path,
    source: &Instance,
    name: &str,
    profile: &Value,
) -> Result<String, String> {
    let installed = |candidate: &str| {
        validate_id(candidate).is_ok()
            && candidate != name
            && !candidate.eq_ignore_ascii_case(&source.version_id)
            && safe_join(root, &format!("versions/{candidate}/{candidate}.json"))
                .is_ok_and(|path| path.is_file())
    };
    for key in ["inheritsFrom", "jar"] {
        if let Some(base) = profile[key].as_str().filter(|base| installed(base)) {
            return Ok(base.to_owned());
        }
    }
    if let Some(base) = profile["launcherMetadata"]["officialVanillaBase"]
        .as_str()
        .filter(|base| installed(base))
    {
        return Ok(base.to_owned());
    }
    if let Some(id) = profile["id"].as_str().filter(|id| installed(id)) {
        return Ok(id.to_owned());
    }
    // A merged profile id such as "fabric-loader-0.16.9-1.21.1" or
    // "1.21.1-forge-52.0.0" still names its vanilla version.
    let mut candidates: Vec<String> = std::fs::read_dir(safe_join(root, "versions")?)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
                .filter(|candidate| installed(candidate))
                .collect()
        })
        .unwrap_or_default();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.len()));
    for candidate in candidates {
        let names = [
            source.version_id.as_str(),
            profile["id"].as_str().unwrap_or_default(),
        ];
        let named = names.iter().any(|id| id.eq_ignore_ascii_case(&candidate));
        let prefixed = names.iter().any(|id| {
            id.starts_with(&format!("{candidate}-")) || id.ends_with(&format!("-{candidate}"))
        });
        if named || prefixed {
            return Ok(candidate);
        }
    }
    Err(crate::errors::instances::BASE_VERSION_UNKNOWN.into())
}

/// Without a replacement base, only the id and a self-referencing jar change.
pub(crate) fn copy_profile_metadata(
    profile: &Value,
    name: &str,
    base: Option<&str>,
    source_id: &str,
) -> serde_json::Map<String, Value> {
    if base.is_none() {
        let mut object = profile.as_object().cloned().unwrap_or_default();
        object.insert("id".into(), json!(name));
        if object
            .get("jar")
            .and_then(Value::as_str)
            .is_some_and(|jar| jar.eq_ignore_ascii_case(source_id))
        {
            object.insert("jar".into(), json!(name));
        }
        return object;
    }
    let loader = crate::resources::detect_loader(profile);
    // A child that only names its parent's JAR is a child too, whatever its loader.
    let child = profile.get("inheritsFrom").is_some()
        || base.is_some_and(|base| base != source_id && profile["jar"].as_str() == Some(base));
    let mut object = if loader.is_some() || child {
        profile.as_object().cloned().unwrap_or_default()
    } else {
        serde_json::Map::new()
    };
    object.insert("id".into(), json!(name));
    if let Some(base) = base {
        object.insert("inheritsFrom".into(), json!(base));
    }
    // The inherited base supplies the client download and jar.
    object.remove("jar");
    object
}

/// Names shown in the delete confirmation before the user commits. Reading is
/// read-only and never touches a folder.
#[tauri::command]
pub async fn list_instance_dependants(
    state: Shared<'_>,
    instance_id: String,
) -> AppResult<Vec<String>> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || list_instance_dependants_inner(&state, &instance_id))
        .await
        .map_err(|error| expected(format!("检查实例依赖任务异常：{error}")))?
        .map_err(expected)
}

pub(crate) fn list_instance_dependants_inner(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Vec<String>, String> {
    let data = state.snapshot()?;
    let instance = data
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
    if !instance.is_version_folder() {
        return Ok(Vec::new());
    }
    let root = crate::processes::configured_game_root(Path::new(&instance.game_folder))?;
    dependant_names(&data, &root, &instance.version_id)
}

#[tauri::command]
pub fn list_hidden_instances(state: Shared<'_>) -> AppResult<Vec<Instance>> {
    Ok(hidden_instances(&state.snapshot()?))
}

fn hidden_instances(data: &Persisted) -> Vec<Instance> {
    data
        .instances
        .iter()
        .filter(|instance| instance.hidden && instance.folder_missing_since.is_none())
        .filter(|instance| {
            instance.game_folder.is_empty()
                || crate::models::same_game_folder_path(
                    &instance.game_folder,
                    &data.config.game_directory,
                )
        })
        .cloned()
        .collect()
}

#[tauri::command]
pub fn restore_instance(state: Shared<'_>, instance_id: String) -> AppResult<Instance> {
    crate::instances::restore_instance_inner(&state, &instance_id).map_err(expected)
}

#[tauri::command]
pub fn remove_instance(state: Shared<'_>, instance_id: String, hide: Option<bool>) -> AppResult<Vec<Instance>> {
    remove_instance_inner(&state, &instance_id, hide.unwrap_or(false)).map_err(expected)
}

fn remove_instance_inner(
    state: &LauncherState,
    instance_id: &str,
    hide: bool,
) -> Result<Vec<Instance>, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后移除实例")?;
    crate::instances::require_no_pending_restore(state, instance_id)?;
    state.games.require_instance_stopped(instance_id)?;
    let mut icon = None;
    let instances = state.update(|data| {
        let target = data
            .instances
            .iter_mut()
            .find(|i| i.id == instance_id)
            .ok_or("实例不存在")?;
        if hide || target.is_version_folder() {
            target.hidden = true;
            return Ok(data.instances.clone());
        }
        icon = target.icon_path.take();
        data.instances.retain(|i| i.id != instance_id);
        // Removing a managed registration never deletes saves, mods or any directory.
        Ok(data.instances.clone())
    })?;
    crate::instances::release_unused_icon(state, icon.as_deref());
    Ok(instances)
}

/// Whether an instance has its own game directory. Records written before the
/// version-folder model are launcher-managed and therefore isolated.
pub(crate) fn instance_is_isolated(instance: &Instance) -> bool {
    !instance.is_version_folder() || instance.isolated
}

pub(crate) fn require_isolated_instance(instance: &Instance) -> Result<(), String> {
    if instance_is_isolated(instance) {
        Ok(())
    } else {
        Err(crate::errors::INSTANCE_SHARED_ROOT.into())
    }
}

#[tauri::command]
pub async fn delete_instance(
    window: tauri::WebviewWindow,
    state: Shared<'_>,
    instance_id: String,
    confirmed: bool,
    permanent: Option<bool>,
    request_id: Option<String>,
) -> AppResult<Vec<Instance>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let state = state.inner().clone();
            let id = instance_id.clone();
            let permanent = permanent.unwrap_or(false);
            let owner = recycle_owner(&window);
            tokio::task::spawn_blocking(move || {
                delete_instance_with_owner(&state, &id, confirmed, permanent, owner)
            })
                .await
                .map_err(|error| expected(format!("实例删除任务异常：{error}")))?
                .map_err(expected)
        })
        .await
}

/// Every instance that would stop launching if `folder_name` were deleted.
/// `None` is a version folder with no record; legacy managed records are
/// matched by their `versionId` exactly like a profile dependency.
fn dependant_records(
    data: &Persisted,
    root: &Path,
    folder_name: &str,
) -> Result<Vec<(String, Option<Instance>, String)>, String> {
    let root_identity = crate::instances::normalized_folder_identity(&root.to_string_lossy());
    let mut dependants = Vec::new();
    for folder in crate::instances::version_dependants(root, folder_name)? {
        let record = data
            .instances
            .iter()
            .find(|instance| {
                instance.is_version_folder()
                    && instance.version_id.eq_ignore_ascii_case(&folder)
                    && crate::instances::normalized_folder_identity(&instance.game_folder)
                        == root_identity
            })
            .cloned();
        dependants.push((
            record.as_ref().map_or_else(|| folder.clone(), |value| value.name.clone()),
            record,
            folder,
        ));
    }
    for instance in &data.instances {
        if instance.is_version_folder()
            || !instance.version_id.eq_ignore_ascii_case(folder_name)
            || (!instance.game_folder.trim().is_empty()
                && crate::instances::normalized_folder_identity(&instance.game_folder) != root_identity)
            || dependants
                .iter()
                .any(|(_, record, _)| record.as_ref().is_some_and(|value| value.id == instance.id))
        {
            continue;
        }
        dependants.push((
            instance.name.clone(),
            Some(instance.clone()),
            instance.version_id.clone(),
        ));
    }
    Ok(dependants)
}

/// Names of the instances that would stop launching if `folder_name` were
/// deleted, using their display names where a record exists.
fn dependant_names(data: &Persisted, root: &Path, folder_name: &str) -> Result<Vec<String>, String> {
    Ok(dependant_records(data, root, folder_name)?
        .into_iter()
        .map(|(name, _, _)| name)
        .collect())
}

/// The launcher window as the owner of any dialog the shell still shows while
/// recycling (a folder too large for the bin). An owned dialog opens in front
/// of the launcher instead of somewhere behind it while the delete holds the
/// operation lock.
fn recycle_owner(window: &tauri::WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        window.hwnd().ok().map(|hwnd| hwnd.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// The delete without a window to own a shell dialog; tests use it.
#[cfg(test)]
pub(crate) fn delete_instance_inner(
    state: &LauncherState,
    instance_id: &str,
    confirmed: bool,
    permanent: bool,
) -> Result<Vec<Instance>, String> {
    delete_instance_with_owner(state, instance_id, confirmed, permanent, None)
}

/// Delete an instance's record, and its folder through the Recycle Bin or,
/// when `permanent`, for good. `owner` is the launcher window that owns any
/// dialog the shell still shows.
pub(crate) fn delete_instance_with_owner(
    state: &LauncherState,
    instance_id: &str,
    confirmed: bool,
    permanent: bool,
    owner: Option<isize>,
) -> Result<Vec<Instance>, String> {
    if !confirmed {
        return Err(crate::errors::INSTANCE_DELETE_CONFIRM_REQUIRED.into());
    }
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后删除实例")?;
    let data = state.snapshot()?;
    let instance = data
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .cloned()
        .ok_or_else(|| crate::errors::INSTANCE_FOLDER_UNSAFE.to_string())?;
    let config = data.config.clone();
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    let root_identity = crate::processes::canonical_game_directory(&root)?;
    let profile_identity = crate::processes::canonical_game_directory(&state.data_dir)?;
    crate::instances::require_no_pending_restore(state, instance_id)?;
    state.games.require_instance_stopped(instance_id)?;
    let directory = if instance.is_version_folder() {
        // Only the version folder itself is deleted: never the root's saves,
        // libraries or assets.
        let owning_root = crate::processes::configured_game_root(Path::new(&instance.game_folder))?;
        let directory = crate::instances::checked_absolute(&safe_join(
            &owning_root,
            &format!("versions/{}", instance.version_id),
        )?)?;
        // Deleting a folder that other instances inherit from breaks their
        // launches. A running dependant is a running game, even when it shares
        // the root game directory.
        let dependants = dependant_records(&data, &owning_root, &instance.version_id)?;
        if !dependants.is_empty() {
            for (_, record, folder) in &dependants {
                if let Some(record) = record {
                    state.games.require_directory_stopped(
                        &stored_path(&record.game_directory)?,
                        Some(&record.id),
                        false,
                    )?;
                } else {
                    // A profile-only dependant has no record; its version
                    // folder is the launch directory.
                    state.games.require_directory_stopped(
                        &safe_join(&owning_root, &format!("versions/{folder}"))?,
                        None,
                        false,
                    )?;
                }
            }
            return Err(format!(
                "{}{}",
                crate::errors::INSTANCE_DELETE_DEPENDANTS_PREFIX,
                dependants
                    .into_iter()
                    .map(|(name, _, _)| name)
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        state
            .games
            .require_directory_stopped(&directory, Some(instance_id), false)?;
        directory
    } else {
        let directory = crate::instances::checked_absolute(Path::new(&instance.game_directory))?;
        let identity = crate::processes::canonical_game_directory(&directory)?;
        let instances_dir = crate::processes::canonical_game_directory(
            &safe_join(&root, "instances").map_err(|error| format!("{error}"))?,
        )?;
        let relative = crate::processes::directory_tail(&identity, &instances_dir)
            .ok_or_else(|| crate::errors::INSTANCE_FOLDER_UNSAFE.to_string())?;
        let mut components = relative.components();
        let one_component = matches!(components.next(), Some(std::path::Component::Normal(_)))
            && components.next().is_none();
        if !one_component
            || identity == root_identity
            || identity == profile_identity
            || crate::processes::directory_tail(&identity, &root_identity)
                .is_some_and(|tail| {
                    let first = tail
                        .components()
                        .next()
                        .map(|part| part.as_os_str().to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default();
                    matches!(first.as_str(), "libraries" | "assets" | "versions")
                })
        {
            return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
        }
        state
            .games
            .require_directory_stopped(&directory, Some(instance_id), false)?;
        directory
    };
    if !directory.is_dir() {
        return Err(crate::errors::INSTANCE_FOLDER_UNSAFE.into());
    }
    if permanent {
        std::fs::remove_dir_all(&directory)
            .map_err(|error| format!("无法删除实例文件夹：{error}"))?;
    } else {
        recycle_path(&directory, owner).map_err(|error| {
            if error.starts_with(crate::errors::INSTANCE_RECYCLE_UNAVAILABLE_PREFIX)
                || error.starts_with(crate::errors::INSTANCE_RECYCLE_FAILED_PREFIX)
            {
                error
            } else {
                format!("{}{error}", crate::errors::INSTANCE_RECYCLE_FAILED_PREFIX)
            }
        })?;
    }
    let save = || state.update(|data| {
        data.instances.retain(|item| item.id != instance_id);
        if let Some(parent) = &instance.derived_from {
            crate::instances::release_loader_parent(data, parent, &instance.game_folder);
        }
        Ok(data.instances.clone())
    });
    let instances = save().or_else(|_| save())?;
    crate::instances::release_unused_icon(state, instance.icon_path.as_deref());
    Ok(instances)
}

/// A stored display path is absolute; validate it the same way before using it
/// in a running-game check.
fn stored_path(value: &str) -> Result<PathBuf, String> {
    crate::instances::checked_absolute(Path::new(value))
}

#[cfg(test)]
type RecycleHook = Box<dyn FnMut(&Path, Option<isize>) -> Result<(), String>>;

#[cfg(test)]
thread_local! {
    static RECYCLE_HOOK: std::cell::RefCell<Option<RecycleHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_recycle_hook(hook: Option<RecycleHook>) {
    RECYCLE_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
thread_local! {
    static RECYCLE_SUPPORT_HOOK: std::cell::RefCell<Option<Box<dyn FnMut(&Path) -> Result<(), String>>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_recycle_support_hook(
    hook: Option<Box<dyn FnMut(&Path) -> Result<(), String>>>,
) {
    RECYCLE_SUPPORT_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

// A test can report a drive type, so the real support check runs for a
// removable or network drive the test machine does not have.
#[cfg(test)]
thread_local! {
    static DRIVE_TYPE_HOOK: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn set_drive_type_hook(kind: Option<u32>) {
    DRIVE_TYPE_HOOK.with(|slot| slot.set(kind));
}

/// Stable reasons a Recycle Bin delete is refused or failed. They travel as
/// codes and the interface translates them; no reason text is built here.
pub(crate) const RECYCLE_NETWORK_SHARE: &str = "networkShare";
pub(crate) const RECYCLE_NO_BIN: &str = "noRecycleBin";
pub(crate) const RECYCLE_UNKNOWN_DRIVE: &str = "unknownDrive";
pub(crate) const RECYCLE_PATH_TOO_LONG: &str = "pathTooLong";
pub(crate) const RECYCLE_UNSUPPORTED_PATH: &str = "unsupportedPath";
#[cfg(any(not(windows), target_pointer_width = "32"))]
pub(crate) const RECYCLE_UNSUPPORTED_SYSTEM: &str = "unsupportedSystem";
pub(crate) const RECYCLE_SHELL_ERROR: &str = "shellError";
pub(crate) const RECYCLE_ABORTED: &str = "aborted";

#[cfg(windows)]
const DRIVE_NO_ROOT_DIR: u32 = 1;
#[cfg(windows)]
const DRIVE_REMOVABLE: u32 = 2;
#[cfg(windows)]
const DRIVE_FIXED: u32 = 3;
#[cfg(windows)]
const DRIVE_REMOTE: u32 = 4;

/// Only a fixed local drive has a Recycle Bin the shell moves folders into.
/// Removable media, optical drives and RAM disks have none: the shell would
/// ask whether to delete permanently, from a dialog shown while the delete
/// holds the operation lock. Refuse those before any delete instead.
#[cfg(windows)]
fn recycle_drive_verdict(kind: u32) -> Result<(), &'static str> {
    match kind {
        DRIVE_FIXED => Ok(()),
        DRIVE_REMOTE => Err(RECYCLE_NETWORK_SHARE),
        DRIVE_REMOVABLE => Err(RECYCLE_NO_BIN),
        0 | DRIVE_NO_ROOT_DIR => Err(RECYCLE_UNKNOWN_DRIVE),
        _ => Err(RECYCLE_NO_BIN),
    }
}

fn recycle_supported(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    {
        let hook = RECYCLE_SUPPORT_HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(mut hook) = hook {
            let result = hook(path);
            RECYCLE_SUPPORT_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
            return result;
        }
    }
    #[cfg(all(windows, target_pointer_width = "32"))]
    {
        let _ = path;
        return Err(RECYCLE_UNSUPPORTED_SYSTEM.into());
    }
    #[cfg(all(windows, not(target_pointer_width = "32")))]
    {
        #[link(name = "Kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let text = path.to_string_lossy();
        if text.starts_with(r"\\") && !text.starts_with(r"\\?\") {
            return Err(RECYCLE_NETWORK_SHARE.into());
        }
        let root = match path.components().next() {
            Some(std::path::Component::Prefix(prefix)) => match prefix.kind() {
                std::path::Prefix::Disk(letter) => {
                    format!("{}:\\", char::from(letter))
                }
                std::path::Prefix::VerbatimDisk(letter) => {
                    format!("{}:\\", char::from(letter))
                }
                std::path::Prefix::UNC(_, _) | std::path::Prefix::VerbatimUNC(_, _) => {
                    return Err(RECYCLE_NETWORK_SHARE.into())
                }
                _ => return Err(RECYCLE_UNKNOWN_DRIVE.into()),
            },
            _ => return Err(RECYCLE_UNKNOWN_DRIVE.into()),
        };
        #[cfg(test)]
        if let Some(kind) = DRIVE_TYPE_HOOK.with(std::cell::Cell::get) {
            return recycle_drive_verdict(kind).map_err(str::to_owned);
        }
        let mut wide: Vec<u16> = root.encode_utf16().collect();
        wide.push(0);
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        recycle_drive_verdict(kind).map_err(str::to_owned)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(RECYCLE_UNSUPPORTED_SYSTEM.into())
    }
}

/// The path handed to the shell: a plain DOS path, double-NUL terminated.
/// `SHFileOperationW` parses `pFrom` through the shell namespace, which does
/// not understand `\\?\` paths (send2trash and the trash crate strip the
/// prefix for the same reason), and it never takes a path of `MAX_PATH` or
/// more. A path the shell cannot take is refused with a reason code before
/// anything is deleted, so the interface offers the confirmed permanent delete.
#[cfg(windows)]
fn recycle_shell_path(path: &Path) -> Result<Vec<u16>, &'static str> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, Prefix};
    const MAX_PATH: usize = 260;
    // Both spellings go through to_process_path, which refuses names the
    // shell's plain-path parsing would read as a different file (trailing dots
    // or spaces, device names, "." and "..") instead of rewriting them.
    let verbatim = match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => {
                let units: Vec<u16> = r"\\?\"
                    .encode_utf16()
                    .chain(path.as_os_str().encode_wide().map(|unit| {
                        if unit == u16::from(b'/') {
                            u16::from(b'\\')
                        } else {
                            unit
                        }
                    }))
                    .collect();
                PathBuf::from(std::ffi::OsString::from_wide(&units))
            }
            Prefix::VerbatimDisk(_) => path.to_path_buf(),
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => return Err(RECYCLE_NETWORK_SHARE),
            _ => return Err(RECYCLE_UNSUPPORTED_PATH),
        },
        _ => return Err(RECYCLE_UNSUPPORTED_PATH),
    };
    let plain = crate::storage::to_process_path(&verbatim).map_err(|_| RECYCLE_UNSUPPORTED_PATH)?;
    let disk = matches!(
        plain.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    if !disk
        || !plain.has_root()
        || plain
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return Err(RECYCLE_UNSUPPORTED_PATH);
    }
    let mut wide: Vec<u16> = plain
        .as_os_str()
        .encode_wide()
        .map(|unit| if unit == u16::from(b'/') { u16::from(b'\\') } else { unit })
        .collect();
    while wide.len() > 3 && wide.last() == Some(&u16::from(b'\\')) {
        wide.pop();
    }
    if wide.contains(&0) {
        return Err(RECYCLE_UNSUPPORTED_PATH);
    }
    // MAX_PATH includes the terminating NUL.
    if wide.len() >= MAX_PATH {
        return Err(RECYCLE_PATH_TOO_LONG);
    }
    // SHFileOperation expects a list; keep the double NUL even for one path.
    wide.extend([0, 0]);
    Ok(wide)
}

#[cfg(all(windows, not(target_pointer_width = "32")))]
fn recycle_flags() -> u16 {
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_NOERRORUI: u16 = 0x0400;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_WANTNUKEWARNING: u16 = 0x4000;
    // WANTNUKEWARNING asks before anything is destroyed instead of recycled;
    // NOERRORUI keeps error dialogs from blocking the delete thread.
    FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_ALLOWUNDO | FOF_WANTNUKEWARNING
}

/// Move a directory to the Windows Recycle Bin. Paths that cannot be recycled
/// are refused with a coded reason before any delete; the interface then offers
/// the separately confirmed permanent delete. `owner` is the launcher window
/// that owns any dialog the shell still shows.
fn recycle_path(path: &Path, owner: Option<isize>) -> Result<(), String> {
    #[cfg(test)]
    {
        let hook = RECYCLE_HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(mut hook) = hook {
            let result = hook(path, owner);
            RECYCLE_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
            return result;
        }
    }
    let unavailable =
        |reason: &str| format!("{}{reason}", crate::errors::INSTANCE_RECYCLE_UNAVAILABLE_PREFIX);
    recycle_supported(path).map_err(|reason| unavailable(&reason))?;
    #[cfg(all(windows, not(target_pointer_width = "32")))]
    {
        #[repr(C)]
        #[allow(non_snake_case)]
        struct ShFileOpStructW {
            hwnd: *mut std::ffi::c_void,
            wFunc: u32,
            pFrom: *const u16,
            pTo: *const u16,
            fFlags: u16,
            fAnyOperationsAborted: i32,
            hNameMappings: *mut std::ffi::c_void,
            lpszProgressTitle: *const u16,
        }
        #[link(name = "Shell32")]
        unsafe extern "system" {
            fn SHFileOperationW(operation: *mut ShFileOpStructW) -> i32;
        }
        const FO_DELETE: u32 = 3;
        let from = recycle_shell_path(path).map_err(unavailable)?;
        let mut operation = ShFileOpStructW {
            hwnd: owner.map_or(std::ptr::null_mut(), |hwnd| hwnd as *mut std::ffi::c_void),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: recycle_flags(),
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // The source list is live and double-null terminated for the call.
        let result = unsafe { SHFileOperationW(&mut operation) };
        let failed =
            |reason: String| format!("{}{reason}", crate::errors::INSTANCE_RECYCLE_FAILED_PREFIX);
        if result != 0 {
            return Err(failed(format!("{RECYCLE_SHELL_ERROR}:0x{result:X}")));
        }
        if operation.fAnyOperationsAborted != 0 {
            return Err(failed(RECYCLE_ABORTED.to_owned()));
        }
        Ok(())
    }
    #[cfg(any(not(windows), target_pointer_width = "32"))]
    {
        let _ = owner;
        Err(unavailable(RECYCLE_UNSUPPORTED_SYSTEM))
    }
}

/// Flip one version-folder instance between shared and own game directory.
/// Nothing is moved: turning isolation on starts with empty `saves/` and
/// `mods/`, optionally copying the shared worlds after the user confirmed it.
#[tauri::command]
pub async fn set_instance_isolation(
    state: Shared<'_>,
    instance_id: String,
    isolated: bool,
    copy_worlds: Option<bool>,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let state = state.inner().clone();
            let copy_worlds = copy_worlds.unwrap_or(false);
            tokio::task::spawn_blocking(move || {
                set_instance_isolation_inner(&state, &instance_id, isolated, copy_worlds)
            })
            .await
            .map_err(|error| expected(format!("修改实例隔离任务异常：{error}")))?
            .map_err(expected)
        })
        .await
}

pub(crate) fn set_instance_isolation_inner(
    state: &LauncherState,
    instance_id: &str,
    isolated: bool,
    copy_worlds: bool,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后修改实例隔离")?;
    // An unfinished restore or pack update names this game directory; a
    // switch would make its recovery refuse the instance for good.
    crate::instances::require_no_pending_restore(state, instance_id)?;
    let data = state.snapshot()?;
    let current = data
        .instances
        .iter()
        .find(|item| item.id == instance_id)
        .cloned()
        .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
    if !current.is_version_folder() {
        return Err("只有版本文件夹实例可以切换游戏目录".into());
    }
    let config = data.config.clone();
    let root = crate::processes::configured_game_root(Path::new(&current.game_folder))
        .or_else(|_| crate::processes::configured_game_root(Path::new(&config.game_directory)))?;
    let version_dir = crate::instances::checked_absolute(&safe_join(
        &root,
        &format!("versions/{}", current.version_id),
    )?)?;
    let current_directory = crate::minecraft::game_directory(&config, &current.version_id, Some(&current))?;
    state
        .games
        .require_directory_stopped(&current_directory, Some(instance_id), false)?;
    if copy_worlds && !isolated {
        return Err("只有切换到独立游戏目录时才能复制世界".into());
    }
    if isolated {
        state
            .games
            .require_directory_stopped(&version_dir, Some(instance_id), false)?;
        std::fs::create_dir_all(version_dir.join("saves"))
            .map_err(|error| format!("无法创建实例存档目录：{error}"))?;
        std::fs::create_dir_all(version_dir.join("mods"))
            .map_err(|error| format!("无法创建实例模组目录：{error}"))?;
        if copy_worlds {
            copy_shared_worlds(&root, &version_dir)?;
        }
    }
    let directory = if isolated { version_dir } else { root };
    state.update(|data| {
        let record = data
            .instances
            .iter_mut()
            .find(|item| item.id == instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        record.isolated = isolated;
        record.game_directory = crate::storage::display_profile_path(&directory);
        Ok(record.clone())
    })
}

/// Copy the shared `saves` world folders into a version folder. Each world is
/// copied to a temporary name and renamed only when complete, so a full disk or
/// a cancelled copy never leaves a half world that a retry would skip.
fn copy_shared_worlds(root: &Path, version_dir: &Path) -> Result<(), String> {
    let shared = crate::instances::checked_absolute(&safe_join(root, "saves")?)?;
    if !shared.is_dir() {
        return Ok(());
    }
    let target = crate::instances::checked_absolute(&safe_join(version_dir, "saves")?)?;
    let mut copied = 0;
    for entry in std::fs::read_dir(&shared).map_err(|error| format!("无法读取共享存档：{error}"))? {
        if copied >= 2000 {
            return Err("共享存档数量超过 2000，已停止复制".into());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let metadata = std::fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if !metadata.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let destination = target.join(&name);
        if destination.exists() {
            continue;
        }
        copy_world_atomically(root, &path, &target, &name)?;
        copied += 1;
    }
    Ok(())
}

/// Old launchers staged copies in saves. A playable world can have the same
/// name as a legacy stage, so keep any directory with world metadata.
pub(crate) fn cleanup_stale_world_copies(state: &LauncherState) {
    let Ok(config) = state.snapshot().map(|data| data.config) else {
        return;
    };
    for folder in config.game_folder_roots() {
        let Ok(root) = crate::processes::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        let Ok(versions) = safe_join(&root, "versions") else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(&versions) else {
            continue;
        };
        for version in entries.flatten() {
            let Ok(metadata) = std::fs::symlink_metadata(version.path()) else {
                continue;
            };
            if !metadata.is_dir() || crate::instances::checked_absolute(&version.path()).is_err() {
                continue;
            }
            let name = version.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if validate_id(name).is_err() {
                continue;
            }
            let Ok(saves) = safe_join(&version.path(), "saves") else {
                continue;
            };
            let Ok(copies) = std::fs::read_dir(&saves) else {
                continue;
            };
            for entry in copies.flatten() {
                let name = entry.file_name();
                let path = entry.path();
                if crate::instances::stage_token(&name.to_string_lossy(), ".voxelight-world-").is_none()
                    || crate::instances::checked_absolute(&path).is_err()
                    || !path.is_dir()
                    || !crate::instances::old_stage(&path)
                {
                    continue;
                }
                if ["level.dat", "level.dat_old", "region", "playerdata"].iter().all(|name| {
                    std::fs::symlink_metadata(path.join(name)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                }) {
                    let _ = std::fs::remove_dir_all(path);
                }
            }
        }
    }
}

/// Folder in the launcher data directory that keeps version profiles a loader
/// install replaced. A copy never stays beside the live profile in
/// `versions/`, where other launchers list it.
pub(crate) const PROFILE_BACKUP_FOLDER: &str = "profile-backups";

/// Keep a copy of `source`, the profile of version `id`, in the data folder as
/// `profile-backups/<id>-<token>.json`. The replaced profile may be the only
/// copy of another launcher's file, so it is kept, not deleted.
pub(crate) fn keep_profile_backup(
    data_dir: &Path,
    id: &str,
    token: &str,
    source: &Path,
) -> Result<PathBuf, String> {
    validate_id(id)?;
    let folder = crate::instances::checked_absolute(&data_dir.join(PROFILE_BACKUP_FOLDER))?;
    std::fs::create_dir_all(&folder).map_err(|error| format!("无法创建版本配置备份目录：{error}"))?;
    let target = safe_join(&folder, &format!("{id}-{token}.json"))?;
    std::fs::copy(source, &target).map_err(|error| format!("无法备份版本配置：{error}"))?;
    Ok(target)
}

pub(crate) fn profile_backup_token<'a>(file: &'a str, profile: &str) -> Option<&'a str> {
    let (base, token) = file.rsplit_once(".json.backup-")?;
    (base == profile && token.len() == 36 && uuid::Uuid::parse_str(token).is_ok()).then_some(token)
}

/// Older versions wrote `<name>.json.backup-<uuid>` beside the live profile
/// whenever a loader install replaced it. Such a copy can be the only one left
/// of a PCL/HMCL profile, so the guarded startup sweep moves it into the data
/// folder's profile backups instead of deleting it; no version folder keeps a
/// stray backup.
pub(crate) fn cleanup_stale_profile_backups(state: &LauncherState) {
    let Ok(config) = state.snapshot().map(|data| data.config) else {
        return;
    };
    for folder in config.game_folder_roots() {
        let Ok(root) = crate::processes::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        let Ok(versions) = safe_join(&root, "versions") else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(&versions) else {
            continue;
        };
        for version in entries.flatten() {
            let Ok(metadata) = std::fs::symlink_metadata(version.path()) else {
                continue;
            };
            if !metadata.is_dir() || validate_id(&version.file_name().to_string_lossy()).is_err() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(version.path()) else {
                continue;
            };
            let profile = version.file_name().to_string_lossy().into_owned();
            for file in files.flatten() {
                let name = file.file_name().to_string_lossy().into_owned();
                let Some(token) = profile_backup_token(&name, &profile) else {
                    continue;
                };
                if std::fs::symlink_metadata(file.path()).is_ok_and(|metadata| metadata.is_file())
                    && keep_profile_backup(&state.data_dir, &profile, token, &file.path()).is_ok()
                {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
    }
}

/// Copy one world into `target` under `name`. The copy is built under a
/// temporary name and renamed only when complete, so a failure never leaves a
/// half world that a later retry would treat as already copied.
fn copy_world_atomically(root: &Path, source: &Path, target: &Path, name: &std::ffi::OsStr) -> Result<(), String> {
    let files = crate::instances::collect_files(source)?;
    let stage = crate::modpacks::pack_staging_directory(root)?;
    let temporary = stage.path().join("world");
    crate::instances::copy_snapshot(source, &temporary, &files)?;
    std::fs::create_dir_all(target).map_err(|error| format!("无法创建实例存档目录：{error}"))?;
    crate::instances::rename_owned_directory(&temporary, &target.join(name))
        .map_err(|error| format!("无法提交存档 {}：{error}", name.to_string_lossy()))
}

#[tauri::command]
pub fn add_offline_account(state: Shared<'_>, username: String) -> AppResult<Vec<Account>> {
    add_offline_account_inner(&state, &username).map_err(expected)
}

fn add_offline_account_inner(state: &LauncherState, username: &str) -> Result<Vec<Account>, String> {
    let username = username.trim().to_owned();
    if !valid_username(&username) {
        return Err("玩家名需为 3–16 位英文字母、数字或下划线".into());
    }
    state.update(|data| {
        // An online account may have the same player name; its UUID is another one.
        if data.accounts.iter().any(|a| a.account_type == "offline" && a.username == username) {
            return Err("此离线账号已存在".into());
        }
        data.accounts.push(Account {
            id: uuid::Uuid::new_v4().to_string(),
            uuid: offline_uuid(&username),
            username,
            account_type: "offline".into(),
            is_selected: data.accounts.is_empty(),
            ..Default::default()
        });
        Ok(data.accounts.clone())
    })
}

#[tauri::command]
pub fn select_account(state: Shared<'_>, account_id: String) -> Result<Vec<Account>, String> {
    state.update(|data| {
        if !data.accounts.iter().any(|a| a.id == account_id) {
            return Err("账号不存在".into());
        }
        for account in &mut data.accounts {
            account.is_selected = account.id == account_id;
        }
        Ok(data.accounts.clone())
    })
}

#[tauri::command]
pub fn remove_account(
    state: Shared<'_>,
    auth: State<'_, Arc<crate::auth::AuthService>>,
    account_id: String,
) -> AppResult<Vec<Account>> {
    remove_account_inner(&state, &auth, account_id).map_err(expected)
}

pub(crate) fn remove_account_inner(
    state: &LauncherState,
    auth: &crate::auth::AuthService,
    account_id: String,
) -> Result<Vec<Account>, String> {
    let snapshot = state.snapshot()?;
    let account = snapshot
        .accounts
        .iter()
        .find(|account| account.id == account_id);
    if account.is_none() && !snapshot.pending_credential_removals.contains(&account_id) {
        return Err("账号不存在".into());
    }
    if account.is_some_and(|account| account.account_type == "offline") {
        return state.update(|data| detach_account(data, &account_id));
    }
    auth.remove_account_transaction(
        &account_id,
        || {
            state.update(|data| {
                let remaining = if data.accounts.iter().any(|account| account.id == account_id) {
                    detach_account(data, &account_id)?
                } else if data.pending_credential_removals.contains(&account_id) {
                    // Explicit retry of a previously committed removal.
                    data.accounts.clone()
                } else {
                    return Err("账号不存在".into());
                };
                data.pending_credential_removals.insert(account_id.clone());
                Ok(remaining)
            })
        },
        || {
            state.update(|data| {
                data.pending_credential_removals.remove(&account_id);
                Ok(())
            })
        },
    )
}

fn detach_account(data: &mut Persisted, account_id: &str) -> Result<Vec<Account>, String> {
    if !data.accounts.iter().any(|a| a.id == account_id) {
        return Err("账号不存在".into());
    }
    data.accounts.retain(|a| a.id != account_id);
    if !data.accounts.iter().any(|a| a.is_selected) {
        if let Some(account) = data.accounts.first_mut() {
            account.is_selected = true;
        }
    }
    Ok(data.accounts.clone())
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
            minecraft::log(app, state, "error", &error);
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
    match minecraft::launch(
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
            minecraft::log(app, state, "error", &error);
            Err(error)
        }
    }
}

/// Restores all launcher preferences, registrations, encrypted secrets, and task history
/// back to factory defaults (including re-enabling the first-run welcome OOBE).
/// Never deletes the Minecraft game directory, worlds, saves, mods, backups, or server files.
pub(crate) async fn reset_launcher_state_inner(
    state: &Arc<LauncherState>,
    auth: &crate::auth::AuthService,
    servers: &crate::server_manager::ServerRegistry,
    mcp: &crate::assistant::McpService,
    updates: &crate::updates::UpdateService,
) -> Result<Config, String> {
    let _operation = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后修改配置".to_owned())?;
    let _server_hold = servers
        .try_hold()
        .ok_or_else(|| crate::errors::RESET_SERVER_RUNNING.to_owned())?;
    if !state.games.snapshot()?.is_empty() {
        return Err(crate::errors::RESET_GAME_RUNNING.into());
    }
    if servers.any_running_with_records(state) {
        return Err(crate::errors::RESET_SERVER_RUNNING.into());
    }
    // Paused tasks count too. The history itself goes after the commit: a
    // reset that cannot finish must not take anything with it.
    if state.control.has_unfinished() {
        return Err(crate::errors::RESET_DOWNLOADS_ACTIVE.into());
    }
    let old_game_dir = state.snapshot()?.config.game_directory;

    mcp.stop();

    // Everything runs under the credential lock that a login commit takes, so
    // the accounts read here are exactly the ones the commit clears.
    //
    // 1. Every secret that is not an account token (the CurseForge and Lumen
    //    keys, proxy credentials of any endpoint, leftovers) is moved aside. A
    //    file that cannot be moved aborts the reset with everything put back.
    // 2. The commit clears the accounts and, in the same durable revision,
    //    queues every account id in `pending_credential_removals` and the
    //    folder of step 1 in `discarded_secret_folders`. A failed commit puts
    //    the files back; so does startup recovery when the folder is not queued.
    // 3. The folder and the tokens are deleted after the commit. What cannot be
    //    deleted, or a crash at this point, leaves only queued entries, which
    //    startup recovery finishes. Nothing else can be left behind.
    let fresh = Config::default();
    let mut channel_changed = false;
    let data_dir = state.data_dir.clone();
    let mut committed = None;
    let mut discarded = Vec::new();
    let result = {
        let _keys = crate::assistant::KEY_WRITE.lock().map_err(|_| "assistant.profileRecovery")?;
        auth.reset_all_credentials(|| {
            let live = state.snapshot()?;
            let mut account_ids: std::collections::BTreeSet<String> =
                live.accounts.iter().map(|account| account.id.clone()).collect();
            account_ids.extend(live.pending_credential_removals.iter().cloned());
            // A locked key may still be waiting for an earlier reset to roll back.
            let older = crate::secrets::SetAside::outstanding(&data_dir)
                .map_err(|_| crate::errors::RESET_SECRETS_LOCKED.to_owned())?;
            let aside = set_service_secrets_aside(&data_dir, &account_ids)?;
            let pending = account_ids.clone();
            let saved = state.update(|data| {
                data.discarded_secret_folders.extend(older.iter().chain(&aside).map(crate::secrets::SetAside::name));
                channel_changed = crate::updates::Channel::effective(&data.config.update_channel)
                    != crate::updates::Channel::effective(&fresh.update_channel);
                data.config = fresh.clone();
                data.accounts.clear();
                data.instances.clear();
                data.pending_credential_removals = pending;
                data.update_highest_seen = None;
                data.update_highest_seen_beta = None;
                Ok(data.config.clone())
            });
            let saved = match saved {
                Ok(saved) => saved,
                Err(error) => {
                    if let Some(aside) = &aside {
                        aside.restore();
                    }
                    return Err(error);
                }
            };
            for folder in older.into_iter().chain(aside) {
                if folder.discard() {
                    discarded.push(folder.name());
                }
            }
            committed = Some(saved.clone());
            Ok((saved, account_ids))
        })
    };
    let Some(saved) = committed else {
        return result;
    };
    if channel_changed {
        updates.reset_channel(&saved.update_channel).await;
    }
    state.control.set_limit(saved.download_limit_kib);
    state.control.set_concurrency(saved.download_concurrency);
    if !discarded.is_empty() {
        // A failure only leaves the name of a folder that no longer exists.
        let _ = state.update(|data| {
            for name in discarded {
                data.discarded_secret_folders.remove(&name);
            }
            Ok(())
        });
    }
    let shared_for_clear = state.clone();
    let cleared = tokio::task::spawn_blocking(move || {
        let game_root = crate::processes::configured_game_root(Path::new(&old_game_dir)).ok();
        let stores = crate::parts::startup_stores(&shared_for_clear.data_dir, game_root.as_deref());
        shared_for_clear.control.clear_all_history(&stores)
    })
    .await;
    if !matches!(cleared, Ok(Ok(_))) {
        // The reset stands; the tasks stay listed, where the user can clear them.
        eprintln!("[voxelight/reset] the download history could not be cleared");
    }
    // Clears the queued ids once their tokens are gone, and retries a token
    // the transaction could not delete.
    let recovered = auth.recover_credential_removals(state);
    if result.is_err() && recovered.is_err() {
        return Err(format!(
            "{}：无法删除账号凭据",
            crate::errors::RESET_CREDENTIALS_PENDING
        ));
    }
    // Only an empty folder is removed: a login that commits after the lock was
    // released keeps its token.
    let _ = std::fs::remove_dir(data_dir.join("secrets"));
    Ok(saved)
}

/// Moves every file of the secrets folder aside except the tokens of
/// `account_ids`, which the reset deletes after its commit. One file that
/// cannot be moved puts the others back and fails the reset.
fn set_service_secrets_aside(
    data_dir: &Path,
    account_ids: &std::collections::BTreeSet<String>,
) -> Result<Option<crate::secrets::SetAside>, String> {
    let tokens = account_ids
        .iter()
        .map(|id| crate::secrets::file_name(&format!("account:{id}")).into())
        .collect();
    crate::secrets::SetAside::take(data_dir, &tokens).map_err(|_| {
        format!("{}：部分加密凭据文件无法删除", crate::errors::RESET_SECRETS_LOCKED)
    })
}

#[tauri::command]
pub async fn reset_launcher_state(
    state: Shared<'_>,
    auth: State<'_, Arc<crate::auth::AuthService>>,
    servers: State<'_, Arc<crate::server_manager::ServerRegistry>>,
    mcp: State<'_, Arc<crate::assistant::McpService>>,
    updates: State<'_, Arc<crate::updates::UpdateService>>,
    request_id: Option<String>,
) -> AppResult<Config> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            reset_launcher_state_inner(&state, &auth, &servers, &mcp, &updates).await.map_err(expected)?;
            crate::assistant::profiles::list(&state).map_err(expected)?;
            Ok(state.snapshot()?.config.with_folder_availability())
        })
        .await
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
            match minecraft::launch(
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
                    minecraft::log(&app, &state, "error", &error);
                    Err(expected(error))
                }
            }
        })
        .await
}

fn registered_folder(
    state: &LauncherState, kind: &str, version_id: Option<&str>, instance_id: Option<&str>,
) -> Result<PathBuf, String> {
    if kind == "logs" {
        return crate::instances::checked_absolute(&safe_join(&state.data_dir, "logs")?);
    }
    let data = state.snapshot()?;
    if kind == "gameLogs" {
        let version = version_id.ok_or("未指定版本")?;
        let instance = minecraft::target_instance(&data, version, instance_id)?;
        let directory = minecraft::game_directory(&data.config, version, instance)?;
        let logs = safe_join(&directory, "logs")?;
        return Ok(if logs.is_dir() { logs } else { directory });
    }
    if kind == "instance" {
        let id = instance_id.ok_or("未指定实例")?;
        validate_id(id)?;
        let value = crate::instances::instance(&data, id)?;
        return minecraft::game_directory(&data.config, &value.version_id, Some(&value));
    }
    let root = crate::processes::configured_game_root(Path::new(&data.config.game_directory))?;
    let directory = match kind {
        "game" => root,
        "instances" => safe_join(&root, "instances")?,
        "version" => {
            let id = version_id.ok_or("未指定版本")?;
            validate_id(id)?;
            safe_join(&root, &format!("versions/{id}"))?
        }
        _ => return Err("不支持的文件夹类型".into()),
    };
    crate::instances::checked_absolute(&directory)
}

#[tauri::command]
pub async fn open_folder(
    app: AppHandle,
    state: Shared<'_>,
    kind: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let folder_error = |detail: String| crate::errors::AppError::new("storage.folderUnavailable").with_detail(detail);
            let directory = registered_folder(&state, &kind, version_id.as_deref(), instance_id.as_deref()).map_err(folder_error)?;
            // Looking up a stale registered instance should not create its directory.
            if !matches!(kind.as_str(), "instance" | "gameLogs") {
                std::fs::create_dir_all(&directory).map_err(|error| folder_error(error.to_string()))?;
            }
            if !directory.is_dir() { return Err(folder_error("实例目录不存在".into())); }
            app.opener().open_path(crate::storage::display_profile_path(&directory), None::<&str>)
                .map_err(|error| folder_error(error.to_string()))
        })
        .await
}

#[tauri::command]
pub async fn start_microsoft_login(
    state: Shared<'_>,
    auth: State<'_, Arc<crate::auth::AuthService>>,
    request_id: Option<String>,
) -> Result<crate::auth::DeviceLogin, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let client_id =
                crate::auth_commands::effective_client_id(&state.snapshot()?.config, builtin_client_id());
            auth.begin_microsoft(&client_id).await
        })
        .await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod scoped_settings_save_tests;
