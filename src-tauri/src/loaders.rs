//! Loader APIs are consumed from their publishers. No installer source is bundled.

use crate::{
    errors::loaders::OPTIFINE_ONLINE_UNAVAILABLE,
    loader_installer::{heavyweight_loader, log_loader_error},
    loader_profiles::{check_loader_destination, controlled_loader_fetch, library_progress, prepare_loader_profiles, validate_profile, write_profile},
    loader_versions::{choose_loader_version, loader_name, loader_versions, refuse_unsupported_build, unavailable_version},
    merged_profile::version_numbers, minecraft, optifine::refuse_online_optifine, state::LauncherState,
    storage::validate_id,
};
use serde::Serialize;
use serde_json::json;
use std::{path::Path, sync::Arc};
use tauri::AppHandle;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoaderInstallResult {
    pub version_id: String,
    pub loader: String,
    pub loader_version: String,
    /// The backup taken before an OptiFine import switched an instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_id: Option<String>,
}

async fn lightweight_loader(
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    game_version: &str,
    version: &str,
    root: &Path,
) -> Result<String, String> {
    let base = if loader == "fabric" {
        "https://meta.fabricmc.net/v2"
    } else {
        "https://meta.quiltmc.org/v3"
    };
    let url = format!("{base}/versions/loader/{game_version}/{version}/profile/json");
    let bytes = controlled_loader_fetch(&state.control, crate::metadata_fetch::fetch_bytes(state.client()?, &url, 8 * 1024 * 1024))
        .await
        .map_err(|error| unavailable_version(loader, game_version, version, error))?;
    let mut profile = crate::sources::parse_json(&bytes)?;
    validate_profile(&profile, game_version)?;
    let class = profile["mainClass"].as_str().unwrap_or_default();
    let expected = if loader == "fabric" {
        "net.fabricmc."
    } else {
        "org.quiltmc."
    };
    if !class.starts_with(expected) {
        return Err("加载器官方 API 返回了非预期启动入口".into());
    }
    profile.as_object_mut().ok_or("加载器 profile 缺少 ID")?.insert("launcherMetadata".into(), json!({
        "source":url,"loader":loader,"loaderVersion":version,"officialVanillaBase":game_version
    }));
    prepare_loader_profiles(state, root, None, &mut profile, &library_progress(app, state)).await?;
    state.control.checkpoint().await?;
    write_profile(state, root, &profile)
}

/// Callers already holding state.operation (e.g. modpack installation) use this.
pub async fn install_loader_inner(
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    game_version: &str,
    loader_version: &str,
) -> Result<LoaderInstallResult, String> {
    // Resource and pack installs also carry their own transfer futures on the task stack.
    Box::pin(install_loader_resolving(state, app, loader, game_version, loader_version, &|_| {})).await
}

/// `resolved` hears the exact loader version before anything is installed,
/// so a task that asked for "latest" can record what it chose (U0256).
async fn install_loader_resolving(
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    game_version: &str,
    loader_version: &str,
    resolved: &(dyn Fn(&str) + Sync),
) -> Result<LoaderInstallResult, String> {
    let version = resolve_loader_install(state, loader, game_version, loader_version).await?;
    resolved(&version);
    state.control.checkpoint().await?;
    let root = crate::instance_guards::require_install_root_stopped(state, &state.snapshot()?.config)?;
    let (_, base) = minecraft::install(state, app, game_version).await?;
    let id = match loader {
        "fabric" | "quilt" => lightweight_loader(state, app, loader, game_version, &version, &root).await?,
        "forge" | "neoforge" => heavyweight_loader(state, app, loader, game_version, &version, &root, &base).await?,
        _ => return Err(OPTIFINE_ONLINE_UNAVAILABLE.into()),
    };
    crate::launcher_log::log(
        app,
        state,
        "info",
        format!("{loader} {version} 安装完成：{id}；依赖已下载并校验"),
    );
    crate::launcher_log::progress(
        app,
        state,
        &id,
        "complete",
        1,
        1,
        0,
        0,
        format!("{loader} 安装完成"),
    );
    Ok(LoaderInstallResult {
        version_id: id,
        loader: loader.into(),
        loader_version: version,
        backup_id: None,
    })
}

/// Settles which build a loader install uses, before anything is downloaded
/// or run. OptiFine is refused first: it is never installed online.
async fn resolve_loader_install(
    state: &LauncherState,
    loader: &str,
    game_version: &str,
    loader_version: &str,
) -> Result<String, String> {
    loader_name(loader)?;
    validate_id(game_version)?;
    refuse_online_optifine(loader)?;
    refuse_unsupported_build(loader, game_version, loader_version)?;
    // Older Forge installers can be unpacked without Java.
    if loader == "neoforge" || (loader == "forge" && version_numbers(game_version) >= vec![1, 13]) {
        crate::network::Settings::from_config(&state.snapshot()?.config)
            .and_then(|proxy| proxy.installer_args())
            .map_err(|error| error.code().to_owned())?;
    }
    let pin = (!matches!(loader_version, "" | "latest")).then_some(loader_version);
    let root = crate::storage::configured_game_root(Path::new(&state.snapshot()?.config.game_directory))?;
    if let Some(build) = pin {
        check_loader_destination(&root, loader, game_version, build)?;
    }
    // Cancellation must interrupt a stalled list request and stop any fallback.
    let choices = controlled_loader_fetch(&state.control, loader_versions(state, loader, game_version, pin)).await?;
    let build = choose_loader_version(loader, game_version, &choices, loader_version)?;
    if pin != Some(build.as_str()) {
        check_loader_destination(&root, loader, game_version, &build)?;
    }
    Ok(build)
}

pub(crate) fn loader_retry(loader: &str, game_version: &str, loader_version: &str) -> crate::downloads::RetryRequest {
    crate::downloads::RetryRequest::Loader {
        loader: loader.into(),
        game_version: game_version.into(),
        loader_version: loader_version.into(),
    }
}

/// Installs a loader for task `task`, recording the version it resolved.
pub(crate) async fn install_loader_recorded(
    state: &LauncherState,
    app: &AppHandle,
    task: &str,
    loader: &str,
    game_version: &str,
    loader_version: &str,
) -> Result<LoaderInstallResult, String> {
    let record = |version: &str| state.control.set_retry(task, Some(loader_retry(loader, game_version, version)));
    install_loader_resolving(state, app, loader, game_version, loader_version, &record).await
}

/// A loader install retried from the Downloads page: queued behind the
/// operation lock, then the same install as the interactive one.
pub(crate) async fn run_queued_loader(
    app: AppHandle,
    state: Arc<LauncherState>,
    task: String,
    loader: String,
    game_version: String,
    loader_version: String,
) {
    let result = state
        .control
        .run_queued(&state.operation, &task, || {
            install_loader_recorded(&state, &app, &task, &loader, &game_version, &loader_version)
        })
        .await;
    if let Some(Err(error)) = result {
        log_loader_error(&app, &state, &error);
    }
}

#[cfg(test)]
mod tests;
