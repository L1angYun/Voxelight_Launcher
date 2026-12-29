//! Modrinth installation and resource management share the launcher's game directory rules.

use crate::{
    errors::{AppError, AppResult, expected, resources::no_compatible_version},
    modrinth_api::{Project, Version, api_json, client, compatible, primary_file, project_versions},
    resource_catalog::{Pin, ResourceContext, ResourceInstall, ResourceProgress, pin_retry, resource_context, resource_target},
    resource_deletion::require_resource_stopped,
    resource_projects::{all_project_versions, version_lite},
    resource_request::{ResourceKind, ResourceRequest, ResourceSource, ResourceTarget as ReservedTarget, identifier, validate_resource_request},
    resource_support::ModSupportPage,
    resource_targets::{ResourceInstanceResult, create_resource_instance_then_install, manifest_releases, prepared_version, resource_create_folder, target_candidates, with_free_folder_name},
    resource_tasks::{task_metadata, with_reserved_resource_task},
    state::LauncherState,
};
use serde_json::Value;
use std::sync::Arc;
use tauri::{AppHandle, State};

#[tauri::command]
pub async fn get_resource_context(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> AppResult<ResourceContext> {
    // Discover asks once per instance; reading version profiles stays off the main thread.
    let shared = state.inner().clone();
    tokio::task::spawn_blocking(move || resource_context(&shared, &version_id, instance_id.as_deref()))
        .await
        .unwrap_or_else(|error| Err(crate::errors::expected(error.to_string())))
}

#[tauri::command]
pub(crate) async fn get_mod_support(
    state: tauri::State<'_, Arc<LauncherState>>,
    source: ResourceSource,
    project_id: String,
    offset: Option<u32>,
) -> AppResult<ModSupportPage> {
    let offset = offset.unwrap_or(0);
    match source {
        ResourceSource::Modrinth => {
            crate::resource_projects::modrinth_mod_support(&state, &project_id, offset).await
        }
        ResourceSource::Curseforge => {
            crate::curseforge_projects::curseforge_mod_support(&state, &project_id, offset).await
        }
    }
}

fn require_modrinth(source: &str) -> AppResult<()> {
    if source == "modrinth" {
        Ok(())
    } else {
        Err(AppError::new("resource.sourceUnsupported")
            .with_detail("此来源暂不支持自动规划安装位置，请先创建带加载器的实例。"))
    }
}

#[tauri::command]
pub async fn resolve_resource_targets(
    state: tauri::State<'_, Arc<LauncherState>>,
    source: String,
    project_id: String,
    resource_type: String,
    resource_version_id: Option<String>,
    file_id: Option<u64>,
    request_id: Option<String>,
) -> AppResult<crate::resource_targets::ResourceTargetPlan> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            if source == "curseforge" && resource_version_id.is_none() {
                let file_id = file_id.ok_or_else(|| expected("请选择要安装的 CurseForge 文件"))?;
                return crate::curseforge::resolve_pinned_targets(&state, &project_id, &resource_type, file_id).await;
            }
            require_modrinth(&source)?;
            if file_id.is_some() { return Err(expected("资源文件标识无效")); }
            let kind = ResourceKind::parse(&resource_type)?;
            identifier(&project_id)?;
            if let Some(id) = resource_version_id.as_deref() { identifier(id)?; }
            let api = client(&state, false)?;
            let project: Project = api_json(&api, &format!("project/{project_id}"), &[]).await?;
            if project.project_type != kind.project_type() {
                return Err(expected("资源项目类型与所选分类不一致，已拒绝安装"));
            }
            if let Some(id) = resource_version_id.as_deref() {
                let version = fetch_pinned_modrinth_version(&api, id, &project.id, kind).await?;
                return resolve_plan(&state, &project, std::slice::from_ref(&version), kind, true, crate::manifests::manifest(&state)).await;
            }
            let versions = all_project_versions(&api, &project.id).await?;
            resolve_resource_targets_inner(
                &state,
                &project,
                &versions,
                kind,
                crate::manifests::manifest(&state),
            )
            .await
        })
        .await
}

async fn resolve_resource_targets_inner(
    state: &LauncherState,
    project: &Project,
    versions: &[Version],
    kind: ResourceKind,
    manifest: impl std::future::Future<Output = Result<Value, String>>,
) -> AppResult<crate::resource_targets::ResourceTargetPlan> {
    resolve_plan(state, project, versions, kind, false, manifest).await
}

async fn resolve_plan(
    state: &LauncherState,
    project: &Project,
    versions: &[Version],
    kind: ResourceKind,
    pinned: bool,
    manifest: impl std::future::Future<Output = Result<Value, String>>,
) -> AppResult<crate::resource_targets::ResourceTargetPlan> {
    let metadata: Vec<_> = versions.iter().map(version_lite).collect();
    // A release manifest is needed to suggest a new profile, not to install
    // into a target whose local game/loader metadata is already compatible.
    let manifest = manifest_releases(manifest.await);
    let targets = target_candidates(state)?;
    if pinned {
        let [version] = metadata.as_slice() else {
            return Err(expected("Modrinth 项目或版本不存在"));
        };
        return Ok(with_free_folder_name(state, crate::resource_targets::build_pinned_plan(
            &project.id, &project.title, &project.project_type, kind, &targets, version, &manifest,
        )));
    }
    Ok(with_free_folder_name(state, crate::resource_targets::build_plan(
        &project.id,
        &project.title,
        &project.project_type,
        kind,
        &targets,
        &metadata,
        &manifest,
    )))
}

/// What a resource install produced.
pub(crate) enum ResourceOutcome {
    Installed(ResourceInstall),
    Created(ResourceInstanceResult),
}

impl ResourceOutcome {
    pub(crate) fn installed(self) -> AppResult<ResourceInstall> {
        match self {
            Self::Installed(install) => Ok(install),
            Self::Created(_) => Err("资源安装结果与请求不一致".into()),
        }
    }

    pub(crate) fn created(self) -> AppResult<ResourceInstanceResult> {
        match self {
            Self::Created(result) => Ok(result),
            Self::Installed(_) => Err("资源安装结果与请求不一致".into()),
        }
    }
}

/// The one path every resource install takes, from the four commands and from
/// a retry: the reserved request alone decides the source and the target.
pub(crate) async fn run_resource_request(
    state: &Arc<LauncherState>,
    app: Option<&AppHandle>,
    task: &str,
    request: ResourceRequest,
) -> AppResult<ResourceOutcome> {
    validate_resource_request(&request)?;
    let existing = matches!(request.target, ReservedTarget::Existing { .. });
    Ok(match (request.source, existing) {
        (ResourceSource::Modrinth, true) => ResourceOutcome::Installed(install_modrinth(state, app, task, request).await?),
        (ResourceSource::Curseforge, true) => {
            ResourceOutcome::Installed(crate::curseforge::install_curseforge(state, app, task, request).await?)
        }
        (ResourceSource::Modrinth, false) => ResourceOutcome::Created(create_with_modrinth(state, app, task, request).await?),
        (ResourceSource::Curseforge, false) => {
            ResourceOutcome::Created(crate::curseforge::create_with_pinned_file(state, app, task, request).await?)
        }
    })
}

/// A resource install retried from the Downloads page: the same path as the
/// first attempt, through the same reservation, claim and operation lock.
pub(crate) async fn run_queued_resource(app: AppHandle, state: Arc<LauncherState>, task: String, request: ResourceRequest) {
    if let Err(error) = run_resource_request(&state, Some(&app), &task, request).await {
        let message = error.detail.clone().unwrap_or_else(|| error.code.clone());
        // A payload refused before the claim still ends its task (no-op otherwise).
        state.control.finish(&task, Some(&message));
        crate::launcher_log::log(&app, &state, "error", message);
    }
}

#[tauri::command]
pub async fn create_instance_for_resource(
    app: AppHandle,
    state: tauri::State<'_, Arc<LauncherState>>,
    source: String,
    project_id: String,
    resource_type: String,
    resource_version_id: Option<String>,
    file_id: Option<u64>,
    game_version: String,
    loader: String,
    loader_version: Option<String>,
    name: String,
    task_id: String,
    request_id: Option<String>,
) -> AppResult<ResourceInstanceResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let request = if source == "curseforge" && resource_version_id.is_none() {
                let file_id = file_id.ok_or_else(|| expected("请选择要安装的 CurseForge 文件"))?;
                ResourceRequest {
                    source: ResourceSource::Curseforge, project_id, resource_type,
                    target: ReservedTarget::Create { game_version, loader, loader_version, name, file_id: Some(file_id), resource_version_id: None },
                }
            } else {
                require_modrinth(&source)?;
                if file_id.is_some() { return Err(expected("资源文件标识无效")); }
                ResourceRequest {
                    source: ResourceSource::Modrinth, project_id, resource_type,
                    target: ReservedTarget::Create { game_version, loader, loader_version, name, file_id: None, resource_version_id },
                }
            };
            run_resource_request(state.inner(), Some(&app), &task_id, request).await?.created()
        })
        .await
}

async fn create_with_modrinth(
    state: &Arc<LauncherState>,
    app: Option<&AppHandle>,
    task: &str,
    request: ResourceRequest,
) -> AppResult<ResourceInstanceResult> {
    let ReservedTarget::Create { game_version, loader, loader_version, name, resource_version_id, .. } = request.target.clone() else {
        return Err("资源文件标识无效".into());
    };
    let (project_id, resource_type, retry) = (request.project_id.clone(), request.resource_type.clone(), request.clone());
    with_reserved_resource_task(state, task, request, async {
        let kind = ResourceKind::parse(&resource_type)?;
        let name = resource_create_folder(state, &name, &game_version)?;
        let progress = ResourceProgress::new(app, &game_version);
        progress.stage(state, "resource-preflight", "检查资源及必需前置");
        let api = client(state, false)?;
        let project: Project = task_metadata(state, api_json(&api, &format!("project/{project_id}"), &[])).await?;
        if project.project_type != kind.project_type() {
            return Err(expected("资源项目类型与所选分类不一致，已拒绝安装"));
        }
        let resource_loader = (kind == ResourceKind::Mod).then_some(loader.as_str());
        let selected = if let Some(id) = resource_version_id.as_deref() {
            let selected = task_metadata(state, fetch_pinned_modrinth_version(&api, id, &project.id, kind)).await?;
            let lite = version_lite(&selected);
            // A "latest" Create of a shader or resource pack accepts any allowed
            // loader for its game version; its pinned retry accepts that version too.
            if kind == ResourceKind::Mod
                || crate::resource_targets::validate_request(std::slice::from_ref(&lite), kind, &loader, &game_version).is_err()
            {
                crate::resource_targets::validate_pinned_creation_pair(&lite, kind, &loader, &game_version)?;
            }
            selected
        } else {
            let versions = task_metadata(state, project_versions(&api, &project.id, &game_version, resource_loader)).await?;
            let metadata: Vec<_> = versions.iter().map(version_lite).collect();
            let chosen =
                crate::resource_targets::validate_request(&metadata, kind, &loader, &game_version)?;
            let selected = versions
                .iter()
                .find(|version| version.id == chosen.id)
                .cloned()
                .ok_or_else(|| no_compatible_version(&game_version, resource_loader))?;
            if selected.project_id != project.id {
                return Err(expected("Modrinth 版本与项目标识不一致"));
            }
            pin_retry(state, task, &retry, Pin::Modrinth(&selected.id));
            selected
        };
        crate::resource_transactions::preflight(
            state,
            &api,
            selected.clone(),
            &game_version,
            resource_loader,
            kind,
        )
        .await?;
        state.control.checkpoint().await?;
        progress.stage(state, "resource-loader", "安装 Minecraft 及加载器");
        let parents = crate::loader_parents::LoaderParents::before_active_install(state);
        let version_id = match prepared_version() {
            Some(version_id) => version_id,
            None => {
                let app = app.ok_or_else(|| AppError::from("创建实例需要启动器窗口"))?;
                if loader == "vanilla" {
                    crate::minecraft::install(state, app, &game_version).await?;
                    game_version.clone()
                } else {
                    crate::loaders::install_loader_inner(
                        state,
                        app,
                        &loader,
                        &game_version,
                        loader_version.as_deref().unwrap_or("latest"),
                    )
                    .await?
                    .version_id
                }
            }
        };
        progress.stage(state, "resource-create", "创建实例");
        let install_state = state.clone();
        let install_app = app.cloned();
        create_resource_instance_then_install(
            state,
            task,
            name.clone(),
            version_id.clone(),
            parents.derived_from(&version_id, &name),
            move |instance| async move {
                let version_id = instance.version_id.clone();
                require_resource_stopped(&install_state, &version_id, Some(&instance.id))?;
                let target =
                    resource_target(&install_state, &version_id, Some(&instance.id), kind)?;
                let resource_progress = ResourceProgress::new(install_app.as_ref(), &version_id);
                let install = crate::resource_transactions::install(
                    &install_state,
                    &target.directory,
                    &target.minecraft,
                    target.loader.as_deref(),
                    &project.title,
                    selected,
                    kind,
                    true,
                    Some(&resource_progress),
                )
                .await?;
                resource_progress.emit(
                    &install_state,
                    "complete",
                    1,
                    1,
                    0,
                    0,
                    "实例及资源安装完成",
                );
                Ok(install)
            },
        )
        .await
    }).await
}

async fn fetch_pinned_modrinth_version(
    api: &reqwest::Client,
    id: &str,
    project_id: &str,
    kind: ResourceKind,
) -> AppResult<Version> {
    identifier(id)?;
    let version = api_json(api, &format!("version/{id}"), &[]).await?;
    validate_pinned_file(&version, id, project_id, kind)?;
    Ok(version)
}

fn validate_pinned_file(version: &Version, requested: &str, project_id: &str, kind: ResourceKind) -> AppResult<()> {
    if version.project_id != project_id || version.id != requested {
        return Err("Modrinth 版本与项目标识不一致".into());
    }
    if !kind.accepts(&primary_file(version)?.filename) {
        return Err("资源文件扩展名与目标分类不一致".into());
    }
    Ok(())
}

pub(crate) fn validate_pinned_version(
    version: Version,
    requested: &str,
    project_id: &str,
    kind: ResourceKind,
    minecraft: &str,
    loader: Option<&str>,
) -> AppResult<Version> {
    validate_pinned_file(&version, requested, project_id, kind)?;
    if !compatible(&version, minecraft, loader) || kind == ResourceKind::Mod && loader.is_none() {
        return Err(no_compatible_version(minecraft, loader));
    }
    crate::resource_targets::validate_request(&[version_lite(&version)], kind, loader.unwrap_or("vanilla"), minecraft)?;
    Ok(version)
}

async fn select_modrinth_install_version(
    api: &reqwest::Client,
    project_id: &str,
    kind: ResourceKind,
    minecraft: &str,
    loader: Option<&str>,
    resource_version_id: Option<&str>,
) -> AppResult<Version> {
    if let Some(id) = resource_version_id {
        let version = fetch_pinned_modrinth_version(api, id, project_id, kind).await?;
        return validate_pinned_version(version, id, project_id, kind, minecraft, loader);
    }
    let versions = project_versions(api, project_id, minecraft, loader).await?;
    let metadata: Vec<_> = versions.iter().map(version_lite).collect();
    let chosen = crate::resource_targets::validate_request(
        &metadata, kind, loader.unwrap_or("vanilla"), minecraft,
    )?;
    let version = versions.into_iter().find(|version| version.id == chosen.id)
        .ok_or_else(|| no_compatible_version(minecraft, loader))?;
    if version.project_id != project_id {
        return Err("Modrinth 版本与项目标识不一致".into());
    }
    Ok(version)
}

pub(crate) async fn install_modrinth_for_state(
    app: &AppHandle,
    state: &Arc<LauncherState>,
    project_id: String,
    version_id: String,
    instance_id: String,
    resource_type: String,
    resource_version_id: Option<String>,
) -> Result<ResourceInstall, String> {
    let request = ResourceRequest {
        source: ResourceSource::Modrinth,
        project_id,
        resource_type,
        target: ReservedTarget::Existing {
            version_id,
            instance_id: Some(instance_id),
            file_id: None,
            resource_version_id,
        },
    };
    let task_id = state.control.reserve_resource(request.clone())?;
    match run_resource_request(state, Some(app), &task_id, request).await {
        Ok(outcome) => outcome
            .installed()
            .map_err(|error| error.detail.unwrap_or(error.code)),
        Err(error) => {
            state.control.cancel(&task_id);
            Err(error.detail.unwrap_or(error.code))
        }
    }
}

#[tauri::command]
pub async fn install_resource(
    app: AppHandle,
    state: tauri::State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    resource_version_id: Option<String>,
    task_id: String,
    request_id: Option<String>,
) -> AppResult<ResourceInstall> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let request = ResourceRequest {
                source: ResourceSource::Modrinth, project_id, resource_type,
                target: ReservedTarget::Existing { version_id, instance_id, file_id: None, resource_version_id },
            };
            run_resource_request(state.inner(), Some(&app), &task_id, request).await?.installed()
        })
        .await
}

async fn install_modrinth(
    state: &Arc<LauncherState>,
    app: Option<&AppHandle>,
    task: &str,
    request: ResourceRequest,
) -> AppResult<ResourceInstall> {
    let ReservedTarget::Existing { version_id, instance_id, resource_version_id, .. } = request.target.clone() else {
        return Err("资源文件标识无效".into());
    };
    let (project_id, resource_type, retry) = (request.project_id.clone(), request.resource_type.clone(), request.clone());
    with_reserved_resource_task(state, task, request, async {
        let kind = ResourceKind::parse(&resource_type)?;
        crate::resource_catalog::bind_install_target(state, task, &retry, false)?;
        require_resource_stopped(state, &version_id, instance_id.as_deref())?;
        let progress = ResourceProgress::new(app, &version_id);
        progress.stage(state, "resource-plan", "检查资源安装位置");
        let target = resource_target(state, &version_id, instance_id.as_deref(), kind)?;
        let api = client(state, false)?;
        // A cancel ends a stalled lookup at once, and a late answer starts no further lookup.
        let project: Project =
            state.control.during_cancellable_io(api_json(&api, &format!("project/{project_id}"), &[])).await??;
        if project.project_type != kind.project_type() {
            return Err("资源项目类型与所选分类不一致，已拒绝安装".into());
        }
        state.control.checkpoint().await?;
        let version = state.control.during_cancellable_io(select_modrinth_install_version(
            &api, &project.id, kind, &target.minecraft, target.loader.as_deref(), resource_version_id.as_deref(),
        )).await??;
        if resource_version_id.is_none() {
            pin_retry(state, task, &retry, Pin::Modrinth(&version.id));
        }
        let result = crate::resource_transactions::install(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            &project.title,
            version,
            kind,
            true,
            Some(&progress),
        ).await?;
        progress.emit(state, "complete", 1, 1, 0, 0, "资源安装完成");
        Ok(result)
    }).await
}

#[tauri::command]
pub async fn install_curseforge_resource(
    app: tauri::AppHandle,
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_id: Option<u64>,
    task_id: String,
    request_id: Option<String>,
) -> AppResult<ResourceInstall> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            use crate::resource_request::{ResourceRequest, ResourceSource, ResourceTarget};
            let request = ResourceRequest {
                source: ResourceSource::Curseforge, project_id, resource_type,
                target: ResourceTarget::Existing { version_id, instance_id, file_id, resource_version_id: None },
            };
            crate::resources::run_resource_request(state.inner(), Some(&app), &task_id, request)
                .await?
                .installed()
        })
        .await
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod c9_wiring;

#[cfg(test)]
mod c8_wiring;

#[cfg(test)]
mod local_metadata_regression;
