//! What the pages about mods and packs share between Modrinth and CurseForge.

use crate::{
    errors::{AppError, AppResult, expected, resources::{DISCOVER_REQUEST_INVALID, SEARCH_PAGE_LIMIT, VERSION_PAGE_LIMIT}},
    models::{ResourceProjectDetails, ResourceVersion},
    modrinth_api::is_zero,
    resource_request::{ResourceKind, ResourceRequest, ResourceTarget as ReservedTarget, resource_file_name},
    state::LauncherState,
    storage::{linked, validate_id},
    version_context::{context_for_version_for, resource_directory},
};
use serde::Serialize;
use std::{fs, path::PathBuf};
use tauri::{AppHandle, Emitter};

pub(crate) const MAX_RESOURCE_BYTES: u64 = 1024 * 1024 * 1024;

/// In-memory proofs for a staged Modrinth plan. Only the resulting path
/// reservations need to survive in the existing undo journal.
#[derive(Clone, Default)]
pub(crate) struct BatchPlan {
    /// A compatible replacement for an unpinned, enabled dependency is allowed.
    pub flexible: Vec<(String, String)>,
    pub excludes: Vec<(String, Option<String>)>,
    pub enabled: Vec<(String, String)>,
    pub removed: Vec<(String, String, String)>,
    /// Exact Modrinth version IDs needed when restoring removed files.
    pub restore_pins: Vec<String>,
    pub restore_excludes: Vec<(Option<String>, Option<String>)>,
    pub replacements: Vec<(String, String, String)>,
}

impl BatchPlan {
    fn forbids(&self, project: &str, version: &str) -> bool {
        self.excludes.iter().any(|(id, pin)| id == project && pin.as_deref().is_none_or(|v| v == version))
    }

    pub(crate) fn replaces_flexible(&self, earlier: &Self, path: &str) -> bool {
        self.removed.iter().any(|(project, _, old)| old == path &&
            earlier.flexible.iter().any(|(id, kept)| kept == old && id == project))
    }

    pub(crate) fn compatible_with(&self, earlier: &Self, kept: &mut Vec<String>) -> bool {
        if self.enabled.iter().any(|(id, version)| earlier.forbids(id, version)) {
            return false;
        }
        // Restoring an older version must wait until its new consumer is undone.
        for (id, version, path) in &earlier.removed {
            if self.forbids(id, version) {
                kept.push(path.clone());
            }
        }
        true
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ResourceInstall {
    pub name: String,
    pub file_name: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub dependency_count: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub changed_count: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub already_installed: bool,
    /// Files this plan relied on without replacing them. An earlier item
    /// that supplied one cannot be undone while it is still needed.
    #[serde(skip)]
    pub(crate) kept_files: Vec<String>,
    #[serde(skip)]
    pub(crate) batch_plan: BatchPlan,
    /// Replaced local filename, verified Modrinth version ID and display name.
    #[serde(skip)]
    pub(crate) verified_updates: Vec<(String, String, String)>,
}

/// Resource transfers use the same progress/task channel as the loader phase.
pub(super) struct ResourceProgress {
    app: Option<AppHandle>,
    version_id: String,
    plan: std::sync::Mutex<Option<ResourceTotals>>,
}

#[derive(Default)]
pub(crate) struct ResourceTotals {
    files: usize,
    bytes: u64,
    verified_files: usize,
    verified_bytes: u64,
}

impl ResourceProgress {
    pub(crate) fn new(app: Option<&AppHandle>, version_id: &str) -> Self {
        Self {
            app: app.cloned(),
            version_id: version_id.into(),
            plan: std::sync::Mutex::new(None),
        }
    }

    pub(crate) fn begin_plan(&self, state: &LauncherState, files: impl Iterator<Item = (u64, bool)>) -> Result<(), String> {
        let mut plan = ResourceTotals::default();
        for (size, kept) in files {
            plan.files += 1;
            plan.bytes = plan.bytes.checked_add(size).ok_or("资源文件总大小超出限制")?;
            if kept {
                plan.verified_files += 1;
                plan.verified_bytes += size;
            }
        }
        self.emit(state, "resource-download", 0, plan.files, 0, plan.bytes, "检查资源及必需前置");
        *self.plan.lock().unwrap() = Some(plan);
        Ok(())
    }

    pub(crate) fn emit(
        &self,
        state: &LauncherState,
        stage: &str,
        completed: usize,
        total: usize,
        bytes_completed: u64,
        bytes_total: u64,
        message: &str,
    ) {
        let mut event = crate::models::ProgressEvent {
            task_id: String::new(),
            operation: String::new(),
            version_id: self.version_id.clone(),
            stage: stage.into(),
            completed,
            total,
            bytes_completed,
            bytes_total,
            message: message.into(),
        };
        if let Some(plan) = self.plan.lock().unwrap().as_mut() {
            // The transaction transfers one file at a time.
            event.bytes_completed = plan.verified_bytes;
            if stage == "resource-download" {
                event.bytes_completed += bytes_completed;
                if completed == 1 {
                    plan.verified_files += 1;
                    plan.verified_bytes += bytes_total;
                }
            }
            event.completed = plan.verified_files;
            event.total = plan.files;
            event.bytes_total = plan.bytes;
        }
        if let (Some(event), Some(app)) = (state.control.record_progress(event), &self.app) {
            let _ = app.emit("launcher://progress", event);
        }
    }

    pub(crate) fn stage(&self, state: &LauncherState, stage: &str, message: &str) {
        self.emit(state, stage, 0, 0, 0, 0, message);
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalResource {
    pub name: String,
    pub file_name: String,
    pub path: String,
    pub enabled: bool,
    pub size: u64,
    /// Modification time in ms, so a file replaced under the same name gets a new revision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) metadata: Option<crate::mod_metadata::ModMetadata>,
}

/// The project drawer shows this many versions before its "load more" action.
pub(crate) const PROJECT_VERSION_PAGE: usize = 30;
/// Version paging stops here; older versions stay on the project page.
pub(crate) const MAX_PROJECT_VERSION_OFFSET: usize = 300;

/// The project details plus whether the source has older versions the drawer
/// can still request. `details` is flattened, so the initial response keeps its
/// existing shape.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDetailsPage {
    #[serde(flatten)]
    pub details: ResourceProjectDetails,
    pub has_more_versions: bool,
}

/// One appended page of project versions.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceVersionPage {
    pub versions: Vec<ResourceVersion>,
    pub has_more: bool,
}

pub(crate) fn version_offset(value: Option<u32>) -> AppResult<usize> {
    let offset = value.unwrap_or(0) as usize;
    if offset > MAX_PROJECT_VERSION_OFFSET {
        return Err(expected(VERSION_PAGE_LIMIT));
    }
    Ok(offset)
}

pub(crate) struct ResourceTarget {
    pub(crate) directory: PathBuf,
    pub(crate) minecraft: String,
    pub(crate) loader: Option<String>,
    pub(crate) detected_loader: Option<String>,
}

pub(crate) fn resource_target(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
) -> AppResult<ResourceTarget> {
    let data = state.snapshot()?;
    let instance = crate::instance_paths::target_instance(&data, version_id, instance_id)?;
    let directory = resource_directory(&data, version_id, instance_id, kind)?;
    let root = crate::manifests::metadata_root(&data, instance)?;
    let (minecraft, detected_loader) = context_for_version_for(state, &root, version_id)?;
    let detected_loader = detected_loader.filter(|loader| loader != "optifine");
    let loader = if kind == ResourceKind::Mod {
        Some(detected_loader.clone().ok_or_else(|| {
            AppError::new("resource.loaderRequired")
                .with_param("versionId", version_id)
                .with_detail("当前是原版 Minecraft，无法加载模组。请创建或选择带加载器的实例。")
        })?)
    } else {
        None
    };
    Ok(ResourceTarget {
        directory,
        minecraft,
        loader,
        detected_loader,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceContext {
    pub game_version: String,
    pub loader: Option<String>,
}

impl ResourceContext {
    pub(crate) fn mod_loader(&self) -> Option<&str> {
        self.loader.as_deref().filter(|loader| *loader != "optifine")
    }
}

pub(crate) fn resource_context(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> AppResult<ResourceContext> {
    let data = state.snapshot()?;
    let instance = crate::instance_paths::target_instance(&data, version_id, instance_id)?;
    resource_directory(&data, version_id, instance_id, ResourceKind::Mod)?;
    let root = crate::manifests::metadata_root(&data, instance)?;
    let (game_version, loader) = context_for_version_for(state, &root, version_id)?;
    Ok(ResourceContext {
        game_version,
        loader,
    })
}

/// Version-folder IDs can be reused. A replacement registration gets a new
/// creation time, and changing isolation changes the resolved content path.
pub(crate) fn bind_install_target(
    state: &LauncherState, task: &str, request: &ResourceRequest, created: bool,
) -> AppResult<()> {
    let destination = install_destination(&state.snapshot()?, request)?;
    state.control.bind_resource_destination(task, destination, created.then(|| request.clone()))?;
    Ok(())
}

pub(crate) fn install_destination(data: &crate::models::Persisted, request: &ResourceRequest) -> AppResult<String> {
    let ReservedTarget::Existing { version_id, instance_id, .. } = &request.target else {
        return Err(crate::downloads::RETRY_UNSUPPORTED.into());
    };
    let instance = crate::instance_paths::target_instance(data, version_id, instance_id.as_deref())?;
    let registration = instance.map(|item| (&item.id, &item.created_at));
    let kind = ResourceKind::parse(&request.resource_type)?;
    let directory = resource_directory(data, version_id, instance_id.as_deref(), kind)?;
    let identity = serde_json::to_vec(&(directory, registration)).map_err(|error| error.to_string())?;
    Ok(crate::storage::sha256_bytes(&identity))
}

/// The file a request for the latest one resolved to.
pub(crate) enum Pin<'a> {
    Modrinth(&'a str),
    Curseforge(u64),
}

/// Records the file this run chose, so a retry of a request for the latest
/// file installs the same one.
pub(crate) fn pin_retry(state: &LauncherState, task: &str, request: &ResourceRequest, pin: Pin<'_>) {
    let mut request = request.clone();
    let (ReservedTarget::Existing { file_id, resource_version_id, .. } | ReservedTarget::Create { file_id, resource_version_id, .. }) =
        &mut request.target;
    match pin {
        Pin::Modrinth(id) => *resource_version_id = Some(id.to_owned()),
        Pin::Curseforge(id) => *file_id = Some(id),
    }
    state.control.set_retry(task, Some(crate::downloads::RetryRequest::Resource { request }));
}

pub(crate) const SEARCH_PAGE_SIZE: u32 = 24;
pub(crate) const SEARCH_LIMIT_MAX: u32 = 50;
/// CurseForge indexes search results from zero and rejects index + pageSize
/// above 10000; Modrinth paging is bounded the same way for the launcher.
pub(crate) const SEARCH_INDEX_LIMIT: u64 = 10_000;

pub(crate) fn invalid_request(reason: impl std::fmt::Display) -> String {
    format!("{DISCOVER_REQUEST_INVALID}{reason}")
}

pub(crate) fn search_limit(value: Option<u32>) -> Result<u32, String> {
    let limit = value.unwrap_or(SEARCH_PAGE_SIZE);
    if !(1..=SEARCH_LIMIT_MAX).contains(&limit) {
        return Err(invalid_request(format!("每页数量须为 1 到 {SEARCH_LIMIT_MAX}")));
    }
    Ok(limit)
}

pub(crate) fn search_offset(value: Option<u32>, limit: u32) -> Result<u32, String> {
    let offset = value.unwrap_or(0);
    if u64::from(offset) + u64::from(limit) > SEARCH_INDEX_LIMIT {
        return Err(SEARCH_PAGE_LIMIT.into());
    }
    Ok(offset)
}

/// The next index after a page of `received` raw hits. A source that answers
/// with more than it was asked for does not move paging past the request.
pub(crate) fn next_search_offset(offset: u32, limit: u32, received: usize) -> u32 {
    offset + u32::try_from(received).unwrap_or(u32::MAX).min(limit)
}

pub(crate) fn modrinth_sort(value: Option<&str>) -> Result<&'static str, String> {
    match value.unwrap_or("relevance") {
        "relevance" => Ok("relevance"),
        "downloads" => Ok("downloads"),
        "follows" => Ok("follows"),
        "newest" => Ok("newest"),
        "updated" => Ok("updated"),
        _ => Err(invalid_request("不支持的 Modrinth 排序方式")),
    }
}

/// The CurseForge `sortField` and `sortOrder` of a Discover sort. The keys
/// Modrinth shares (downloads, updated) mean the same order on both sources;
/// names read from A to Z, every other order is largest or newest first.
pub(crate) fn curseforge_sort(value: Option<&str>) -> Result<(u32, &'static str), String> {
    match value.unwrap_or("downloads") {
        "featured" => Ok((1, "desc")),
        "popularity" => Ok((2, "desc")),
        // The pre-fix keys stay accepted for callers of the older command shape.
        "updated" | "lastUpdated" => Ok((3, "desc")),
        "name" => Ok((4, "asc")),
        "downloads" | "totalDownloads" => Ok((6, "desc")),
        _ => Err(invalid_request("不支持的 CurseForge 排序方式")),
    }
}

/// A validated Discover search: the parameters to send and the first index
/// they ask for. Building it sends nothing.
#[derive(Debug)]
pub(crate) struct SearchQuery {
    pub(crate) params: Vec<(String, String)>,
    pub(crate) offset: u32,
    pub(crate) limit: u32,
}

impl SearchQuery {
    #[cfg(test)]
    pub(crate) fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// File-state checks only; never opens the archive.
pub(crate) fn local_resource_without_metadata(
    path: PathBuf,
    kind: ResourceKind,
) -> Result<Option<(LocalResource, fs::Metadata)>, String> {
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法读取资源文件信息".into()),
    };
    if !metadata.is_file() || linked(&metadata) {
        return Ok(None);
    }
    let Some(file_name) = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
    else {
        return Ok(None);
    };
    let (original, enabled) = resource_file_name(&file_name);
    if !kind.accepts(original) || validate_id(&file_name).is_err() {
        return Ok(None);
    }
    Ok(Some((LocalResource {
        name: original.to_owned(),
        file_name,
        path: path.to_string_lossy().into_owned(),
        enabled,
        size: metadata.len(),
        modified_ms: metadata.modified().ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|time| time.as_millis() as u64),
        metadata: None,
    }, metadata)))
}
