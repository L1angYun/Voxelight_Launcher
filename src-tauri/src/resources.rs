//! Modrinth installation and resource management share the launcher's game directory rules.
use crate::{
    downloads::{ResourceRequest, ResourceSource, ResourceTarget as ReservedTarget, CANCELLED},
    errors::{expected, AppError, AppResult},
    models::{
        Instance, Persisted, ResourceDependency, ResourceProject, ResourceProjectDetails,
        ResourceVersion,
    },
    storage::{safe_join, validate_id, LauncherState},
};
use futures_util::StreamExt;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha512};
use std::{
    collections::HashSet,
    fs,
    future::Future,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

#[path = "resource_transactions.rs"]
pub(crate) mod resource_transactions;

const API: &str = "https://api.modrinth.com/v2";
const MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;
const MAX_RESOURCE_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ResourceKind {
    Mod,
    ResourcePack,
    Shader,
}

impl ResourceKind {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "mod" => Ok(Self::Mod),
            "resourcepack" => Ok(Self::ResourcePack),
            "shader" => Ok(Self::Shader),
            "modpack" => Err("整合包需要解析清单、依赖及覆盖文件，当前不能直接安装。请使用专门的整合包导入流程。".into()),
            _ => Err("不支持的资源类型".into()),
        }
    }

    pub(crate) fn folder(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::Shader => "shaderpacks",
        }
    }

    fn project_type(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::ResourcePack => "resourcepack",
            Self::Shader => "shader",
        }
    }

    fn extension(self) -> &'static str {
        if self == Self::Mod {
            ".jar"
        } else {
            ".zip"
        }
    }

    pub(crate) fn accepts(self, name: &str) -> bool {
        name.to_ascii_lowercase().ends_with(self.extension())
    }
}

#[derive(Deserialize)]
struct Project {
    id: String,
    title: String,
    project_type: String,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    external_url: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Version {
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) version_type: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) version_number: String,
    #[serde(default)]
    pub(crate) project_id: String,
    #[serde(default)]
    pub(crate) date_published: String,
    pub(crate) game_versions: Vec<String>,
    #[serde(default)]
    pub(crate) loaders: Vec<String>,
    #[serde(default)]
    pub(crate) dependencies: Vec<Dependency>,
    #[serde(default)]
    pub(crate) environment: String,
    pub(crate) files: Vec<ResourceFile>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Dependency {
    pub(crate) dependency_type: String,
    pub(crate) project_id: Option<String>,
    pub(crate) version_id: Option<String>,
    #[serde(default)]
    pub(crate) file_name: Option<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct ResourceFile {
    pub(crate) filename: String,
    pub(crate) url: String,
    pub(crate) primary: bool,
    pub(crate) size: u64,
    pub(crate) hashes: FileHashes,
}

#[derive(Clone, Deserialize)]
pub(crate) struct FileHashes {
    pub(crate) sha512: String,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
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
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeleteResourcesResult {
    pub deleted: Vec<String>,
}

/// Resource transfers use the same progress/task channel as the loader phase.
pub(super) struct ResourceProgress {
    app: Option<AppHandle>,
    version_id: String,
    plan: std::sync::Mutex<Option<ResourceTotals>>,
}

#[derive(Default)]
struct ResourceTotals {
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

/// Uses the same version/instance selection as JVM launching.
pub(crate) fn resource_directory(
    data: &Persisted,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
) -> Result<PathBuf, String> {
    validate_id(version_id)?;
    // A request that names only a version still means the instance of that
    // version, exactly like launch. Otherwise a shared instance would receive
    // files in the version folder (or the reverse) depending on a global flag.
    let instance = crate::minecraft::target_instance(data, version_id, instance_id)?;
    if let Some(instance) = instance {
        if instance.version_id != version_id {
            return Err("所选实例和 Minecraft 版本不一致，请重新选择".into());
        }
    }
    let game_directory = crate::minecraft::game_directory(&data.config, version_id, instance)?;
    reject_links(&game_directory)?;
    safe_join(&game_directory, kind.folder())
}

/// Reject reparse points as well as ordinary links, including a linked game root.
fn reject_links(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("游戏目录必须为绝对路径".into());
    }
    for component in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(component) {
            if linked(&metadata) {
                return Err("资源目录包含符号链接或目录联接，拒绝访问外部目标".into());
            }
        }
    }
    Ok(())
}

pub(crate) fn linked(metadata: &fs::Metadata) -> bool {
    let is_link = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return is_link || metadata.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    is_link
}

fn identifier(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Modrinth 项目标识无效".into());
    }
    Ok(())
}

fn cdn_url(value: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(value).map_err(|_| "Modrinth 下载地址无效")?;
    let test_http = cfg!(test) && url.scheme() == "http" && url.port().is_some();
    if (url.scheme() != "https" && !test_http)
        || url.host_str() != Some("cdn.modrinth.com")
        || (!test_http && url.port_or_known_default() != Some(443))
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("只允许从 Modrinth 官方 CDN 的 HTTPS 地址下载资源".into());
    }
    Ok(url)
}

/// Test-only service addresses for this thread: the API bases, and the address
/// the CDN host names resolve to. Production uses the constants and HTTPS checks.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct TestEndpoints {
    pub(crate) modrinth_api: String,
    pub(crate) curseforge_api: String,
    pub(crate) cdn: std::net::SocketAddr,
    /// The version the Minecraft and loader step would produce; tests of the
    /// create path use it instead of installing a game.
    pub(crate) prepared_version: Option<String>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_ENDPOINTS: std::cell::RefCell<Option<TestEndpoints>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn test_endpoints() -> Option<TestEndpoints> {
    TEST_ENDPOINTS.with(|endpoints| endpoints.borrow().clone())
}

/// A test's stand-in for the Minecraft and loader install (never in a release build).
pub(crate) fn prepared_version() -> Option<String> {
    #[cfg(test)]
    return test_endpoints().and_then(|endpoints| endpoints.prepared_version).inspect(|_| {
        if let Some(write) = PREPARED_INSTALL.with(|hook| hook.borrow_mut().take()) {
            write();
        }
    });
    #[cfg(not(test))]
    None
}

#[cfg(test)]
thread_local! {
    /// What the stand-in install writes to the game folder, as the real
    /// install would (for example a loader folder it creates).
    pub(crate) static PREPARED_INSTALL: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// The Modrinth API base.
pub(super) fn modrinth_api() -> String {
    #[cfg(test)]
    if let Some(endpoints) = test_endpoints() {
        return endpoints.modrinth_api;
    }
    API.to_owned()
}

pub(super) fn client(state: &LauncherState, download: bool) -> Result<reqwest::Client, String> {
    let redirects = if download {
        crate::request_pacing::redirect_policy(
            |next, _| cdn_url(next).is_ok(),
            "重定向过多",
            "下载地址跳转到非 Modrinth CDN",
        )
    } else {
        reqwest::redirect::Policy::none()
    };
    let builder = reqwest::Client::builder()
        .user_agent(concat!(
            "VoxelightLauncher/",
            env!("CARGO_PKG_VERSION"),
            " (Tauri desktop)"
        ))
        .connect_timeout(Duration::from_secs(20))
        .redirect(redirects);
    let builder = if download { builder } else { builder.timeout(Duration::from_secs(60)) };
    #[cfg(test)]
    let builder = match test_endpoints() {
        Some(endpoints) => builder.resolve("cdn.modrinth.com", endpoints.cdn),
        None => builder,
    };
    crate::network::for_state_builder(state, builder)?
        .build()
        .map_err(|_| "无法建立 Modrinth 网络客户端".into())
}

pub(crate) const MODRINTH_UNREACHABLE: &str = "无法连接 Modrinth，请检查网络后重试";
pub(crate) const MODRINTH_READ_FAILED: &str = "读取 Modrinth 响应失败，请重试";
pub(crate) const MODRINTH_RATE_LIMITED: &str = "Modrinth 请求过于频繁，请稍后重试";
pub(crate) const MODRINTH_NOT_FOUND: &str = "Modrinth 项目或版本不存在";

/// The Modrinth API origin. Discover, installs and Lumen's approval cards share its cooldown.
pub(crate) fn modrinth_origin() -> Result<String, String> {
    let base = reqwest::Url::parse(&modrinth_api()).map_err(|_| MODRINTH_UNREACHABLE)?;
    Ok(crate::parts::origin(&base))
}

/// Keeps the wait a 429 or 503 answer asks for, for every later Modrinth request. True when
/// the answer is a rate limit rather than an ordinary failure.
pub(crate) fn record_modrinth_limit(origin: &str, response: &reqwest::Response) -> bool {
    if !matches!(response.status().as_u16(), 429 | 503) {
        return false;
    }
    let failure = crate::request_pacing::HttpFailure::from_response(response);
    failure.record(origin, Duration::from_millis(500));
    failure.status == 429 || failure.retry_after.is_some_and(|delay| !delay.is_zero())
}

/// All Modrinth API requests, including pack metadata and identification POSTs,
/// observe the same server deadline before processing their own response format.
pub(crate) async fn send_modrinth(
    request: reqwest::RequestBuilder,
    unavailable: &str,
) -> Result<reqwest::Response, String> {
    let origin = modrinth_origin()?;
    if crate::request_pacing::cooldown(&origin).is_some() {
        return Err(MODRINTH_RATE_LIMITED.into());
    }
    let response = request.send().await
        .map_err(|error| crate::network::proxy_auth_code(&error)
            .unwrap_or_else(|| unavailable.into()))?;
    if response.status() == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(crate::network::Error::Authentication.code().into());
    }
    if record_modrinth_limit(&origin, &response) {
        return Err(MODRINTH_RATE_LIMITED.into());
    }
    Ok(response)
}

async fn api_json<T: DeserializeOwned>(
    client: &reqwest::Client,
    endpoint: &str,
    query: &[(String, String)],
) -> Result<T, String> {
    let request = client.get(format!("{}/{endpoint}", modrinth_api())).query(query);
    let response = send_modrinth(request, MODRINTH_UNREACHABLE).await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(MODRINTH_NOT_FOUND.into());
    }
    if !response.status().is_success() {
        return Err(format!(
            "Modrinth 请求失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_METADATA_BYTES as u64)
    {
        return Err("Modrinth 元数据过大，已停止处理".into());
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| MODRINTH_READ_FAILED)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_METADATA_BYTES {
            return Err("Modrinth 元数据超过处理限制".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "Modrinth 返回的资源信息无法解析".into())
}

fn primary_file(version: &Version) -> Result<&ResourceFile, String> {
    version
        .files
        .iter()
        .find(|file| file.primary)
        .or_else(|| version.files.first())
        .ok_or_else(|| "该 Modrinth 版本没有可下载文件".into())
}

fn compatible(version: &Version, minecraft: &str, loader: Option<&str>) -> bool {
    version.game_versions.iter().any(|v| v == minecraft)
        && loader.is_none_or(|loader| version.loaders.iter().any(|v| v == loader))
}

pub(crate) fn published_later(candidate: &str, installed: &str) -> bool {
    let parse = chrono::DateTime::parse_from_rfc3339;
    matches!((parse(candidate), parse(installed)), (Ok(new), Ok(old)) if new > old)
}

async fn project_versions(
    client: &reqwest::Client,
    project_id: &str,
    minecraft: &str,
    loader: Option<&str>,
) -> Result<Vec<Version>, String> {
    identifier(project_id)?;
    let mut query = vec![
        (
            "game_versions".into(),
            serde_json::json!([minecraft]).to_string(),
        ),
        ("include_changelog".into(), "false".into()),
    ];
    if let Some(loader) = loader {
        query.push(("loaders".into(), serde_json::json!([loader]).to_string()));
    }
    let mut versions: Vec<Version> =
        api_json(client, &format!("project/{project_id}/version"), &query).await?;
    versions.retain(|version| compatible(version, minecraft, loader));
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(versions)
}

fn modrinth_dependencies(versions: &[Version]) -> Vec<ResourceDependency> {
    let mut dependencies = Vec::new();
    let mut seen = HashSet::new();
    for version in versions {
        for dependency in &version.dependencies {
            let Some(project_id) = dependency.project_id.clone() else {
                continue;
            };
            if project_id.is_empty() {
                continue;
            }
            let kind = match dependency.dependency_type.as_str() {
                "required" => "required",
                "optional" => "optional",
                "incompatible" => "incompatible",
                "embedded" => "embedded",
                _ => "unknown",
            };
            if seen.insert((project_id.clone(), kind.to_string())) {
                dependencies.push(ResourceDependency {
                    project_id,
                    kind: kind.into(),
                    name: dependency.file_name.clone(),
                });
            }
        }
    }
    dependencies
}

fn modrinth_details(
    project: Project,
    versions: Vec<Version>,
    context: Option<&ResourceContext>,
) -> ResourceProjectDetails {
    let dependencies = modrinth_dependencies(&versions);
    let mut game_versions = Vec::new();
    for version in &versions {
        for game in &version.game_versions {
            if !game_versions.contains(game) {
                game_versions.push(game.clone());
            }
        }
    }
    let needs_loader = project.project_type == "mod";
    ResourceProjectDetails {
        project: ResourceProject {
            project_id: project.id,
            slug: project.slug.unwrap_or_default(),
            title: project.title,
            description: project.description.unwrap_or_default(),
            icon_url: project.icon_url,
            downloads: project.downloads.unwrap_or(0),
            author: project.author.unwrap_or_default(),
            project_type: project.project_type,
            versions: game_versions,
            external_url: project.external_url,
        },
        versions: versions
            .into_iter()
            .map(|version| modrinth_version(version, context, needs_loader))
            .collect(),
        dependencies,
    }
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

pub(crate) const VERSION_PAGE_LIMIT: &str = "资源版本分页超过上限，请打开项目页面查看更早版本";

pub(crate) fn version_offset(value: Option<u32>) -> AppResult<usize> {
    let offset = value.unwrap_or(0) as usize;
    if offset > MAX_PROJECT_VERSION_OFFSET {
        return Err(expected(VERSION_PAGE_LIMIT));
    }
    Ok(offset)
}

fn modrinth_version(
    version: Version,
    context: Option<&ResourceContext>,
    needs_loader: bool,
) -> ResourceVersion {
    let matches = context.is_some_and(|target| {
        (!needs_loader || target.mod_loader().is_some())
            && compatible(
                &version,
                &target.game_version,
                target.mod_loader().filter(|_| needs_loader),
            )
    });
    ResourceVersion {
        id: version.id,
        name: version.name,
        version_number: version.version_number,
        date_published: version.date_published,
        game_versions: version.game_versions,
        loaders: version.loaders,
        compatible: matches,
    }
}

/// Fetches the project and every version the drawer may page through, using
/// exactly the same context filter and ordering as the initial details.
async fn modrinth_details_source(
    state: &LauncherState,
    project_id: &str,
    version_id: Option<&str>,
    instance_id: Option<&str>,
    resource_type: &str,
) -> AppResult<(Project, Vec<Version>, Option<ResourceContext>)> {
    let kind = if resource_type == "modpack" {
        ResourceKind::Mod
    } else {
        ResourceKind::parse(resource_type).map_err(|error| expected(invalid_request(error)))?
    };
    identifier(project_id).map_err(|error| expected(invalid_request(error)))?;
    let context = version_id
        .filter(|id| !id.is_empty())
        .and_then(|id| resource_context(state, id, instance_id).ok());
    let api = client(state, false).map_err(expected)?;
    let project: Project = api_json(&api, &format!("project/{project_id}"), &[])
        .await
        .map_err(expected)?;
    let expected_type = if resource_type == "modpack" {
        "modpack"
    } else {
        kind.project_type()
    };
    if project.project_type != expected_type {
        return Err(expected("资源项目类型与所选分类不一致，已拒绝安装"));
    }
    let filter = context.as_ref().filter(|target| {
        resource_type != "modpack" && (kind != ResourceKind::Mod || target.loader.is_some())
    });
    let versions = if let Some(target) = filter {
        project_versions(
            &api,
            &project.id,
            &target.game_version,
            target.mod_loader().filter(|_| kind == ResourceKind::Mod),
        )
        .await?
    } else {
        all_project_versions(&api, &project.id).await?
    };
    Ok((project, versions, context))
}

pub(crate) async fn modrinth_details_for_state(
    state: &LauncherState,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
) -> AppResult<ProjectDetailsPage> {
    let (project, mut versions, context) = modrinth_details_source(
        state,
        &project_id,
        version_id.as_deref(),
        instance_id.as_deref(),
        &resource_type,
    )
    .await
    .map_err(|error| crate::errors::discover_error(crate::errors::DiscoverSource::Modrinth, error))?;
    let has_more_versions = versions.len() > PROJECT_VERSION_PAGE;
    versions.truncate(PROJECT_VERSION_PAGE);
    Ok(ProjectDetailsPage {
        details: modrinth_details(project, versions, context.as_ref()),
        has_more_versions,
    })
}

pub(crate) async fn modrinth_versions_page(
    state: &LauncherState,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
    offset: Option<u32>,
) -> AppResult<ResourceVersionPage> {
    let refused = |error| crate::errors::discover_error(crate::errors::DiscoverSource::Modrinth, error);
    let offset = version_offset(offset).map_err(refused)?;
    let (project, versions, context) = modrinth_details_source(
        state,
        &project_id,
        version_id.as_deref(),
        instance_id.as_deref(),
        &resource_type,
    )
    .await
    .map_err(refused)?;
    let total = versions.len();
    let versions: Vec<ResourceVersion> = versions
        .into_iter()
        .skip(offset)
        .take(PROJECT_VERSION_PAGE)
        .map(|version| {
            modrinth_version(version, context.as_ref(), project.project_type == "mod")
        })
        .collect();
    let next = offset + versions.len();
    Ok(ResourceVersionPage {
        has_more: next < total && next <= MAX_PROJECT_VERSION_OFFSET,
        versions,
    })
}

#[tauri::command]
pub async fn get_modrinth_project_details(
    state: tauri::State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
) -> AppResult<ProjectDetailsPage> {
    modrinth_details_for_state(
        &state,
        project_id,
        version_id,
        instance_id,
        resource_type,
    )
    .await
}

#[tauri::command]
pub async fn get_modrinth_project_versions(
    state: tauri::State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
    offset: Option<u32>,
) -> AppResult<ResourceVersionPage> {
    modrinth_versions_page(
        &state,
        project_id,
        version_id,
        instance_id,
        resource_type,
        offset,
    )
    .await
}

async fn all_project_versions(
    api: &reqwest::Client,
    project_id: &str,
) -> Result<Vec<Version>, String> {
    identifier(project_id)?;
    let mut versions: Vec<Version> = api_json(
        api,
        &format!("project/{project_id}/version"),
        &[("include_changelog".into(), "false".into())],
    )
    .await?;
    if versions
        .iter()
        .any(|version| version.project_id != project_id)
    {
        return Err("Modrinth 版本与项目标识不一致".into());
    }
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(versions)
}

/// The version folder the inheritance of `selected` ends in, and its loader.
/// That folder can be a complete version under another name: use
/// `minecraft_context` where the Minecraft version itself matters.
pub(crate) fn version_context(
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    inheritance(root, selected, false, None).map(|version| (version.folder, version.loader))
}

pub(crate) fn version_context_for(
    state: &LauncherState,
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    let sources = VersionSources::from_state(state);
    inheritance(root, selected, false, Some(&sources)).map(|version| (version.folder, version.loader))
}

/// The Minecraft version `selected` runs, and its loader.
#[cfg(test)]
pub(crate) fn minecraft_context(
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    minecraft_context_in(root, selected, None)
}

fn minecraft_context_in(
    root: &Path,
    selected: &str,
    sources: Option<&VersionSources>,
) -> Result<(String, Option<String>), String> {
    inheritance(root, selected, true, sources)
        .map(|version| (version.minecraft.unwrap_or(version.folder), version.loader))
}

pub(crate) fn minecraft_context_for(
    state: &LauncherState,
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    let sources = VersionSources::from_state(state);
    minecraft_context_in(root, selected, Some(&sources))
}

/// The loader `selected` runs and its build. A child of a complete version has
/// both from there. "vanilla" and an empty build when there is none.
#[cfg(test)]
pub(crate) fn loader_context(root: &Path, selected: &str) -> (String, String) {
    installed_version_in(root, selected, None)
        .map(|(_, loader, build)| (loader, build))
        .unwrap_or_else(|_| ("vanilla".into(), String::new()))
}

pub(crate) fn loader_context_for(state: &LauncherState, root: &Path, selected: &str) -> (String, String) {
    let sources = VersionSources::from_state(state);
    installed_version_in(root, selected, Some(&sources))
        .map(|(_, loader, build)| (loader, build))
        .unwrap_or_else(|_| ("vanilla".into(), String::new()))
}

/// Resolve Minecraft, loader and build from the same inheritance chain.
pub(crate) fn installed_version(root: &Path, selected: &str) -> Result<(String, String, String), String> {
    installed_version_in(root, selected, None)
}

pub(crate) fn installed_version_for(
    state: &LauncherState,
    root: &Path,
    selected: &str,
) -> Result<(String, String, String), String> {
    let sources = VersionSources::from_state(state);
    installed_version_in(root, selected, Some(&sources))
}

fn installed_version_in(
    root: &Path,
    selected: &str,
    sources: Option<&VersionSources>,
) -> Result<(String, String, String), String> {
    let version = inheritance(root, selected, true, sources)?;
    let minecraft = version.minecraft.unwrap_or(version.folder);
    let build = version.build.unwrap_or_default();
    let build = build.strip_prefix(&format!("{minecraft}-")).unwrap_or(&build).to_owned();
    Ok((minecraft, version.loader.unwrap_or_else(|| "vanilla".into()), build))
}

#[derive(Clone)]
pub(crate) struct VersionSources {
    manifests: Vec<Value>,
    data_dir: PathBuf,
}

impl VersionSources {
    pub(crate) fn from_state(state: &LauncherState) -> Self {
        let source = state
            .snapshot()
            .map(|data| data.config.download_source)
            .unwrap_or_else(|_| "official".into());
        Self {
            manifests: crate::minecraft::read_cached_manifests_sync(&state.data_dir, &source),
            data_dir: state.data_dir.clone(),
        }
    }

    pub(crate) fn from_data(data: &Persisted, data_dir: &Path) -> Self {
        Self {
            manifests: crate::minecraft::read_cached_manifests_sync(data_dir, &data.config.download_source),
            data_dir: data_dir.to_path_buf(),
        }
    }

    fn official_metadata(&self, root: &Path, id: &str) -> Option<Value> {
        crate::minecraft::sync_official_profile(root, id, &self.manifests, Some(&self.data_dir))
    }
}

struct Inheritance {
    /// The version folder the chain ends in.
    folder: String,
    /// The Minecraft version inside it, when it is a complete version.
    minecraft: Option<String>,
    loader: Option<String>,
    build: Option<String>,
}

fn inheritance(
    root: &Path,
    selected: &str,
    minecraft: bool,
    sources: Option<&VersionSources>,
) -> Result<Inheritance, String> {
    let mut current = selected.to_owned();
    let mut visited = HashSet::new();
    let mut loader = None;
    let mut build = None;
    for _ in 0..16 {
        validate_id(&current)?;
        if !visited.insert(current.clone()) {
            return Err("Minecraft 版本继承关系存在循环".into());
        }
        let path = safe_join(root, &format!("versions/{current}/{current}.json"))?;
        let metadata =
            fs::metadata(&path).map_err(|_| "请先安装目标 Minecraft 版本，再安装资源")?;
        if metadata.len() > MAX_METADATA_BYTES as u64 {
            return Err("Minecraft 版本元数据过大".into());
        }
        if sources.is_some_and(|sources| sources.official_metadata(root, &current).is_some()) {
            let minecraft = minecraft.then(|| current.clone());
            return Ok(Inheritance { folder: current, minecraft, loader, build });
        }
        let bytes = fs::read(&path).map_err(|_| "无法读取 Minecraft 版本信息")?;
        #[cfg(test)]
        crate::minecraft::note_profile_read(&path);
        let json: Value = serde_json::from_slice(&bytes)
            .map(crate::merged_profile::normalized)
            .map_err(|_| "Minecraft 版本 JSON 无效")?;
        apply_profile_loader(&json, &mut loader, &mut build);
        match crate::merged_profile::parent(&json, &current) {
            Some(parent) => current = parent.to_owned(),
            None => {
                let minecraft = minecraft
                    .then(|| crate::merged_profile::contained_version(&json, root, &current))
                    .flatten();
                return Ok(Inheritance { folder: current, minecraft, loader, build });
            }
        }
    }
    Err("Minecraft 版本继承层级过深".into())
}

pub(crate) fn apply_profile_loader(
    profile: &Value,
    loader: &mut Option<String>,
    build: &mut Option<String>,
) {
    // A child can name its loader and leave the build to the parent.
    if build.as_deref().is_none_or(str::is_empty) {
        if let Some((kind, version)) = profile_loader(profile) {
            if loader.as_deref().is_none_or(|loader| loader == kind) {
                *loader = Some(kind.to_owned());
                *build = Some(version);
            }
        }
    }
}

pub(crate) fn profile_loader(profile: &Value) -> Option<(&'static str, String)> {
    // A merged profile can list several builds, but only one reaches the classpath.
    let mut kind = detect_loader(profile)?;
    let mut selected;
    let profile = if crate::merged_profile::is_complete(profile) {
        selected = crate::merged_profile::with_newest_libraries(profile.clone());
        if let Some(libraries) = selected["libraries"].as_array_mut() {
            let count = libraries.len();
            libraries.retain(|library| crate::minecraft::rules_allow(library.get("rules")));
            if libraries.len() != count {
                kind = detect_loader(&selected)?;
            }
        }
        &selected
    } else {
        profile
    };
    Some((kind, loader_version(profile, kind).unwrap_or_default().to_owned()))
}

pub(crate) fn detect_loader(json: &Value) -> Option<&'static str> {
    match json["launcherMetadata"]["loader"].as_str() {
        Some("fabric") => return Some("fabric"),
        Some("quilt") => return Some("quilt"),
        Some("forge") => return Some("forge"),
        Some("neoforge") => return Some("neoforge"),
        Some("optifine") => return Some("optifine"),
        _ => {}
    }
    let names = json
        .get("libraries")
        .and_then(Value::as_array)
        .map(|libraries| {
            libraries
                .iter()
                .filter_map(|v| v.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let main = json
        .get("mainClass")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if names.contains("net.neoforged:")
        || names.contains("net.neoforged.fancymodloader:")
        || main.contains("neoforged")
    {
        Some("neoforge")
    } else if names.contains("org.quiltmc:quilt-loader:") || main.contains("quiltmc.loader") {
        Some("quilt")
    } else if names.contains("net.fabricmc:fabric-loader:") || main.contains("fabricmc.loader") {
        Some("fabric")
    } else if names.contains("net.minecraftforge:") || main.contains("minecraftforge") {
        Some("forge")
    } else if names.contains("optifine:optifine:") {
        Some("optifine")
    } else {
        None
    }
}

/// The version of `loader` a profile names: in the launcher's own metadata,
/// in its libraries, or in the arguments Forge and NeoForge start with.
fn loader_version<'a>(profile: &'a Value, loader: &str) -> Option<&'a str> {
    // The library is what starts. Only Fabric and Quilt name it exactly like the build.
    let exact = matches!(loader, "fabric" | "quilt");
    let recorded = profile["launcherMetadata"]["loaderVersion"].as_str();
    let library = || {
        profile["libraries"].as_array()?.iter().find_map(|library| {
            let name = library["name"].as_str()?;
            let version = match loader {
                "fabric" => name.strip_prefix("net.fabricmc:fabric-loader:"),
                "quilt" => name.strip_prefix("org.quiltmc:quilt-loader:"),
                "neoforge" => name
                    .strip_prefix("net.neoforged:neoforge:")
                    .or_else(|| name.strip_prefix("net.neoforged:forge:")),
                "forge" => name.strip_prefix("net.minecraftforge:forge:"),
                "optifine" => name.strip_prefix("optifine:OptiFine:")?.split_once('_').map(|(_, edition)| edition),
                _ => None,
            }?;
            version.split([':', '@']).next()
        })
    };
    let argument = || {
        let key = match loader {
            "forge" => "--fml.forgeVersion",
            "neoforge" => "--fml.neoForgeVersion",
            _ => return None,
        };
        let arguments = profile["arguments"]["game"].as_array()?;
        let name = arguments.iter().position(|value| value == key)?;
        arguments.get(name + 1)?.as_str()
    };
    exact
        .then(library)
        .flatten()
        .or(recorded)
        .filter(|version| !version.is_empty())
        .or_else(library)
        .or_else(argument)
        .filter(|version| !version.is_empty())
}

fn file_sha512(path: &Path) -> Result<String, String> {
    resource_sha512(fs::File::open(path).map_err(|_| "无法读取本地资源文件")?)
}

fn resource_sha512(mut file: fs::File) -> Result<String, String> {
    let mut hash = Sha512::new();
    let mut bytes = [0_u8; 128 * 1024];
    loop {
        let count = file
            .read(&mut bytes)
            .map_err(|_| "计算本地资源校验值失败")?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Count enabled JARs without following links, hashing, or reading their contents.
pub(crate) fn count_enabled_mods(directory: &Path) -> Result<usize, String> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("无法读取本地模组目录".into()),
    };
    if !metadata.is_dir() || linked(&metadata) {
        return Err("本地模组目录必须是非链接目录".into());
    }
    let mut count = 0;
    for entry in fs::read_dir(directory).map_err(|_| "无法读取本地模组目录")? {
        let entry = entry.map_err(|_| "无法读取本地模组文件")?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|_| "无法读取模组文件信息")?;
        if metadata.is_file() && !linked(&metadata)
            && ResourceKind::Mod.accepts(&entry.file_name().to_string_lossy())
        {
            count += 1;
        }
    }
    Ok(count)
}

enum DownloadAttemptError {
    Retry(String),
    Fatal(String),
}

impl From<String> for DownloadAttemptError {
    fn from(message: String) -> Self {
        Self::Fatal(message)
    }
}

impl From<&str> for DownloadAttemptError {
    fn from(message: &str) -> Self {
        Self::Fatal(message.into())
    }
}

/// The parts folder for downloads into `directory`: the one of the configured
/// game root or the launcher data directory that holds it (both are cleaned at
/// startup), so a part is never inside a staged copy and outlives a failed or
/// cancelled install. None when the folder is elsewhere: those files download
/// in one go, as before.
pub(crate) fn resource_parts(state: &LauncherState, directory: &Path) -> Option<crate::parts::PartStore> {
    let data = state.snapshot().ok()?;
    let game_root = crate::processes::configured_game_root(Path::new(&data.config.game_directory)).ok();
    let root = game_root
        .into_iter()
        .chain(std::iter::once(state.data_dir.clone()))
        .find(|root| root.is_absolute() && crate::processes::directory_tail(directory, root).is_some())?;
    let folder = root.join(".launcher-temp").join("parts");
    if root != state.data_dir {
        // Cleaned at startup even after the game directory setting changes.
        crate::parts::remember(&state.data_dir, &folder);
    }
    Some(crate::parts::PartStore::new(folder))
}

/// The message for a failed part transfer: the launcher's own wording for an
/// HTTP status and for what the HTTP library reports in English (a dropped
/// connection, a broken body); the launcher's own messages stay as they are.
pub(crate) fn transfer_message(error: String, source: &str) -> String {
    if error == crate::network::Error::Authentication.code() {
        return error;
    }
    if let Some(rest) = error.strip_prefix("下载失败（HTTP ") {
        return format!("{source} 资源下载失败（HTTP {rest}");
    }
    if error.is_ascii() {
        return format!("{source} 资源下载失败，请检查网络和磁盘空间后重试");
    }
    error
}

/// Whether a part transfer failed with an answer no retry changes: a 4xx
/// status (`crate::parts::classify` words it), except timeouts and rate limits.
fn refused(error: &str) -> bool {
    crate::request_pacing::HttpFailure::from_part(error).is_some_and(|http| http.permanent())
}

/// Tries without progress allowed for one resource file; a try that continued
/// its part is free, up to this many tries in all.
const RESOURCE_FAILURES: u32 = 3;
const RESOURCE_TRIES: u32 = 12;

/// Downloads `file` through its resumable part and moves it into `directory`
/// without replacing anything there. Ok(None): no part could be opened (held
/// by another download, or an unusable parts folder), and the caller
/// downloads in one go.
#[allow(clippy::too_many_arguments)]
async fn download_resumable(
    state: &LauncherState,
    file: &ResourceFile,
    url: &reqwest::Url,
    directory: &Path,
    expected: &str,
    parts: &crate::parts::Reuse,
    key: &crate::parts::PartKey,
    client: &reqwest::Client,
    progress: Option<&ResourceProgress>,
) -> Result<Option<PathBuf>, String> {
    // A part that cannot be opened (held by another download, or a parts
    // folder that cannot be used) means the one-go download, as before.
    let open = || parts.store().open(key, file.size).ok().flatten();
    let Some(part) = open() else { return Ok(None) };
    let mut slot = Some(part);
    let origin = crate::parts::origin(url);
    let control = &state.control;
    let untrusted = std::sync::atomic::AtomicBool::new(false);
    let (mut tries, mut failures) = (0, 0);
    let mut last = String::new();
    loop {
        tries += 1;
        state.control.checkpoint().await?;
        if slot.is_none() {
            // A part thrown away for a mismatched range starts again from zero;
            // if it cannot be had now, the tries so far are the answer.
            let Some(part) = open() else { return Err(transfer_message(last, "Modrinth")) };
            slot = Some(part);
        }
        if !slot.as_ref().is_some_and(crate::parts::ResumablePart::complete) {
            crate::request_pacing::wait_for_download(control, &origin, MODRINTH_RATE_LIMITED).await?;
        }
        let before = slot.as_ref().map(crate::parts::ResumablePart::mark);
        let mut hash = Sha512::new();
        // Progress follows the bytes in place (segments land out of order),
        // not the in-order hash.
        let report = |done: u64| {
            if let Some(progress) = progress {
                progress.emit(state, "resource-download", 0, 1, done, file.size, &format!("下载 {}", file.filename));
            }
        };
        let reporting = crate::parts::Reporting { hooks: &control, report: &report };
        let transferred = crate::parts::transfer(
            client.get(url.clone()),
            url,
            &mut slot,
            file.size,
            &reporting,
            &|response| {
                cdn_url(response.url().as_str())
                    .map(|_| ())
                    .inspect_err(|_| untrusted.store(true, std::sync::atomic::Ordering::SeqCst))
            },
            &mut |bytes| hash.update(bytes),
        )
        .await;
        let error = match transferred {
            Ok(()) => {
                let part = slot.take().ok_or("资源下载分片不可用")?;
                if format!("{:x}", hash.finalize()) == expected {
                    reject_links(directory)?;
                    state.control.checkpoint().await?;
                    let checked = safe_join(directory, &file.filename)?;
                    crate::parts::publish_new_off_task(part, &checked)
                        .await
                        .map_err(|_| "下载期间出现同名文件或无法移入目标目录，已保留原文件，请重新检查资源目录")?;
                    // Back to its part if the stage is not committed.
                    parts.add(key, file.size, &checked);
                    if let Some(progress) = progress {
                        progress.emit(state, "resource-download", 1, 1, file.size, file.size, &format!("已校验 {}", file.filename));
                    }
                    return Ok(Some(checked));
                }
                part.discard();
                "资源 SHA-512 或大小校验失败，未安装该文件".to_string()
            }
            Err(error) => error,
        };
        if let Some(http) = crate::request_pacing::HttpFailure::from_part(&error) {
            http.record(&origin, Duration::from_millis(500 * u64::from(failures + 1)));
        }
        // A cancel ends here; anything else may be tried again.
        state.control.checkpoint().await?;
        if error == crate::parts::OVERRUN {
            // Bytes from an answer longer than the file are not continued.
            if let Some(part) = slot.take() {
                part.discard();
            }
        }
        let after = slot.as_ref().map(crate::parts::ResumablePart::mark);
        if !crate::parts::progressed(before.as_ref(), after.as_ref()) {
            failures += 1;
        }
        // No retry changes these answers, as before C9: they end the download.
        let settled = error == crate::network::Error::Authentication.code()
            || refused(&error)
            || error == crate::parts::SIZE_MISMATCH
            || error == crate::parts::OVERRUN
            || untrusted.load(std::sync::atomic::Ordering::SeqCst);
        if settled || failures >= RESOURCE_FAILURES || tries >= RESOURCE_TRIES {
            return Err(transfer_message(error, "Modrinth"));
        }
        last = error;
        state
            .control
            .during_cancellable_io(tokio::time::sleep(Duration::from_millis(500 * u64::from(failures.max(1)))))
            .await?;
    }
}

fn same_name_error(filename: &str) -> String {
    format!("{}{filename}{}", crate::errors::RESOURCE_SAME_NAME_PREFIX, crate::errors::RESOURCE_SAME_NAME_SUFFIX)
}

async fn download_verified_progress(
    state: &LauncherState,
    file: &ResourceFile,
    directory: &Path,
    parts: Option<&crate::parts::Reuse>,
    kind: ResourceKind,
    client: reqwest::Client,
    progress: Option<&ResourceProgress>,
) -> Result<PathBuf, String> {
    validate_id(&file.filename)?;
    if !kind.accepts(&file.filename) {
        return Err(format!(
            "资源主文件格式不正确，预期 {} 文件",
            kind.extension()
        ));
    }
    let expected = file.hashes.sha512.to_ascii_lowercase();
    if expected.len() != 128 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("该资源缺少有效的 SHA-512 校验值，已拒绝下载".into());
    }
    if file.size == 0 || file.size > MAX_RESOURCE_BYTES {
        return Err("资源大小无效或超过 1 GiB，请从项目页面手动下载".into());
    }
    let url = cdn_url(&file.url)?;
    if let Some(progress) = progress {
        progress.emit(
            state,
            "resource-download",
            0,
            1,
            0,
            file.size,
            &format!("下载 {}", file.filename),
        );
    }
    reject_links(directory)?;
    fs::create_dir_all(directory).map_err(|_| "无法创建资源目录，请检查目录权限")?;
    reject_links(directory)?;
    let target = safe_join(directory, &file.filename)?;
    if target.exists() {
        if target.is_file()
            && fs::metadata(&target).map_err(|_| "无法读取已有文件")?.len() == file.size
            && file_sha512(&target)? == expected
        {
            if let Some(progress) = progress {
                progress.emit(
                    state,
                    "resource-download",
                    1,
                    1,
                    file.size,
                    file.size,
                    &format!("复用已校验文件 {}", file.filename),
                );
            }
            return Ok(target);
        }
        return Err(same_name_error(&file.filename));
    }
    // 1 MiB or more: through a part outside the staged copy, so a failed or
    // cancelled install leaves it for the next one (U0266).
    let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &expected, file.size)
        .filter(|_| file.size >= crate::parts::RESUME_MIN);
    if let (Some(parts), Some(key)) = (parts, key.as_ref()) {
        if let Some(path) = download_resumable(state, file, &url, directory, &expected, parts, key, &client, progress).await? {
            return Ok(path);
        }
    }
    let mut last_error = "下载 Modrinth 资源失败，请重试".to_owned();
    let origin = crate::parts::origin(&url);
    for attempt in 0..3 {
        state.control.checkpoint().await?;
        let temp = safe_join(
            directory,
            &format!(".launcher-resource-{}.part", uuid::Uuid::new_v4()),
        )?;
        let result: Result<PathBuf, DownloadAttemptError> = async {
            let mut part = crate::download_io::DownloadPart::create(temp)
                .map_err(|_| "无法创建资源临时文件")?;
            let _connection = loop {
                crate::request_pacing::wait_for_download(&state.control, &origin, MODRINTH_RATE_LIMITED).await?;
                let permit = state.control.connection().await?;
                if crate::request_pacing::cooldown(&origin).is_none() {
                    break permit;
                }
            };
            let control = &state.control;
            let response = crate::parts::transfer_response(
                crate::parts::within_stall(&control, client.get(url.clone()).send()).await?,
            ).map_err(|error| {
                if error == crate::network::Error::Authentication.code() {
                    DownloadAttemptError::Fatal(error)
                } else {
                    DownloadAttemptError::Retry("下载 Modrinth 资源失败，请重试".into())
                }
            })?;
            if !response.status().is_success() {
                let http = crate::request_pacing::HttpFailure::from_response(&response);
                http.record(&origin, Duration::from_millis(500 * (attempt + 1)));
                if http.over_budget() {
                    return Err(DownloadAttemptError::Fatal(MODRINTH_RATE_LIMITED.into()));
                }
                let error = format!("资源下载失败（HTTP {}）", http.status);
                return Err(if response.status().is_server_error() || matches!(http.status, 408 | 429) {
                    DownloadAttemptError::Retry(error)
                } else {
                    DownloadAttemptError::Fatal(error)
                });
            }
            cdn_url(response.url().as_str())?;
            if response
                .content_length()
                .is_some_and(|n| n > MAX_RESOURCE_BYTES || n != file.size)
            {
                return Err(DownloadAttemptError::Fatal(
                    "服务器返回的资源大小与项目元数据不一致".into(),
                ));
            }
            let mut hash = Sha512::new();
            let mut size = 0_u64;
            let mut stream = response.bytes_stream();
            while let Some(chunk) = crate::parts::within_stall(&control, stream.next()).await? {
                let chunk = chunk
                    .map_err(|_| DownloadAttemptError::Retry("资源传输中断，请重新安装".into()))?;
                state.control.throttle(chunk.len()).await?;
                size = size.saturating_add(chunk.len() as u64);
                if size > file.size || size > MAX_RESOURCE_BYTES {
                    return Err(DownloadAttemptError::Fatal(
                        "下载内容超过声明大小，已停止安装".into(),
                    ));
                }
                hash.update(&chunk);
                part.file()
                    .write_all(&chunk)
                    .await
                    .map_err(|_| "资源写入失败，请检查磁盘空间")?;
                if let Some(progress) = progress {
                    progress.emit(
                        state,
                        "resource-download",
                        0,
                        1,
                        size,
                        file.size,
                        &format!("下载 {}", file.filename),
                    );
                }
            }
            part.file().flush().await.map_err(|_| "写入资源文件失败")?;
            part.file().sync_all().await.map_err(|_| "无法保存资源文件")?;
            if size != file.size || format!("{:x}", hash.finalize()) != expected {
                return Err(DownloadAttemptError::Retry(
                    "资源 SHA-512 或大小校验失败，未安装该文件".into(),
                ));
            }
            reject_links(directory)?;
            state.control.checkpoint().await?;
            let checked = safe_join(directory, &file.filename)?;
            if checked.exists() {
                return Err(DownloadAttemptError::Fatal(
                    "下载期间出现同名文件，已保留原文件，请重新检查资源目录".into(),
                ));
            }
            part.publish_new(&checked).map_err(|_| "无法将已校验资源移入目标目录")?;
            if let Some(progress) = progress {
                progress.emit(
                    state,
                    "resource-download",
                    1,
                    1,
                    size,
                    file.size,
                    &format!("已校验 {}", file.filename),
                );
            }
            Ok(checked)
        }
        .await;
        match result {
            Ok(path) => return Ok(path),
            Err(DownloadAttemptError::Fatal(error)) => return Err(error),
            Err(DownloadAttemptError::Retry(error)) => {
                state.control.checkpoint().await?;
                last_error = error;
                if attempt < 2 {
                    state.control.during_cancellable_io(
                        tokio::time::sleep(Duration::from_millis(500 * (attempt + 1))),
                    ).await?;
                }
            }
        }
    }
    Err(last_error)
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
    let instance = crate::minecraft::target_instance(&data, version_id, instance_id)?;
    let directory = resource_directory(&data, version_id, instance_id, kind)?;
    let root = crate::minecraft::metadata_root(&data, instance)?;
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

#[cfg(test)]
pub(crate) fn context_for_version(root: &Path, version_id: &str) -> AppResult<(String, Option<String>)> {
    minecraft_context(root, version_id).map_err(|error| context_for_version_error(version_id, error))
}

pub(crate) fn context_for_version_for(
    state: &LauncherState,
    root: &Path,
    version_id: &str,
) -> AppResult<(String, Option<String>)> {
    minecraft_context_for(state, root, version_id)
        .map_err(|error| context_for_version_error(version_id, error))
}

fn context_for_version_error(version_id: &str, error: String) -> AppError {
    if error == "请先安装目标 Minecraft 版本，再安装资源" {
        AppError::new("resource.versionMissing")
            .with_param("versionId", version_id)
            .with_detail(error)
    } else {
        expected(error)
    }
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

pub(crate) fn resource_context(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> AppResult<ResourceContext> {
    let data = state.snapshot()?;
    let instance = crate::minecraft::target_instance(&data, version_id, instance_id)?;
    resource_directory(&data, version_id, instance_id, ResourceKind::Mod)?;
    let root = crate::minecraft::metadata_root(&data, instance)?;
    let (game_version, loader) = context_for_version_for(state, &root, version_id)?;
    Ok(ResourceContext {
        game_version,
        loader,
    })
}

pub(crate) fn no_compatible_version(game: &str, loader: Option<&str>) -> AppError {
    AppError::new("resource.noCompatibleVersion")
        .with_param("gameVersion", game)
        .with_param("loader", loader.unwrap_or("vanilla"))
        .with_detail(format!(
            "没有适用于 Minecraft {game} / {} 的兼容版本",
            loader.unwrap_or("vanilla")
        ))
}

fn version_lite(version: &Version) -> crate::resource_targets::VersionLite {
    crate::resource_targets::VersionLite {
        id: version.id.clone(),
        dependencies: modrinth_dependencies(std::slice::from_ref(version)),
        game_versions: version.game_versions.clone(),
        loaders: version.loaders.clone(),
        version_type: version.version_type.clone(),
        date_published: version.date_published.clone(),
    }
}

fn target_running(
    data: &Persisted,
    version_id: &str,
    instance_id: Option<&str>,
    running: &[crate::processes::RunningGame],
) -> bool {
    let instance = crate::minecraft::target_instance(data, version_id, instance_id)
        .ok()
        .flatten();
    let directory = crate::minecraft::game_directory(&data.config, version_id, instance)
        .and_then(|path| crate::processes::canonical_game_directory(&path)).ok();
    running.iter().any(|game| {
        (instance_id.is_some() && game.instance_id.as_deref() == instance_id)
            || directory
                .as_ref()
                .is_some_and(|directory| crate::processes::same_canonical_directory(directory, Path::new(&game.game_directory)))
    })
}

/// Every resource writer's guard: the target's game is stopped and no restore
/// or pack update of the instance is unfinished.
pub(crate) fn require_resource_stopped(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> AppResult<()> {
    if let Some(id) = require_target_stopped(state, version_id, instance_id)? {
        crate::instances::require_no_pending_restore(state, &id)?;
    }
    let data = state.snapshot()?;
    let instance = crate::minecraft::target_instance(&data, version_id, instance_id)?;
    let game = crate::minecraft::game_directory(&data.config, version_id, instance)?;
    recover_game_deletions(state, &game)?;
    Ok(())
}

/// Only the running-game part of `require_resource_stopped`. Return the
/// resolved instance so both checks use the same snapshot.
pub(crate) fn require_target_stopped(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> AppResult<Option<String>> {
    let data = state.snapshot()?;
    let instance = crate::minecraft::target_instance(&data, version_id, instance_id)
        .map_err(|error| crate::errors::expected(error))?;
    let directory = crate::minecraft::game_directory(&data.config, version_id, instance)?;
    if instance.is_none() {
        crate::instances::require_version_available(state, Path::new(&data.config.game_directory), version_id)?;
    }
    state.games.require_directory_stopped(&directory, instance_id, false)?;
    Ok(instance.map(|instance| instance.id.clone()))
}

pub(crate) fn target_candidates(
    state: &LauncherState,
) -> AppResult<Vec<crate::resource_targets::TargetCandidate>> {
    let data = state.snapshot()?;
    let running = state.games.snapshot()?;
    let sources = VersionSources::from_data(&data, &state.data_dir);
    let mut candidates = Vec::new();
    // Only the active folder's visible instances. Each one resolves its profile
    // in its own game folder instead of wherever the active root points.
    for instance in crate::commands::active_folder_instances(&data) {
        let instance_root = crate::minecraft::metadata_root(&data, Some(&instance)).ok();
        let context = instance_root
            .as_deref()
            .and_then(|root| minecraft_context_in(root, &instance.version_id, Some(&sources)).ok());
        candidates.push(crate::resource_targets::TargetCandidate {
            kind: "instance".into(),
            instance_id: Some(instance.id.clone()),
            version_id: instance.version_id.clone(),
            name: instance.name.clone(),
            game_version: context.as_ref().map(|context| context.0.clone()),
            loader: context.and_then(|context| context.1),
            last_played: instance.last_played.clone(),
            running: target_running(&data, &instance.version_id, Some(&instance.id), &running),
        });
    }
    let root = crate::processes::configured_game_root(Path::new(&data.config.game_directory)).ok();
    let instance_versions: HashSet<_> = data
        .instances
        .iter()
        .map(|instance| instance.version_id.as_str())
        .collect();
    // Loader profiles installed only to publish a named instance are parents,
    // not separate targets, even when no library record was created for them.
    let derived_parents: HashSet<&str> = data
        .instances
        .iter()
        .filter_map(|instance| instance.derived_from.as_deref())
        .collect();
    for version in crate::minecraft::scan_versions(&data.config) {
        if instance_versions.contains(version.id.as_str())
            || derived_parents.contains(version.id.as_str())
        {
            continue;
        }
        let context = root.as_deref()
            .and_then(|root| minecraft_context_in(root, &version.id, Some(&sources)).ok());
        candidates.push(crate::resource_targets::TargetCandidate {
            kind: "version".into(),
            instance_id: None,
            version_id: version.id.clone(),
            name: version.id.clone(),
            game_version: context.as_ref().map(|context| context.0.clone()),
            loader: context.and_then(|context| context.1),
            last_played: None,
            running: target_running(&data, &version.id, None, &running),
        });
    }
    Ok(candidates)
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
                return resolve_plan(&state, &project, std::slice::from_ref(&version), kind, true, crate::minecraft::manifest(&state)).await;
            }
            let versions = all_project_versions(&api, &project.id).await?;
            resolve_resource_targets_inner(
                &state,
                &project,
                &versions,
                kind,
                crate::minecraft::manifest(&state),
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

pub(crate) fn manifest_releases(manifest: Result<Value, String>) -> Vec<(String, String)> {
    let manifest = manifest.ok();
    manifest
        .as_ref()
        .and_then(|manifest| manifest["versions"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|version| {
            Some((
                version["id"].as_str()?.to_owned(),
                version["type"].as_str()?.to_owned(),
            ))
        })
        .collect::<Vec<_>>()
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

/// A project title often holds a colon or is already an instance here; the
/// name suggested from it can be used as it is.
pub(crate) fn with_free_folder_name(
    state: &LauncherState,
    mut plan: crate::resource_targets::ResourceTargetPlan,
) -> crate::resource_targets::ResourceTargetPlan {
    let root = state.snapshot()
        .and_then(|data| crate::processes::configured_game_root(Path::new(&data.config.game_directory)));
    if let (Some(suggestion), Ok(root)) = (&mut plan.suggestion, root) {
        suggestion.name = crate::commands::unique_version_folder_name_unless(&root, &suggestion.name, "instance", |name| {
            // Only a reservation can be resolved by trying another name.
            // Creation still checks availability and reports any I/O error.
            crate::instances::require_version_available(state, &root, name).is_err_and(|error| {
                matches!(error.as_str(), crate::errors::RESTORE_PENDING | crate::errors::CONVERSION_PENDING)
            })
        });
    }
    plan
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ResourceInstanceResult {
    pub instance: Instance,
    pub install: ResourceInstall,
}

fn after_create_error(error: AppError, instance: Option<&Instance>) -> AppError {
    match instance {
        None => error,
        Some(instance) => AppError::new("resource.installAfterCreate")
            .with_param("instanceId", instance.id.clone())
            .with_param("instanceName", instance.name.clone())
            .with_param("versionId", instance.version_id.clone())
            .with_param("causeCode", error.code.clone())
            .with_detail(error.detail.unwrap_or(error.code)),
    }
}

fn finish_resource_task(state: &LauncherState, task: &str, error: Option<&AppError>) {
    state.control.finish(task, error.map(|error| error.detail.as_deref().unwrap_or(&error.code)));
}

#[tauri::command]
pub async fn reserve_resource_task(
    state: tauri::State<'_, Arc<LauncherState>>,
    request: ResourceRequest,
    request_id: Option<String>,
) -> AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            validate_resource_request(&request)?;
            Ok(state.control.reserve_resource(request)?)
        })
        .await
}

pub(crate) fn validate_resource_request(request: &ResourceRequest) -> AppResult<()> {
    let kind = ResourceKind::parse(&request.resource_type)?;
    match request.source {
        ResourceSource::Modrinth => identifier(&request.project_id)?,
        ResourceSource::Curseforge => { crate::curseforge::project_id(&request.project_id)?; }
    }
    match &request.target {
        ReservedTarget::Existing { version_id, instance_id, file_id, resource_version_id } => {
            validate_id(version_id)?;
            if let Some(instance_id) = instance_id { validate_id(instance_id)?; }
            if let Some(pinned) = resource_version_id {
                if request.source != ResourceSource::Modrinth || file_id.is_some() {
                    return Err("资源文件标识无效".into());
                }
                identifier(pinned)?;
            }
            if let Some(file) = file_id {
                if request.source != ResourceSource::Curseforge || !(1..=u64::from(u32::MAX)).contains(file) {
                    return Err("资源文件标识无效".into());
                }
            }
        }
        ReservedTarget::Create { game_version, loader, loader_version, name, resource_version_id, file_id } => {
            match request.source {
                ResourceSource::Modrinth if file_id.is_none() => {
                    if let Some(id) = resource_version_id { identifier(id)?; }
                }
                ResourceSource::Curseforge if resource_version_id.is_none() && file_id.is_some_and(|id| (1..=u64::from(u32::MAX)).contains(&id)) => {}
                _ => return Err("资源文件标识无效".into()),
            }
            validate_id(game_version)?;
            validate_id(loader)?;
            if !["fabric", "quilt", "forge", "neoforge"].contains(&loader.as_str())
                && !(loader == "vanilla" && kind != ResourceKind::Mod)
            {
                return Err(no_compatible_version(game_version, Some(loader)));
            }
            if let Some(version) = loader_version.as_deref().filter(|version| !version.is_empty()) {
                validate_id(version)?;
            }
            crate::commands::validate_version_folder_name(name)?;
        }
    }
    Ok(())
}

pub(crate) fn resource_create_folder(state: &LauncherState, name: &str, game_version: &str) -> AppResult<String> {
    let name = crate::commands::validate_version_folder_name(name)?;
    let config = state.snapshot()?.config;
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    if name.eq_ignore_ascii_case(game_version) || crate::commands::folder_name_taken(&root, &name) {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    crate::commands::require_non_official_folder_name(state, &config, &name)?;
    crate::instances::require_version_available(state, &root, &name)?;
    Ok(name)
}

pub(crate) async fn with_reserved_resource_task<T>(
    state: &LauncherState,
    id: &str,
    request: ResourceRequest,
    task: impl Future<Output = AppResult<T>>,
) -> AppResult<T> {
    state.control.claim_resource(id, request)?;
    let _operation = state.control.wait_for_turn(&state.operation, id).await?;
    if !state.control.activate(id) {
        return Err(CANCELLED.into());
    }
    let result = async {
        state.control.checkpoint().await?;
        task.await
    }.await;
    finish_resource_task(state, id, result.as_ref().err());
    result
}

/// A Create request as an install into the instance it made (other requests unchanged).
fn into_instance(request: ResourceRequest, instance: &Instance) -> ResourceRequest {
    match request.target {
        ReservedTarget::Create { file_id, resource_version_id, .. } => ResourceRequest {
            target: ReservedTarget::Existing {
                version_id: instance.version_id.clone(),
                instance_id: Some(instance.id.clone()),
                file_id,
                resource_version_id,
            },
            ..request
        },
        target => ResourceRequest { target, ..request },
    }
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
        crate::minecraft::log(&app, &state, "error", message);
    }
}

/// `derived_from` is the loader folder the create's own install produced; it
/// is hidden behind the new instance like the window's create flow does.
pub(crate) async fn create_resource_instance_then_install<F, Fut>(
    state: &LauncherState,
    task: &str,
    name: String,
    version_id: String,
    derived_from: Option<String>,
    install: F,
) -> AppResult<ResourceInstanceResult>
where
    F: FnOnce(Instance) -> Fut,
    Fut: std::future::Future<Output = AppResult<ResourceInstall>>,
{
    // This is the registration boundary: a cancelled loader never leaves an instance.
    state.control.checkpoint().await?;
    // Create a standard version folder with its own profile, exactly like the
    // window's create flow, instead of a launcher-managed instances/<uuid>.
    let instance = crate::commands::create_instance_from_version_impl(
        state,
        Some(name),
        version_id,
        derived_from,
    )?;
    // From here a retry, also one after a crash, installs into this instance
    // instead of creating a second one. The journal is saved at once.
    if let Some(crate::downloads::RetryRequest::Resource { request }) = state.control.retry_of(task) {
        let request = into_instance(request, &instance);
        state.control.set_retry(task, Some(crate::downloads::RetryRequest::Resource { request }));
    }
    let result = async {
        state.control.checkpoint().await?;
        install(instance.clone()).await
    }
    .await;
    let install = result.map_err(|error| after_create_error(error, Some(&instance)))?;
    state.control.record_instance(task, &instance);
    Ok(ResourceInstanceResult { instance, install })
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

/// Only task-owned lookups follow pause and cancellation. Include the whole body read.
pub(crate) async fn task_metadata<T, E: From<String>>(
    state: &LauncherState,
    request: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    state.control.checkpoint().await?;
    state.control.during_cancellable_io(request).await?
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
        resource_transactions::preflight(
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
        let parents = crate::commands::LoaderParents::before_active_install(state);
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
                let install = resource_transactions::install(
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

fn history_target(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
) -> Result<PathBuf, String> {
    resource_directory(&state.snapshot()?, version_id, instance_id, kind)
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

fn validate_pinned_version(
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

pub(crate) const SEARCH_PAGE_SIZE: u32 = 24;
pub(crate) const SEARCH_LIMIT_MAX: u32 = 50;
/// CurseForge indexes search results from zero and rejects index + pageSize
/// above 10000; Modrinth paging is bounded the same way for the launcher.
pub(crate) const SEARCH_INDEX_LIMIT: u64 = 10_000;
pub(crate) const SEARCH_PAGE_LIMIT: &str = "搜索分页超过 10000 项限制";
/// Prefix of a Discover request refused before anything was sent; the rest
/// names the invalid part.
pub(crate) const DISCOVER_REQUEST_INVALID: &str = "资源搜索请求无效：";
const MOD_LOADER_CATEGORIES: [&str; 4] = ["fabric", "forge", "neoforge", "quilt"];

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

fn modrinth_sort(value: Option<&str>) -> Result<&'static str, String> {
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

/// Modrinth facets for a search. Discover asks for `any_loader`: a mod search
/// without one of the four installable loaders still keeps to projects for one
/// of them. The assistant's search keeps its own unfiltered facets.
fn modrinth_search_facets(
    project_type: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    any_loader: bool,
) -> Result<String, String> {
    let mut facets: Vec<Vec<String>> = vec![vec![format!("project_type:{project_type}")]];
    if let Some(version) = game_version.map(str::trim).filter(|v| !v.is_empty()) {
        facets.push(vec![format!("versions:{version}")]);
    }
    if project_type == "mod" {
        match loader
            .map(str::trim)
            .filter(|v| MOD_LOADER_CATEGORIES.contains(v))
        {
            Some(l) => facets.push(vec![format!("categories:{l}")]),
            None if any_loader => facets.push(
                MOD_LOADER_CATEGORIES
                    .iter()
                    .map(|l| format!("categories:{l}"))
                    .collect(),
            ),
            None => {}
        }
    }
    serde_json::to_string(&facets).map_err(|e| e.to_string())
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

pub(crate) fn modrinth_search_query(
    query: &str,
    project_type: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<&str>,
) -> Result<SearchQuery, String> {
    if !matches!(project_type, "mod" | "resourcepack" | "shader" | "modpack") {
        return Err(invalid_request("不支持的资源类型"));
    }
    if query.chars().count() > 500 || query.chars().any(char::is_control) {
        return Err(invalid_request("搜索内容过长或包含无效字符"));
    }
    let limit = search_limit(limit)?;
    let offset = search_offset(offset, limit)?;
    let index = modrinth_sort(sort)?;
    let supported_loaders = !matches!(loader, Some("optifine" | "any"));
    let facets = modrinth_search_facets(project_type, game_version, loader, supported_loaders)?;
    Ok(SearchQuery {
        params: vec![
            ("query".to_owned(), query.to_owned()),
            ("limit".to_owned(), limit.to_string()),
            ("offset".to_owned(), offset.to_string()),
            ("index".to_owned(), index.to_owned()),
            ("facets".to_owned(), facets),
        ],
        offset,
        limit,
    })
}

#[derive(Serialize)]
pub struct ModrinthSearchProject {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub downloads: u64,
    pub author: String,
    pub project_type: String,
    pub versions: Vec<String>,
    pub categories: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loaders: Vec<String>,
}

fn extract_modrinth_loaders(categories: &[String]) -> Vec<String> {
    let mut loaders = Vec::new();
    for category in categories {
        let lower = category.trim().to_ascii_lowercase();
        if matches!(lower.as_str(), "fabric" | "neoforge" | "forge" | "quilt")
            && !loaders.iter().any(|seen| seen == &lower)
        {
            loaders.push(lower);
        }
    }
    loaders
}

/// One Discover page. `next_offset` counts the hits the source returned, so
/// the next page starts after them even when the page shows fewer.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModrinthSearchPage {
    pub hits: Vec<ModrinthSearchProject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_hits: Option<u64>,
    pub next_offset: u32,
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) async fn search_modrinth_page(
    state: &LauncherState,
    query: &str,
    project_type: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<&str>,
) -> Result<ModrinthSearchPage, String> {
    let request =
        modrinth_search_query(query, project_type, game_version, loader, offset, limit, sort)?;
    let api = client(state, false)?;
    let body: Value = api_json(&api, "search", &request.params).await?;
    let total_hits = body.get("total_hits").and_then(Value::as_u64);
    let raw = body["hits"].as_array().cloned().unwrap_or_default();
    let next_offset = next_search_offset(request.offset, request.limit, raw.len());
    let hits = raw
        .into_iter()
        .map(|hit| {
            let categories = string_list(&hit["categories"]);
            let loaders = extract_modrinth_loaders(&categories);
            ModrinthSearchProject {
                project_id: hit["project_id"].as_str().unwrap_or_default().to_owned(),
                slug: hit["slug"].as_str().unwrap_or_default().to_owned(),
                title: hit["title"].as_str().unwrap_or_default().to_owned(),
                description: hit["description"].as_str().unwrap_or_default().to_owned(),
                icon_url: hit["icon_url"].as_str().map(str::to_owned),
                downloads: hit["downloads"].as_u64().unwrap_or(0),
                author: hit["author"].as_str().unwrap_or_default().to_owned(),
                project_type: hit["project_type"].as_str().unwrap_or_default().to_owned(),
                versions: string_list(&hit["versions"]),
                categories,
                loaders,
            }
        })
        .collect();
    Ok(ModrinthSearchPage {
        hits,
        total_hits,
        next_offset,
    })
}

/// What the Discover command runs: the page, or a failure with a Discover code.
pub(crate) async fn search_modrinth_for_discover(
    state: &LauncherState,
    query: &str,
    project_type: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<&str>,
) -> AppResult<ModrinthSearchPage> {
    search_modrinth_page(
        state,
        query,
        project_type,
        game_version,
        loader,
        offset,
        limit,
        sort,
    )
    .await
    .map_err(|error| {
        crate::errors::discover_failure(crate::errors::DiscoverSource::Modrinth, error)
    })
}

#[tauri::command]
pub async fn search_modrinth(
    state: tauri::State<'_, Arc<LauncherState>>,
    query: String,
    resource_type: String,
    game_version: Option<String>,
    game_version_only: Option<bool>,
    loader: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<String>,
) -> AppResult<ModrinthSearchPage> {
    search_modrinth_for_discover(
        &state,
        &query,
        &resource_type,
        game_version.as_deref(),
        if game_version_only == Some(true) { Some("any") } else { loader.as_deref() },
        offset,
        limit,
        sort.as_deref(),
    )
    .await
}

pub(crate) async fn search_modrinth_for_state(
    state: &LauncherState,
    query: &str,
    project_type: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    limit: usize,
) -> Result<Value, String> {
    if !matches!(project_type, "mod" | "resourcepack" | "shader" | "modpack") {
        return Err("不支持的资源类型".into());
    }
    let facets_json = modrinth_search_facets(project_type, game_version, loader, false)?;
    let limit_str = limit.clamp(1, 20).to_string();
    let api = client(state, false)?;
    let query_params = [
        ("query".to_owned(), query.to_owned()),
        ("limit".to_owned(), limit_str),
        ("index".to_owned(), "relevance".to_owned()),
        ("facets".to_owned(), facets_json),
    ];
    let body: Value = api_json(&api, "search", &query_params).await?;
    let hits: Vec<Value> = body["hits"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|hit| {
            serde_json::json!({
                "projectId": hit["project_id"],
                "slug": hit["slug"],
                "title": hit["title"],
                "description": hit["description"],
                "author": hit["author"],
                "downloads": hit["downloads"],
                "projectType": hit["project_type"],
                "versions": hit["versions"],
                "categories": hit["categories"],
            })
        })
        .collect();
    Ok(serde_json::json!({ "count": hits.len(), "hits": hits }))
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
        let result = resource_transactions::install(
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

/// The update rows of one resource folder, from Modrinth and CurseForge.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUpdateCheck {
    pub updates: Vec<resource_transactions::ResourceUpdate>,
    /// No CurseForge key is configured, so CurseForge files were not checked.
    pub curseforge_skipped: bool,
    /// Some CurseForge projects exhausted the file page limit.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub curseforge_incomplete: bool,
    /// CurseForge could not be checked. Any Modrinth rows are still available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_error: Option<String>,
    /// Modrinth could not be checked in full; CurseForge checked every file
    /// Modrinth did not identify.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modrinth_error: Option<String>,
}

/// A CurseForge failure keeps the Modrinth rows (reported beside them); a
/// cancel still ends the whole check.
fn curseforge_part(
    result: Result<(Vec<resource_transactions::ResourceUpdate>, bool, bool), String>,
) -> AppResult<(Vec<resource_transactions::ResourceUpdate>, bool, bool, Option<String>)> {
    match result {
        Ok((rows, skipped, incomplete)) => Ok((rows, skipped, incomplete, None)),
        Err(error) if error == CANCELLED => Err(expected(error)),
        Err(error) => Ok((Vec::new(), false, false, Some(error))),
    }
}

/// Counts the resource files the update check scans, including disabled ones.
fn count_resource_files(directory: &Path, kind: ResourceKind) -> usize {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| matches!(local_resource_without_metadata(entry.path(), kind), Ok(Some(_))))
        .count()
}

pub(crate) enum CheckOwner<'a> {
    Library,
    Assistant(Option<&'a crate::downloads::TurnReservations>),
}

fn check_target(version: &str, instance: Option<&str>) -> String {
    match instance {
        Some(id) => format!("instance:{id}"),
        None => format!("version:{version}"),
    }
}

#[tauri::command]
pub fn cancel_resource_checks(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) {
    state.control.cancel_resource_checks(&check_target(&version_id, instance_id.as_deref()));
}

#[tauri::command]
pub async fn check_resource_updates(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    request_id: Option<String>,
) -> AppResult<ResourceUpdateCheck> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            check_resource_updates_for_state(&state, version_id, instance_id, resource_type, CheckOwner::Library)
                .await
                .map(|(check, _)| check)
        })
        .await
}

/// The Library update check and Lumen's read-only tool share this path: the
/// same task registration, cancellation, Modrinth and CurseForge checks.
pub(crate) async fn check_resource_updates_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    owner: CheckOwner<'_>,
) -> AppResult<(ResourceUpdateCheck, usize)> {
    let kind = ResourceKind::parse(&resource_type)?;
    // Register all three kinds before they queue behind the same operation lock.
    let target = match owner {
        CheckOwner::Library => check_target(&version_id, instance_id.as_deref()),
        CheckOwner::Assistant(_) => "lumen".into(),
    };
    let task = state.control.enqueue("resource-check", &target, "检查资源更新")?;
    if let CheckOwner::Assistant(Some(turn)) = owner {
        turn.track(&state.control, &task, None);
    }
    let _operation = state.control.wait_for_turn(&state.operation, &task).await.map_err(expected)?;
    if !state.control.activate(&task) {
        state.control.cancel(&task);
        return Err(expected(CANCELLED));
    }
    let result: AppResult<(ResourceUpdateCheck, usize)> = state.control.during_cancellable_io(async {
        let target = resource_target(state, &version_id, instance_id.as_deref(), kind)?;
        let checked_files = count_resource_files(&target.directory, kind);
        let (mut updates, identified, modrinth_error) = resource_transactions::updates(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
        )
        .await
        .map_err(expected)?;
        // Modrinth wins: a file it identified never gets a CurseForge row.
        let curseforge = crate::curseforge::curseforge_updates(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
            &resource_type,
            &identified,
        )
        .await;
        // A cancel is never reported as a finished check, whatever CurseForge answered.
        state.control.checkpoint().await.map_err(expected)?;
        let (curseforge, curseforge_skipped, curseforge_incomplete, curseforge_error) = curseforge_part(curseforge)?;
        updates.extend(curseforge);
        Ok((ResourceUpdateCheck { updates, curseforge_skipped, curseforge_incomplete, curseforge_error, modrinth_error }, checked_files))
    }).await.unwrap_or_else(|error| Err(expected(error)));
    state.control.finish(&task, result.as_ref().err().map(|error| error.code.as_str()));
    result
}

#[tauri::command]
pub async fn update_resource(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
    new_version_id: String,
    source: Option<String>,
    new_file_id: Option<u64>,
    request_id: Option<String>,
) -> AppResult<ResourceInstall> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            update_resource_for_state(
                state.inner(),
                version_id,
                instance_id,
                resource_type,
                file_name,
                new_version_id,
                source,
                new_file_id,
            )
            .await
        })
        .await
}

/// The Library update command and Lumen's Controlled write tool share this
/// path, including the stopped-instance check, task registration and history.
pub(crate) async fn update_resource_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
    new_version_id: String,
    source: Option<String>,
    new_file_id: Option<u64>,
) -> AppResult<ResourceInstall> {
    let kind = ResourceKind::parse(&resource_type)?;
    let _operation = state.operation.lock().await;
    require_resource_stopped(state, &version_id, instance_id.as_deref())?;
    let task = state
        .control
        .begin("resource-update", &file_name, "更新资源及必需前置")?;
    let result: AppResult<ResourceInstall> = async {
        let target = resource_target(state, &version_id, instance_id.as_deref(), kind)?;
        match source.as_deref() {
            None | Some("modrinth") => {}
            Some("curseforge") => {
                let new_file_id = new_file_id.ok_or_else(|| expected("CurseForge 文件标识无效"))?;
                return crate::curseforge::update_one(
                    state,
                    &target.directory,
                    &target.minecraft,
                    target.loader.as_deref(),
                    target.detected_loader.as_deref(),
                    kind,
                    &resource_type,
                    &file_name,
                    new_file_id,
                )
                .await;
            }
            Some(_) => return Err(expected("资源来源无效")),
        }
        resource_transactions::update_one(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
            &file_name,
            &new_version_id,
        )
        .await
        .map_err(expected)
    }
    .await;
    state.control.finish(
        &task,
        result
            .as_ref()
            .err()
            .map(|error| error.detail.as_deref().unwrap_or(&error.code)),
    );
    result
}

#[tauri::command]
pub async fn list_resource_update_history(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
) -> Result<Vec<resource_transactions::ResourceHistory>, String> {
    let kind = ResourceKind::parse(&resource_type)?;
    let _operation = state.operation.lock().await;
    let directory = history_target(&state, &version_id, instance_id.as_deref(), kind)?;
    resource_transactions::history(&directory)
}

#[tauri::command]
pub async fn rollback_resource_update(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    update_id: String,
    request_id: Option<String>,
) -> AppResult<resource_transactions::RollbackResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            require_resource_stopped(&state, &version_id, instance_id.as_deref())?;
            let directory = history_target(&state, &version_id, instance_id.as_deref(), kind)?;
            resource_transactions::rollback(&directory, &update_id).map_err(expected)
        })
        .await
}

fn recover_resource_update_inner(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
    update_id: &str,
    running: &[crate::processes::RunningGame],
) -> AppResult<resource_transactions::RollbackResult> {
    let data = state.snapshot()?;
    let directory = resource_directory(&data, version_id, instance_id, kind)?;
    if target_running(&data, version_id, instance_id, running) {
        return Err(AppError::new(crate::errors::RESOURCE_RECOVERY_RUNNING)
            .with_detail("此目标的游戏仍在运行，请先退出游戏再恢复资源。"));
    }
    if let Some(instance) = crate::minecraft::target_instance(&data, version_id, instance_id)? {
        crate::instances::require_no_pending_restore(state, &instance.id)?;
    } else {
        crate::instances::require_version_available(state, Path::new(&data.config.game_directory), version_id)?;
    }
    resource_transactions::recover_one(&directory, update_id)
}

#[tauri::command]
pub async fn recover_resource_update(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    update_id: String,
    request_id: Option<String>,
) -> AppResult<resource_transactions::RollbackResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            let running = state.games.snapshot()?;
            recover_resource_update_inner(
                &state,
                &version_id,
                instance_id.as_deref(),
                kind,
                &update_id,
                &running,
            )
        })
        .await
}

fn local_resource(path: PathBuf, kind: ResourceKind) -> Result<Option<LocalResource>, String> {
    let Some((mut resource, metadata)) = local_resource_without_metadata(path, kind)? else {
        return Ok(None);
    };
    resource.metadata = matches!(kind, ResourceKind::Mod)
        .then(|| crate::mod_metadata::cached_metadata(Path::new(&resource.path), &metadata)).flatten();
    Ok(Some(resource))
}

pub(crate) fn resource_file_name(name: &str) -> (&str, bool) {
    if name.to_ascii_lowercase().ends_with(".disabled") {
        (&name[..name.len() - ".disabled".len()], false)
    } else {
        (name, true)
    }
}

/// File-state checks only; never opens the archive.
fn local_resource_without_metadata(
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

fn move_toggled_resource(source: &Path, target: &Path) -> Result<(), String> {
    crate::storage::retry_transient_io(|| crate::instances::publish_archive_file(source, target))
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
        let _operation = state.operation.lock().await;
        require_resource_stopped(state, &version_id, instance_id.as_deref())
            .map_err(|error| error.detail.unwrap_or(error.code))?;
        let directory = resource_directory(
            &state.snapshot()?,
            &version_id,
            instance_id.as_deref(),
            kind,
        )?;
        resource_transactions::require_no_pending(&directory)?;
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

async fn list_local_resources_inner(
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

fn list_local_resources_blocking(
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

fn read_local_mod_icon_blocking(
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
                let _operation = state.operation.lock().await;
                // Enabling or disabling is a write to the game directory.
                require_resource_stopped(&state, &version_id, instance_id.as_deref())?;
                let directory = resource_directory(
                    &state.snapshot()?,
                    &version_id,
                    instance_id.as_deref(),
                    kind,
                )?;
                resource_transactions::require_no_pending(&directory)?;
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
fn delete_file_names(file_names: Vec<String>) -> Result<Vec<String>, String> {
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
    resource_type: String,
    file_names: Vec<String>,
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
async fn delete_local_resources_inner(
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
            resource_transactions::require_no_pending(&directory)?;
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
            crate::storage::retry_transient_io(|| crate::instances::publish_archive_file(from, to))
        })?;
        Ok(DeleteResourcesResult { deleted: file_names })
    })
    .await
    .map_err(|_| expected("资源删除任务意外中止"))?
}

const DELETE_STAGE_PREFIX: &str = ".launcher-delete-";
/// The batch's file list, locked while the batch runs.
const DELETE_INTENT: &str = "delete-intent.json";
/// Present once every file is in the stage: the deletion is final.
const DELETE_COMMITTED: &str = "committed";
const MAX_DELETE_INTENT_BYTES: u64 = 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct DeleteIntent {
    files: Vec<DeleteEntry>,
}

#[derive(Serialize, Deserialize)]
struct DeleteEntry {
    folder: String,
    name: String,
}

fn write_delete_intent(path: &Path, intent: &DeleteIntent) -> std::io::Result<fs::File> {
    use std::io::Write;
    let temporary = path.with_extension("part");
    let mut file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&temporary)?;
    file.lock()?;
    file.write_all(&serde_json::to_vec(intent)?)?;
    file.sync_all()?;
    crate::instances::publish_archive_file(&temporary, path)?;
    Ok(file)
}

fn deletion_warning(logs: &Path, message: &str) {
    let line = format!("{} [warn] [resources] {message}\n", chrono::Utc::now().to_rfc3339());
    if let Err(error) = crate::process_output::append_log(logs, &line) {
        eprintln!("[voxelight/resources] {message} (logging failed: {error})");
    }
}

/// Move every selected file into one stage, then delete the stage's files.
/// The stage records the batch first, so a launcher that exits midway puts
/// it back (or finishes a committed one) at the next start.
fn delete_batch_using(
    logs: &Path,
    paths: &[(PathBuf, ResourceKind)],
    file_names: &[String],
    folders: &HashSet<&str>,
    move_file: impl Fn(&Path, &Path) -> std::io::Result<()>,
) -> AppResult<()> {
    let directory = paths[0].0.parent().ok_or("资源目录无效")?;
    let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
    fs::create_dir(&stage).map_err(|e| format!("无法创建独立暂存目录：{e}"))?;
    let intent_path = stage.join(DELETE_INTENT);
    let committed = stage.join(DELETE_COMMITTED);
    // Two folders can have a file with the same name.
    let cleanup = |published: bool| {
        if published {
            let _ = fs::remove_file(&committed);
            let _ = fs::remove_file(&intent_path);
        }
        for folder in folders {
            let _ = fs::remove_dir(stage.join(folder));
        }
        let _ = fs::remove_dir(&stage);
    };
    for folder in folders {
        if let Err(error) = fs::create_dir(stage.join(folder)) {
            cleanup(false);
            return Err(expected(format!("无法创建独立暂存目录：{error}")));
        }
    }
    let record = DeleteIntent {
        files: paths.iter().zip(file_names)
            .map(|((_, kind), name)| DeleteEntry { folder: kind.folder().into(), name: name.clone() })
            .collect(),
    };
    let intent = match write_delete_intent(&intent_path, &record) {
        Ok(intent) => intent,
        Err(error) => {
            cleanup(false);
            return Err(expected(format!("无法创建独立暂存目录：{error}")));
        }
    };
    let staged = |index: usize| stage.join(paths[index].1.folder()).join(&file_names[index]);
    let mut failed = None;
    for (index, name) in file_names.iter().enumerate() {
        if move_file(&paths[index].0, &staged(index)).is_err() {
            failed = Some((index, format!("无法删除资源文件：{name}")));
            break;
        }
    }
    if failed.is_none() {
        if let Err(error) = fs::OpenOptions::new().write(true).create_new(true).open(&committed)
            .and_then(|file| file.sync_all())
        {
            let _ = fs::remove_file(&committed);
            failed = Some((file_names.len(), format!("无法删除资源文件：{error}")));
        }
    }
    if let Some((count, message)) = failed {
        // Rollback must never overwrite a file that appeared at the original path.
        let mut removed = Vec::new();
        for i in (0..count).rev() {
            if move_file(&staged(i), &paths[i].0).is_err() {
                removed.push(format!("{}:{}", paths[i].1.project_type(), file_names[i]));
            }
        }
        if !removed.is_empty() {
            // The record stays, so the next start tries to put these back again.
            let detail = format!("{}{}", crate::errors::RESOURCE_DELETE_INCOMPLETE_PREFIX, stage.display());
            return Err(expected(detail).with_param("removed", removed));
        }
        drop(intent);
        cleanup(true);
        return Err(expected(message));
    }
    // Cleanup cannot turn an already committed deletion into a partial failure.
    // A file it cannot remove keeps the record for the next start.
    let mut kept = false;
    for index in 0..file_names.len() {
        let path = staged(index);
        if let Err(error) = crate::storage::retry_transient_io(|| fs::remove_file(&path)) {
            kept = true;
            deletion_warning(logs, &format!("kept {} for cleanup: {error}", path.display()));
        }
    }
    if !kept {
        drop(intent);
        cleanup(true);
    }
    Ok(())
}

/// Under the operation lock, put back a batch that stopped before it committed and
/// finish the cleanup of one that committed. Whatever cannot be reclaimed is
/// kept in its stage and logged.
pub(crate) fn recover_interrupted_deletions(state: &LauncherState) {
    let Ok(data) = state.snapshot() else { return };
    let mut games = HashSet::new();
    for folder in data.config.game_folder_roots() {
        let Ok(root) = crate::processes::configured_game_root(Path::new(&folder)) else { continue };
        if let Ok(entries) = fs::read_dir(root.join("versions")) {
            games.extend(entries.flatten().map(|entry| entry.path()));
        }
        games.insert(root);
    }
    for item in &data.instances {
        if let Ok(directory) = crate::minecraft::game_directory(&data.config, &item.version_id, Some(item)) {
            games.insert(directory);
        }
    }
    for game in games {
        let _ = recover_game_deletions(state, &game);
    }
}

// The stage in one resource folder can hold files from all three.
fn deletion_stages(game: &Path, include_unpublished: bool) -> Result<Vec<PathBuf>, String> {
    let mut stages = Vec::new();
    for kind in [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader] {
        let directory = game.join(kind.folder());
        reject_links(&directory)?;
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(crate::errors::RESOURCE_RECOVERY_REQUIRED.into()),
        };
        for entry in entries {
            let entry = entry.map_err(|_| crate::errors::RESOURCE_RECOVERY_REQUIRED)?;
            if entry.file_name().to_str().and_then(|name| crate::instances::stage_token(name, DELETE_STAGE_PREFIX)).is_none() {
                continue;
            }
            let stage = entry.path();
            reject_links(&stage)?;
            if entry.file_type().map_err(|_| crate::errors::RESOURCE_RECOVERY_REQUIRED)?.is_dir()
                && (stage.join(DELETE_INTENT).try_exists().unwrap_or(true)
                    || include_unpublished && stage.join(DELETE_INTENT).with_extension("part").try_exists().unwrap_or(true))
            {
                stages.push(stage);
            }
        }
    }
    Ok(stages)
}

fn deletion_pending(stage: &Path) -> String {
    format!("{}{}", crate::errors::RESOURCE_DELETE_INCOMPLETE_PREFIX, stage.display())
}

fn require_no_deletions(game: &Path) -> Result<(), String> {
    if let Some(stage) = deletion_stages(game, false)?.first() {
        return Err(deletion_pending(stage));
    }
    Ok(())
}

/// Only callers holding the operation lock may retry a deletion.
pub(crate) fn recover_game_deletions(state: &LauncherState, game: &Path) -> Result<(), String> {
    let stages = deletion_stages(game, true)?;
    if stages.is_empty() {
        return Ok(());
    }
    crate::instances::require_directory_available(state, game)?;
    state.games.require_directory_stopped(game, None, false)?;
    let mut pending = None;
    for stage in stages {
        if let Err(error) = recover_deletion(&stage) {
            deletion_warning(&state.data_dir.join("logs"), &format!("{}: {error}", stage.display()));
            pending.get_or_insert_with(|| deletion_pending(&stage));
        }
    }
    pending.map_or(Ok(()), Err)
}

// An interrupted write can leave only the locked record and empty folders.
// Never discard the record if any staged resource or unknown entry remains.
fn reclaim_empty_deletion(stage: &Path, path: &Path, file: fs::File) -> Result<(), String> {
    for kind in [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader] {
        let folder = stage.join(kind.folder());
        if fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir() && !linked(&m)) {
            let _ = fs::remove_dir(folder);
        }
    }
    if !fs::read_dir(stage).is_ok_and(|mut entries| {
        matches!(entries.next(), Some(Ok(entry)) if entry.path() == path) && entries.next().is_none()
    }) {
        return Err(deletion_pending(stage));
    }
    drop(file);
    fs::remove_file(path).and_then(|_| fs::remove_dir(stage)).map_err(|error| error.to_string())
}

fn recover_deletion(stage: &Path) -> Result<(), String> {
    let intent_path = stage.join(DELETE_INTENT);
    reject_links(&intent_path)?;
    let mut intent = match fs::OpenOptions::new().read(true).write(true).open(&intent_path) {
        Ok(intent) => intent,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let path = intent_path.with_extension("part");
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && !linked(&meta) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                _ => return Err(deletion_pending(stage)),
            }
            // A later cleanup would invalidate any inventory that captured this file.
            let file = fs::OpenOptions::new().read(true).write(true).open(&path)
                .map_err(|_| deletion_pending(stage))?;
            file.try_lock().map_err(|_| deletion_pending(stage))?;
            return reclaim_empty_deletion(stage, &path, file);
        }
        Err(error) => return Err(format!("cannot open the deletion record in {}: {error}", stage.display())),
    };
    match intent.try_lock() {
        Ok(()) => {}
        // Another launcher is running this deletion.
        Err(fs::TryLockError::WouldBlock) => return Err(deletion_pending(stage)),
        Err(fs::TryLockError::Error(error)) => {
            return Err(format!("cannot lock the deletion record in {}: {error}", stage.display()))
        }
    }
    let mut bytes = Vec::new();
    (&mut intent).take(MAX_DELETE_INTENT_BYTES).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    let record: DeleteIntent = match serde_json::from_slice(&bytes) {
        Ok(record) => record,
        // Legacy writers could stop partway through the final file itself.
        Err(error) if error.is_eof() && (bytes.len() as u64) < MAX_DELETE_INTENT_BYTES => {
            return reclaim_empty_deletion(stage, &intent_path, intent);
        }
        Err(_) => return Err(format!("the deletion record in {} is invalid; its files are kept", stage.display())),
    };
    let game = stage.parent().and_then(Path::parent).ok_or("invalid resource folder")?;
    let committed = match fs::symlink_metadata(stage.join(DELETE_COMMITTED)) {
        Ok(meta) if meta.is_file() && !linked(&meta) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        _ => return Err(format!("cannot determine deletion phase in {}; its files are kept", stage.display())),
    };
    let kinds = [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader];
    let mut retained = Vec::new();
    for entry in &record.files {
        if validate_id(&entry.name).is_err() || !kinds.iter().any(|kind| {
            kind.folder() == entry.folder && kind.accepts(resource_file_name(&entry.name).0)
        }) {
            return Err(format!("the deletion record in {} is invalid; its files are kept", stage.display()));
        }
        let staged = stage.join(&entry.folder).join(&entry.name);
        reject_links(&staged)?;
        match fs::symlink_metadata(&staged) {
            Ok(meta) if meta.is_file() => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => {
                retained.push(staged.display().to_string());
                continue;
            }
        }
        let reclaimed = if committed {
            match fs::remove_file(&staged) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        } else {
            // Never over a file that appeared at the original path since.
            let destination = game.join(&entry.folder).join(&entry.name);
            reject_links(&destination)?;
            crate::instances::publish_archive_file(&staged, &destination)
        };
        if reclaimed.is_err() {
            retained.push(staged.display().to_string());
        }
    }
    if !retained.is_empty() {
        return Err(format!("an interrupted deletion kept these files: {}", retained.join(", ")));
    }
    drop(intent);
    let _ = fs::remove_file(stage.join(DELETE_COMMITTED));
    let _ = fs::remove_file(&intent_path);
    for entry in &record.files {
        let _ = fs::remove_dir(stage.join(&entry.folder));
    }
    fs::remove_dir(stage).map_err(|error| format!("cannot remove {}: {error}", stage.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c5_count_enabled_mods_counts_only_enabled_top_level_jar_files() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/mod-count-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let mods = fixture.path().join("mods");
        assert_eq!(count_enabled_mods(&mods), Ok(0), "a missing folder means no mods");
        fs::create_dir_all(mods.join("sub")).unwrap();
        fs::create_dir(mods.join("e.jar")).unwrap();
        for name in ["a.jar", "B.JAR", "c.jar.disabled", "d.zip", "sub/x.jar"] {
            fs::write(mods.join(name), b"jar").unwrap();
        }
        assert_eq!(count_enabled_mods(&mods), Ok(2));
        let file = fixture.path().join("not-a-folder");
        fs::write(&file, b"").unwrap();
        assert!(count_enabled_mods(&file).is_err());
        #[cfg(windows)]
        {
            let alias = fixture.path().join("linked-mods");
            let output = std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(alias.to_string_lossy().replace('/', r"\"))
                .arg(mods.to_string_lossy().replace('/', r"\"))
                .output().unwrap();
            assert!(output.status.success(), "{output:?}");
            let counted = count_enabled_mods(&alias);
            let _ = fs::remove_dir(&alias);
            assert!(counted.is_err(), "a linked mods folder must not be followed");
        }
    }

    #[test]
    fn a4_same_root_blocks_reserved_mod_install_before_writing_in_the_target() {
        let fixture = crate::storage::SameRootFixture::new();
        let instance = &fixture.instance;
        let directory =
            resource_directory(&fixture.state.snapshot().unwrap(), &instance.version_id, Some(&instance.id), ResourceKind::Mod)
                .unwrap();
        assert!(!directory.exists());
        require_resource_stopped(&fixture.state, &instance.version_id, Some(&instance.id)).unwrap();
        fixture.mark_running();
        let request = ResourceRequest {
            source: ResourceSource::Modrinth,
            project_id: "fixture-project".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: instance.version_id.clone(),
                instance_id: Some(instance.id.clone()),
                file_id: None, resource_version_id: None,
            },
        };
        let task_id = fixture.state.control.reserve_resource(request.clone()).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let result = with_reserved_resource_task(&fixture.state, &task_id, request, async {
                    require_resource_stopped(&fixture.state, &instance.version_id, Some(&instance.id))?;
                    // A fixture side effect represents the download/writer after preflight.
                    fs::create_dir_all(&directory).unwrap();
                    fs::write(directory.join("fixture.jar"), b"test resource").unwrap();
                    Ok(())
                })
                .await;
                assert_eq!(result.unwrap_err().code, "instance.running");
            });
        assert!(!directory.exists(), "no installer artifact or staging directory");
    }

    #[test]
    fn a4_pinned_create_writers_keep_reservation_preflight_and_same_root_order() {
        fn section(source: &str, marker: &str) -> String {
            let (_, tail) = source.split_once(marker).unwrap_or_else(|| panic!("missing {marker}"));
            crate::storage::executable_source(tail.split_once("\n}").unwrap_or_else(|| panic!("unterminated {marker}")).0)
        }
        fn ordered(body: &str, markers: &[&str]) {
            let mut remaining = body;
            for marker in markers {
                let (_, next) = remaining.split_once(marker).unwrap_or_else(|| panic!("missing or out of order: {marker}"));
                remaining = next;
            }
        }
        let mr = include_str!("resources.rs");
        let cf = include_str!("curseforge.rs");
        ordered(&section(mr, "pub(crate) async fn with_reserved_resource_task<"), &[
            "claim_resource(id, request)", "wait_for_turn(&state.operation, id).await", "task.await",
        ]);
        ordered(&section(mr, "async fn create_with_modrinth("), &[
            "with_reserved_resource_task(", "let api = client(", "fetch_pinned_modrinth_version(",
            "validate_pinned_creation_pair(", "resource_transactions::preflight(", "install_loader_inner(",
            "create_resource_instance_then_install(", "require_resource_stopped(", "resource_target(",
            "resource_transactions::install(",
        ]);
        ordered(&section(cf, "pub(crate) async fn create_with_pinned_file("), &[
            "with_reserved_resource_task(", "let key = service_key(", "get_pinned_file(",
            "validate_pinned_creation_pair(", "prepare_install(", "install_loader_inner(",
            "create_resource_instance_then_install(", "require_resource_stopped(", "resource_target(",
            "resource_transactions::require_no_pending(", "install_prepared(",
        ]);
        ordered(&section(mr, "async fn create_resource_instance_then_install<"), &[
            "state.control.checkpoint().await", "create_instance_from_version_impl(", "into_instance(request, &instance)",
            "state.control.set_retry(task,", "state.control.checkpoint().await", "install(instance.clone()).await",
        ]);
    }


    #[test]
    fn a4_resource_writers_take_the_operation_lock_and_check_running_before_the_writer() {
        let modrinth = include_str!("resources.rs");
        let curseforge = include_str!("curseforge.rs");
        // Extend this table in C6 if installing an exact version adds a separate writer.
        const LOCK: &str = "let _operation = state.operation.lock().await;";
        // Installs into an existing instance run in the bodies that the one
        // request path dispatches to (run_resource_request).
        for (source, command, lock, writer) in [
            (modrinth, "async fn install_modrinth(", "with_reserved_resource_task(", "resource_transactions::install("),
            (modrinth, "pub(crate) async fn update_resource_for_state(", LOCK, "resource_transactions::update_one("),
            (modrinth, "pub(crate) async fn update_resource_for_state(", LOCK, "crate::curseforge::update_one("),
            (modrinth, "pub async fn rollback_resource_update(", LOCK, "resource_transactions::rollback("),
            (modrinth, "pub async fn toggle_resource(", LOCK, "move_toggled_resource(&source, &target)"),
            (modrinth, "async fn delete_local_resources_inner(", LOCK, "delete_batch_using("),
            (modrinth, "async fn delete_local_resources_inner(", LOCK, "fs::remove_file("),
            (curseforge, "pub(crate) async fn install_curseforge(", "with_reserved_resource_task(", "let key = service_key("),
        ] {
            let (_, body) = source.split_once(command).unwrap();
            let (body, _) = body.split_once("\n}").unwrap();
            let body = &crate::storage::executable_source(body);
            let lock = body.find(lock).expect(command);
            let guard = body
                .find("require_resource_stopped(")
                .and_then(|at| body[at..].find(", &version_id, instance_id.as_deref())?;").map(|end| (at, end)))
                .filter(|(_, end)| *end < 40)
                .map(|(at, _)| at)
                .expect(command);
            let write_or_network = body.find(writer).expect(command);
            assert!(lock < guard && guard < write_or_network, "{command}");
        }
        let (_, wrapper) = modrinth.split_once("pub(crate) async fn with_reserved_resource_task<").unwrap();
        let (wrapper, _) = wrapper.split_once("\n}").unwrap();
        let wrapper = &crate::storage::executable_source(wrapper);
        let turn = wrapper.find("let _operation = state.control.wait_for_turn(&state.operation, id).await?;").unwrap();
        // The named binding keeps the turn held until the task finishes.
        assert!(turn < wrapper.find("task.await").unwrap());
    }

    fn u2_delete_fixture(kind: ResourceKind) -> (crate::storage::SameRootFixture, PathBuf) {
        let fixture = crate::storage::SameRootFixture::new();
        let directory = resource_directory(
            &fixture.state.snapshot().unwrap(),
            &fixture.instance.version_id,
            Some(&fixture.instance.id),
            kind,
        )
        .unwrap();
        fs::create_dir_all(&directory).unwrap();
        (fixture, directory)
    }

    fn u2_delete_names(
        fixture: &crate::storage::SameRootFixture,
        kind: ResourceKind,
        file_names: Vec<String>,
    ) -> AppResult<DeleteResourcesResult> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(delete_local_resources_inner(
                &fixture.state,
                fixture.instance.version_id.clone(),
                Some(fixture.instance.id.clone()),
                vec![DeleteResourceGroup { resource_type: kind.project_type().into(), file_names }],
            ))
    }

    fn u2_delete(
        fixture: &crate::storage::SameRootFixture,
        kind: ResourceKind,
        names: &[&str],
    ) -> AppResult<DeleteResourcesResult> {
        u2_delete_names(fixture, kind, names.iter().map(|name| (*name).to_owned()).collect())
    }

    #[cfg(windows)]
    fn u2_delete_directory_link(link: &Path, target: &Path) {
        // mklink is a command-line tool, so give it ordinary paths rather than
        // the verbatim form canonicalization produces.
        let link = crate::storage::to_process_path(link).unwrap();
        let target = crate::storage::to_process_path(target).unwrap();
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', r"\"))
            .arg(target.to_string_lossy().replace('/', r"\"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    #[cfg(unix)]
    fn u2_delete_directory_link(link: &Path, target: &Path) {
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[cfg(windows)]
    fn u2_remove_directory_link(link: &Path) {
        fs::remove_dir(link).unwrap();
    }

    #[cfg(unix)]
    fn u2_remove_directory_link(link: &Path) {
        fs::remove_file(link).unwrap();
    }

    fn u2_pending_resource_transaction(directory: &Path) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let folder = directory
            .parent()
            .unwrap()
            .join(".launcher-resource-history")
            .join(directory.file_name().unwrap())
            .join(&id);
        fs::create_dir_all(folder.join("next")).unwrap();
        let journal = serde_json::json!({
            "id": id,
            "name": "Fixture transaction",
            "createdAt": "2026-01-01T00:00:00Z",
            "status": "staged",
            "directory": directory.to_string_lossy(),
            "projects": [],
            "beforeExists": false,
            "before": [],
            "after": [],
        });
        fs::write(folder.join("journal.json"), journal.to_string()).unwrap();
        id
    }

    #[test]
    fn mixed_delete_checks_every_folder_before_committing() {
        let (fixture, mods) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(mods.join("keep.jar"), b"first").unwrap();
        let packs = fixture.game.join("resourcepacks");
        fs::create_dir_all(&packs).unwrap();
        let shaders = fixture.game.join("shaderpacks");
        fs::create_dir_all(&shaders).unwrap();
        fs::write(shaders.join("other.zip"), b"shader").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let delete = || runtime.block_on(delete_local_resources_inner(
            &fixture.state,
            fixture.instance.version_id.clone(),
            Some(fixture.instance.id.clone()),
            vec![
                DeleteResourceGroup { resource_type: "mod".into(), file_names: vec!["keep.jar".into()] },
                DeleteResourceGroup { resource_type: "shader".into(), file_names: vec!["other.zip".into()] },
                DeleteResourceGroup { resource_type: "resourcepack".into(), file_names: vec!["other.zip".into()] },
            ],
        ));
        assert!(delete().is_err());
        assert!(mods.join("keep.jar").exists(), "the first group was already deleted");
        fs::write(packs.join("other.zip"), b"second").unwrap();
        delete().unwrap();
        assert!(!mods.join("keep.jar").exists());
        assert!(!packs.join("other.zip").exists());
        assert!(!shaders.join("other.zip").exists());
    }

    #[test]
    fn u2_delete_removes_enabled_and_disabled_files_for_every_resource_kind() {
        let expected = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        for (kind, names) in [
            (ResourceKind::Mod, ["alpha.jar", "beta.jar.disabled", "keep.jar"]),
            (ResourceKind::ResourcePack, ["alpha.zip", "beta.zip.disabled", "keep.zip"]),
            (ResourceKind::Shader, ["alpha.zip", "beta.zip.disabled", "keep.zip"]),
        ] {
            let (fixture, directory) = u2_delete_fixture(kind);
            for name in names {
                fs::write(directory.join(name), b"fixture").unwrap();
            }
            let result = u2_delete(&fixture, kind, &names[..2]).unwrap();
            assert_eq!(result.deleted, expected(&names[..2]));
            for name in &names[..2] {
                assert!(!directory.join(name).exists(), "{name} was deleted");
            }
            assert!(directory.join(names[2]).exists(), "an unselected file is kept");
        }
    }

    #[cfg(windows)]
    #[test]
    fn delete_batch_restores_earlier_files_when_a_later_file_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("alpha.jar"), b"first").unwrap();
        fs::write(directory.join("beta.jar"), b"locked").unwrap();
        let locked = fs::OpenOptions::new().read(true).share_mode(1)
            .open(directory.join("beta.jar")).unwrap();
        let names = ["alpha.jar", "beta.jar"];
        assert!(u2_delete(&fixture, ResourceKind::Mod, &names).is_err());
        drop(locked);
        assert_eq!(fs::read(directory.join("alpha.jar")).unwrap(), b"first");
        assert_eq!(fs::read(directory.join("beta.jar")).unwrap(), b"locked");
        assert_eq!(crate::parts::file_count(&directory), 2);
        u2_delete(&fixture, ResourceKind::Mod, &names).unwrap();
        assert_eq!(crate::parts::file_count(&directory), 0);
    }

    fn c10_batch(directory: &Path, names: &[&str]) -> (Vec<(PathBuf, ResourceKind)>, Vec<String>) {
        let paths = names.iter().map(|name| (directory.join(name), ResourceKind::Mod)).collect();
        (paths, names.iter().map(|name| (*name).to_owned()).collect())
    }

    #[test]
    fn follow_c10_conflicting_file_is_reported_in_the_launcher_log() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = interrupted_delete_stage(&directory);
        fs::write(directory.join("A.jar"), b"occupied").unwrap();
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&fixture.state);
        let log = fs::read_to_string(fixture.state.data_dir.join("logs/launcher-current.log")).unwrap_or_default();
        assert!(log.contains(stage.file_name().unwrap().to_str().unwrap()) && log.contains("A.jar"), "{log}");
    }

    #[test]
    fn c10_a_batch_deletion_stopped_midway_is_put_back_at_startup() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("A.jar"), b"first").unwrap();
        fs::write(directory.join("B.jar"), b"second").unwrap();
        let (paths, names) = c10_batch(&directory, &["A.jar", "B.jar"]);
        let moves = std::sync::atomic::AtomicUsize::new(0);
        // The launcher exits after moving A.jar and before moving B.jar.
        let exited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            delete_batch_using(&fixture.state.data_dir.join("logs"), &paths, &names, &HashSet::from(["mods"]), |from, to| {
                if moves.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 1 {
                    panic!("the launcher exited");
                }
                crate::instances::publish_archive_file(from, to)
            })
        }));
        assert!(exited.is_err());
        assert!(!directory.join("A.jar").exists());
        crate::modpacks::cleanup_stale_pack_staging(&fixture.state);
        assert_eq!(fs::read(directory.join("A.jar")).unwrap(), b"first", "the uncommitted deletion is put back");
        assert_eq!(fs::read(directory.join("B.jar")).unwrap(), b"second");
        assert_eq!(crate::parts::file_count(&directory), 2, "the stage is gone");
    }

    fn interrupted_delete_stage(directory: &Path) -> PathBuf {
        let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(stage.join("mods")).unwrap();
        fs::write(stage.join("mods/A.jar"), b"original").unwrap();
        fs::write(directory.join("B.jar"), b"second").unwrap();
        let record = DeleteIntent {
            files: ["A.jar", "B.jar"].into_iter()
                .map(|name| DeleteEntry { folder: "mods".into(), name: name.into() }).collect(),
        };
        write_delete_intent(&stage.join(DELETE_INTENT), &record).unwrap();
        stage
    }

    #[test]
    fn deletion_publishes_only_complete_intents_and_reclaims_empty_stages() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(stage.join("mods")).unwrap();
        let intent = stage.join(DELETE_INTENT);
        fs::write(intent.with_extension("part"), b"{").unwrap();
        let record = DeleteIntent { files: vec![] };
        assert!(write_delete_intent(&intent, &record).is_err());
        assert!(!intent.exists());
        require_no_deletions(&fixture.game).unwrap();
        fs::write(stage.join("mods/A.jar"), b"user").unwrap();
        recover_interrupted_deletions(&fixture.state);
        assert_eq!(fs::read(stage.join("mods/A.jar")).unwrap(), b"user");
        fs::remove_file(stage.join("mods/A.jar")).unwrap();
        recover_interrupted_deletions(&fixture.state);
        assert!(!stage.exists());

        // Earlier versions wrote directly to the final name.
        fs::create_dir_all(stage.join("mods")).unwrap();
        fs::write(&intent, b"{").unwrap();
        fs::write(stage.join("mods/A.jar"), b"original").unwrap();
        recover_interrupted_deletions(&fixture.state);
        assert!(intent.exists() && stage.join("mods/A.jar").is_file());
        fs::remove_file(stage.join("mods/A.jar")).unwrap();
        recover_interrupted_deletions(&fixture.state);
        require_no_deletions(&fixture.game).unwrap();
        assert!(!stage.exists());
    }

    #[test]
    fn follow_c10_refresh_retries_after_reconnect_but_skips_busy_games() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = interrupted_delete_stage(&directory);
        let offline = fixture.root().join("disconnected");
        fs::rename(&fixture.game, &offline).unwrap();
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&fixture.state);
        fs::rename(offline, &fixture.game).unwrap();
        let busy = fixture.state.operation.try_lock().unwrap();
        crate::instances::sync_version_instances_reporting(&fixture.state).unwrap();
        assert!(stage.is_dir());
        drop(busy);
        crate::instances::sync_version_instances_reporting(&fixture.state).unwrap();
        assert_eq!(fs::read(directory.join("A.jar")).unwrap(), b"original");
        assert!(!stage.exists());
        let stage = interrupted_delete_stage(&directory);
        fs::remove_file(directory.join("A.jar")).unwrap();
        fixture.mark_running();
        crate::instances::sync_version_instances_reporting(&fixture.state).unwrap();
        assert!(stage.is_dir() && !directory.join("A.jar").exists());
    }

    #[test]
    fn follow_c10_unresolved_batch_blocks_launch_and_cross_folder_writes() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = interrupted_delete_stage(&directory);
        fs::write(directory.join("A.jar"), b"occupied").unwrap();
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&fixture.state);
        assert!(resource_transactions::require_launch_ready(&fixture.game).is_err());
        assert!(resource_transactions::require_no_pending(&fixture.game.join("shaderpacks")).is_err());
        assert!(u2_delete(&fixture, ResourceKind::Mod, &["B.jar"]).is_err());
        assert_eq!(fs::read(directory.join("A.jar")).unwrap(), b"occupied");
        assert!(stage.join("mods/A.jar").is_file() && directory.join("B.jar").is_file());
    }

    #[test]
    fn c10_an_unreadable_commit_phase_keeps_the_record_and_staged_file() {
        let (_fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(stage.join("mods")).unwrap();
        fs::write(stage.join("mods/A.jar"), b"staged").unwrap();
        let record = DeleteIntent {
            files: vec![DeleteEntry { folder: "mods".into(), name: "A.jar".into() }],
        };
        write_delete_intent(&stage.join(DELETE_INTENT), &record).unwrap();
        fs::create_dir(stage.join(DELETE_COMMITTED)).unwrap();
        assert!(recover_deletion(&stage).is_err());
        assert!(stage.join(DELETE_INTENT).is_file());
        assert!(stage.join("mods/A.jar").is_file());
        assert!(!directory.join("A.jar").exists());
    }

    #[test]
    fn c10_the_startup_recovery_leaves_a_running_batch_deletion_alone() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("A.jar"), b"first").unwrap();
        fs::write(directory.join("B.jar"), b"second").unwrap();
        let (paths, names) = c10_batch(&directory, &["A.jar", "B.jar"]);
        delete_batch_using(&fixture.state.data_dir.join("logs"), &paths, &names, &HashSet::from(["mods"]), |from, to| {
            if to.ends_with("B.jar") {
                // Another launcher starts while this batch runs.
                recover_interrupted_deletions(&fixture.state);
                assert!(!directory.join("A.jar").exists(), "a running batch is not put back");
            }
            crate::instances::publish_archive_file(from, to)
        })
        .unwrap();
        assert_eq!(crate::parts::file_count(&directory), 0);
    }

    #[cfg(windows)]
    #[test]
    fn c10_a_committed_batch_deletion_finishes_its_cleanup_at_startup() {
        use std::os::windows::fs::OpenOptionsExt;
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("A.jar"), b"first").unwrap();
        fs::write(directory.join("B.jar"), b"second").unwrap();
        let (paths, names) = c10_batch(&directory, &["A.jar", "B.jar"]);
        let held = std::cell::RefCell::new(Vec::new());
        // A scanner keeps the staged B.jar open, so the cleanup cannot delete it.
        delete_batch_using(&fixture.state.data_dir.join("logs"), &paths, &names, &HashSet::from(["mods"]), |from, to| {
            crate::instances::publish_archive_file(from, to)?;
            if to.ends_with("B.jar") {
                held.borrow_mut().push(fs::OpenOptions::new().read(true).share_mode(1).open(to)?);
            }
            Ok(())
        })
        .unwrap();
        let log = fs::read_to_string(fixture.state.data_dir.join("logs/launcher-current.log")).unwrap();
        assert!(log.contains(DELETE_STAGE_PREFIX) && log.contains("B.jar"));
        drop(held);
        assert!(!directory.join("A.jar").exists());
        assert!(!directory.join("B.jar").exists());
        crate::modpacks::cleanup_stale_pack_staging(&fixture.state);
        assert!(!directory.join("B.jar").exists(), "a committed deletion is not undone");
        assert_eq!(crate::parts::file_count(&directory), 0, "the stage is reclaimed");
    }

    #[test]
    fn committed_deletion_waits_for_restore_recovery() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = interrupted_delete_stage(&directory);
        fs::write(stage.join(DELETE_COMMITTED), b"").unwrap();
        let folder = fixture.state.data_dir.join("instance-backups/base");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("restore-in-progress.json");
        fs::write(&path, serde_json::json!({
            "token":uuid::Uuid::new_v4(), "before":{"gameDirectory":fixture.game},
            "after":{"gameDirectory":fixture.game}, "selected":{"id":uuid::Uuid::new_v4(),"manifestSha256":"test"}
        }).to_string()).unwrap();
        recover_interrupted_deletions(&fixture.state);
        assert!(stage.join("mods/A.jar").is_file());
        fs::remove_file(path).unwrap();
        recover_interrupted_deletions(&fixture.state);
        assert!(!stage.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_unpublished_deletion_defers_updates_but_not_launch() {
        use std::os::windows::fs::OpenOptionsExt;
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = directory.join(format!("{DELETE_STAGE_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(stage.join("mods")).unwrap();
        let part = stage.join(DELETE_INTENT).with_extension("part");
        fs::write(&part, b"{").unwrap();
        let state = Arc::new(fixture.state);
        let update = |scanner: Option<fs::File>| tauri::async_runtime::block_on(resource_transactions::stage_commit_checked(
            &state, &directory, "update", vec![], None, None, |_, _, _| true,
            move |next, _| async move {
                // Release after copying but before the directory swap.
                drop(scanner);
                fs::write(next.join("new.jar"), b"new").unwrap();
                Ok(())
            },
        ));
        // A scanner can prevent either opening for write or removal alone.
        for share in [1, 3] {
            let scanner = fs::OpenOptions::new().read(true).share_mode(share).open(&part).unwrap();
            resource_transactions::require_launch_ready(&fixture.game).unwrap();
            let error = update(Some(scanner)).unwrap_err();
            assert!(error.starts_with(crate::errors::RESOURCE_DELETE_INCOMPLETE_PREFIX), "{error}");
            assert!(!directory.join("new.jar").exists());
        }
        let (id, ()) = update(None).unwrap();
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&state);
        resource_transactions::rollback(&directory, &id).unwrap();
        assert!(!stage.exists() && !directory.join("new.jar").exists());
    }

    #[test]
    fn follow_retained_deletion_never_enters_an_update_inventory() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let stage = interrupted_delete_stage(&directory);
        fs::rename(directory.join("B.jar"), stage.join("mods/B.jar")).unwrap();
        fs::write(stage.join(DELETE_COMMITTED), b"").unwrap();
        let state = Arc::new(fixture.state);
        let (id, ()) = tauri::async_runtime::block_on(resource_transactions::stage_commit_checked(
            &state, &directory, "update", vec![], None, None, |_, _, _| true,
            |next, _| async move {
                fs::write(next.join("new.jar"), b"new").unwrap();
                Ok(())
            },
        )).unwrap();
        crate::modpacks::cleanup_stale_pack_staging_at_startup(&state);
        resource_transactions::rollback(&directory, &id).unwrap();
        assert!(!stage.exists() && !directory.join("new.jar").exists());
    }

    #[test]
    fn u2_delete_refuses_a_running_instance_or_same_root_game_without_deleting_any_file() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
        fixture.mark_running();
        let error = u2_delete(&fixture, ResourceKind::Mod, &["alpha.jar"]).unwrap_err();
        assert_eq!(error.code, "instance.running");
        assert!(directory.join("alpha.jar").exists());
    }

    #[test]
    fn u2_delete_refuses_a_pending_resource_transaction_without_deleting_any_file() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
        u2_pending_resource_transaction(&directory);
        let error = u2_delete(&fixture, ResourceKind::Mod, &["alpha.jar"]).unwrap_err();
        assert_eq!(error.code, "resource.recoveryRequired");
        assert!(directory.join("alpha.jar").exists());
    }

    #[test]
    fn u2_delete_refuses_linked_directory_or_file_without_deleting_any_file() {
        // The resource directory itself may not be a link.
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        let real = fixture.root().join("real-mods");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("keep.jar"), b"fixture").unwrap();
        fs::remove_dir(&directory).unwrap();
        u2_delete_directory_link(&directory, &real);
        assert!(u2_delete(&fixture, ResourceKind::Mod, &["keep.jar"]).is_err());
        assert!(real.join("keep.jar").exists());
        u2_remove_directory_link(&directory);

        // A linked member fails preflight before the valid files in the same
        // batch are removed.
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
        let outside = fixture.root().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("outside.jar"), b"fixture").unwrap();
        let linked_file = directory.join("linked.jar");
        u2_delete_directory_link(&linked_file, &outside);
        assert!(u2_delete(&fixture, ResourceKind::Mod, &["alpha.jar", "linked.jar"]).is_err());
        assert!(directory.join("alpha.jar").exists());
        assert!(outside.join("outside.jar").exists());
        u2_remove_directory_link(&linked_file);
    }

    #[test]
    fn u2_delete_refuses_traversal_non_resource_or_missing_files_without_partial_deletion() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("alpha.jar"), b"fixture").unwrap();
        fs::write(directory.join("notes.txt"), b"fixture").unwrap();
        fs::create_dir(directory.join("folder.jar")).unwrap();
        for names in [
            vec!["alpha.jar", "../outside.jar"],
            vec!["alpha.jar", "notes.txt"],
            vec!["alpha.jar", "missing.jar"],
            vec!["alpha.jar", "folder.jar"],
        ] {
            assert!(u2_delete(&fixture, ResourceKind::Mod, &names).is_err());
            assert!(directory.join("alpha.jar").exists(), "{names:?}");
            assert!(directory.join("notes.txt").exists(), "{names:?}");
            assert!(directory.join("folder.jar").is_dir(), "{names:?}");
        }
    }

    #[test]
    fn u2_delete_deduplicates_case_insensitively_and_rejects_empty_or_oversized_batches() {
        let (fixture, directory) = u2_delete_fixture(ResourceKind::Mod);
        fs::write(directory.join("Alpha.jar"), b"fixture").unwrap();
        fs::write(directory.join("Beta.jar"), b"fixture").unwrap();
        let result = u2_delete(
            &fixture,
            ResourceKind::Mod,
            &["Alpha.jar", "Beta.jar", "Alpha.jar", "alpha.JAR"],
        )
        .unwrap();
        assert_eq!(result.deleted, vec!["Alpha.jar".to_owned(), "Beta.jar".to_owned()]);
        assert!(!directory.join("Alpha.jar").exists());
        assert!(!directory.join("Beta.jar").exists());

        let empty = u2_delete(&fixture, ResourceKind::Mod, &[]).unwrap_err();
        assert!(empty.detail.unwrap_or_default().contains("选择"));
        let too_many: Vec<String> = (0..501).map(|index| format!("{index}.jar")).collect();
        let oversized = u2_delete_names(&fixture, ResourceKind::Mod, too_many).unwrap_err();
        assert!(oversized.detail.unwrap_or_default().contains("500"));
    }

    #[test]
    fn u1264_curseforge_create_reservation_requires_the_exact_pinned_file() {
        let request = |file: Option<u64>| {
            let mut payload = serde_json::json!({
                "source": "curseforge", "projectId": "90210", "resourceType": "mod",
                "target": { "mode": "create", "gameVersion": "1.20.1", "loader": "quilt", "name": "Fixture" },
            });
            if let Some(file) = file { payload["target"]["fileId"] = file.into(); }
            serde_json::from_value::<ResourceRequest>(payload).expect("Create must retain the exact CurseForge file")
        };
        let old = request(Some(8675309));
        validate_resource_request(&old).unwrap();
        assert!(validate_resource_request(&request(None)).is_err());
        assert!(validate_resource_request(&request(Some(0))).is_err());
        assert!(validate_resource_request(&request(Some(u64::from(u32::MAX) + 1))).is_err());
        let control = crate::downloads::DownloadControl::default();
        let id = control.reserve_resource(old.clone()).unwrap();
        assert!(control.claim_resource(&id, request(None)).is_err());
        assert!(control.claim_resource(&id, request(Some(8675310))).is_err());
        control.claim_resource(&id, old.clone()).unwrap();
        assert!(control.claim_resource(&id, old).is_err());
    }

    #[test]
    fn u1264_create_reservation_requires_the_exact_pinned_file() {
        let request = |pin: Option<&str>| {
            let mut payload = serde_json::json!({
                "source": "modrinth", "projectId": "fixture-project", "resourceType": "mod",
                "target": { "mode": "create", "gameVersion": "1.20.1", "loader": "quilt", "name": "Fixture" },
            });
            if let Some(pin) = pin {
                payload["target"]["resourceVersionId"] = serde_json::json!(pin);
            }
            serde_json::from_value::<ResourceRequest>(payload)
                .expect("Create must deserialize the selected historical version into the task identity")
        };
        let control = crate::downloads::DownloadControl::default();
        let old = request(Some("older-release"));
        validate_resource_request(&old).unwrap();
        let id = control.reserve_resource(old.clone()).unwrap();
        assert!(control.claim_resource(&id, request(None)).is_err());
        assert!(control.claim_resource(&id, request(Some("newer-release"))).is_err());
        control.claim_resource(&id, old.clone()).unwrap();
        assert!(control.claim_resource(&id, old).is_err());
    }

    #[test]
    fn u1264_reserved_modrinth_version_is_part_of_the_single_use_claim() {
        let request = |pin: Option<&str>| {
            let mut value = serde_json::json!({
                "source":"modrinth", "projectId":"fixture-project", "resourceType":"mod",
                "target":{"mode":"existing", "versionId":"1.21.1", "instanceId":"fixture-instance"}
            });
            if let Some(pin) = pin {
                value["target"]["resourceVersionId"] = serde_json::json!(pin);
            }
            serde_json::from_value::<ResourceRequest>(value)
                .expect("resource version is explicit in the reservation contract")
        };

        let control = crate::downloads::DownloadControl::default();
        let pinned = request(Some("older-release"));
        let reservation = control.reserve_resource(pinned.clone()).unwrap();
        assert!(control.claim_resource(&reservation, request(None)).is_err());
        assert!(control.claim_resource(&reservation, request(Some("newer-release"))).is_err());
        control.claim_resource(&reservation, pinned.clone()).unwrap();
        assert!(control.claim_resource(&reservation, pinned).is_err());
    }


    #[test]
    fn u1264_reservation_validates_the_pinned_identity_by_source() {
        let request = |source, file_id, pin| {
            serde_json::from_value::<ResourceRequest>(serde_json::json!({
                "source": source, "projectId": if source == "modrinth" {"example"} else {"123"},
                "resourceType":"mod",
                "target":{"mode":"existing", "versionId":"1.21.1",
                    "fileId":file_id, "resourceVersionId":pin}
            }))
            .unwrap()
        };
        for args in [
            ("modrinth", Some(2_u64), None),
            ("curseforge", None, Some("historic")),
            ("modrinth", Some(2), Some("historic")),
            ("modrinth", None, Some("malformed/id")),
            ("curseforge", Some(u64::from(u32::MAX) + 1), None),
        ] {
            assert!(validate_resource_request(&request(args.0, args.1, args.2)).is_err());
        }
        for args in [
            ("modrinth", None, Some("historic")),
            ("curseforge", Some(2), None),
            ("modrinth", None, None),
            ("curseforge", None, None),
        ] {
            validate_resource_request(&request(args.0, args.1, args.2)).unwrap();
        }
    }

    fn pinned_fixture(id: &str, project: &str, game: &str, loader: &str, file: &str) -> Version {
        serde_json::from_value(serde_json::json!({
            "id": id, "project_id": project, "game_versions": [game], "loaders": [loader],
            "version_type": "release",
            "files": [{"filename": file, "url": "https://cdn.modrinth.com/fixture",
                "primary": true, "size": 1, "hashes": {"sha512": "0".repeat(128)}}]
        })).unwrap()
    }

    #[test]
    fn u1264_pinned_validator_rejects_project_response_identity_loader_game_and_file_mismatches() {
        let check = |version| validate_pinned_version(
            version, "older", "project", ResourceKind::Mod, "1.21.1", Some("fabric"),
        );
        let wrong_project = check(pinned_fixture("older", "different", "1.21.1", "fabric", "a.jar"))
            .err().unwrap();
        assert_eq!(wrong_project.detail.as_deref(), Some("Modrinth 版本与项目标识不一致"));
        let wrong_response = check(pinned_fixture("different", "project", "1.21.1", "fabric", "a.jar"))
            .err().unwrap();
        assert_eq!(wrong_response.detail.as_deref(), Some("Modrinth 版本与项目标识不一致"));
        for (game, loader) in [("1.20.1", "fabric"), ("1.21.1", "forge")] {
            let error = check(pinned_fixture("older", "project", game, loader, "a.jar"))
                .err().unwrap();
            assert_eq!(error.code, "resource.noCompatibleVersion");
        }
        assert!(check(pinned_fixture("older", "project", "1.21.1", "fabric", "a.zip")).is_err());
        assert_eq!(check(pinned_fixture("older", "project", "1.21.1", "fabric", "a.jar")).unwrap().id, "older");
    }

    #[test]
    fn u1264_pinned_plan_exposes_only_targets_compatible_with_the_requested_version() {
        let (root, state) = resource_fixture();
        let project = serde_json::from_value(serde_json::json!({
            "id":"fixture-project", "title":"Fixture resource", "project_type":"mod"
        })).unwrap();
        let versions = [
            pinned_fixture("older", "fixture-project", "1.20.1", "fabric", "old.jar"),
            pinned_fixture("newer", "fixture-project", "1.21.1", "fabric", "new.jar"),
        ];
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let target = |pin: Option<&str>| {
            let selected = if pin == Some("older") { &versions[..1] } else { versions.as_slice() };
            rt.block_on(resolve_plan(
                &state, &project, selected, ResourceKind::Mod, pin.is_some(),
                std::future::ready(Ok(serde_json::json!({"versions": [
                    {"id": "1.21.1", "type":"release"}, {"id":"1.20.1", "type":"release"}
                ]}))),
            )).unwrap()
        };
        let all = target(None);
        assert!(all.targets.iter().any(|row| row.compatible && row.resource_version_id.as_deref() == Some("newer")));
        let old = target(Some("older"));
        assert!(!old.targets.iter().any(|row| row.compatible));
        assert_eq!(old.suggestion.unwrap().game_version, "1.20.1");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn a_conversion_directory_error_does_not_exhaust_suggested_names() {
        let (root, state) = resource_fixture();
        // An unavailable journal directory affects every name equally.
        fs::write(root.join("instance-conversions"), b"not a directory").unwrap();
        let project = serde_json::from_value(serde_json::json!({
            "id":"fixture-project", "title":"Pack", "project_type":"mod"
        })).unwrap();
        let versions = [pinned_fixture("one", "fixture-project", "1.21.1", "fabric", "a.jar")];
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let plan = rt.block_on(resolve_plan(
            &state, &project, &versions, ResourceKind::Mod, false,
            std::future::ready(Ok(serde_json::json!({"versions": [{"id": "1.21.1", "type":"release"}]}))),
        )).unwrap();
        let name = plan.suggestion.unwrap().name;
        let creation = resource_create_folder(&state, &name, "1.21.1");
        drop(state);
        cleanup_fixture(root);
        assert!(plan.targets.iter().any(|row| row.compatible));
        assert_eq!(name, "Pack");
        assert!(creation.is_err(), "creation must still verify availability");
    }

    #[test]
    fn the_suggested_instance_name_can_be_used_as_it_is() {
        let (root, state) = resource_fixture();
        let versions = [pinned_fixture("one", "fixture-project", "1.21.1", "fabric", "a.jar")];
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for (title, pinned, expected_name) in [
            ("Chat: Heads?", false, "Chat- Heads-"),
            ("Fabric-Test", false, "Fabric-Test-2"),
            ("Fabric-Test", true, "Fabric-Test-2"),
        ] {
            let project = serde_json::from_value(serde_json::json!({
                "id":"fixture-project", "title":title, "project_type":"mod"
            })).unwrap();
            let name = rt.block_on(resolve_plan(
                &state, &project, &versions, ResourceKind::Mod, pinned,
                std::future::ready(Ok(serde_json::json!({"versions": [{"id": "1.21.1", "type":"release"}]}))),
            )).unwrap().suggestion.unwrap().name;
            assert_eq!(name, expected_name);
            assert_eq!(resource_create_folder(&state, &name, "1.21.1").unwrap(), name);
        }
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn u1264_pinned_install_uses_the_same_reserved_h06_and_journal_boundaries() {
        let (_, body) = include_str!("resources.rs").split_once("async fn install_modrinth(").unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let reserve = body.find("with_reserved_resource_task(").unwrap();
        let h06 = body.find("require_resource_stopped(").unwrap();
        let validate = body.find("select_modrinth_install_version(").unwrap();
        let write = body.find("resource_transactions::install(").unwrap();
        assert!(reserve < h06 && h06 < validate && validate < write);
    }

    #[test]
    fn discover_cancel_queued_own_task_without_touching_another_same_project() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (root, state) = resource_fixture();
            let guard = state.operation.lock().await;
            let request = |instance_id: &str| ResourceRequest {
                source: ResourceSource::Modrinth,
                project_id: "same-project".into(),
                resource_type: "mod".into(),
                target: ReservedTarget::Existing {
                    version_id: "fabric-test".into(),
                    instance_id: Some(instance_id.into()),
                    file_id: None, resource_version_id: None,
                },
            };
            let existing = state.control.reserve_resource(request("running-instance")).unwrap();
            assert!(state.control.activate(&existing));
            let own = state.control.reserve_resource(request("waiting-instance")).unwrap();
            assert!(state.control.claim_resource(&own, request("running-instance")).is_err());
            {
                let started = with_reserved_resource_task(&state, &own, request("waiting-instance"), async {
                    panic!("the cancelled request must not start");
                    #[allow(unreachable_code)]
                    Ok::<(), AppError>(())
                });
                tokio::pin!(started);
                assert!(futures_util::poll!(&mut started).is_pending(), "install must wait on the operation lock");
                assert!(state.control.claim_resource(&own, request("waiting-instance")).is_err(), "a claim is single-use");
                state.control.cancel(&own);
                let error = tokio::time::timeout(Duration::from_secs(1), started).await.unwrap().unwrap_err();
                assert_eq!(error.code, "download.cancelled");
            }
            assert_eq!(state.control.list().iter().find(|row| row.id == existing).unwrap().status, "running");
            assert_eq!(state.control.list().iter().find(|row| row.id == own).unwrap().status, "cancelled");
            state.control.finish(&existing, None);
            drop(guard);
            drop(state);
            cleanup_fixture(root);
        });
    }

    #[test]
    fn aurora_all_resource_checks_are_cancellable_before_the_operation_lock() {
        let (root, state) = resource_fixture();
        tauri::async_runtime::block_on(async {
            let _guard = state.operation.lock().await;
            let check = |kind: &str| check_resource_updates_for_state(
                &state, "1.21".into(), Some("Aurora".into()), kind.to_owned(), CheckOwner::Library,
            );
            let mut pending = std::pin::pin!(futures_util::future::join_all(
                ["mod", "resourcepack", "shader"].map(check)
            ));
            assert!(futures_util::poll!(&mut pending).is_pending());
            assert_eq!(state.control.list().len(), 3);
            let active = state.control.begin("resource-check", "instance:Aurora", "Aurora").unwrap();
            let mut running = std::pin::pin!(state.control.during_cancellable_io(std::future::pending::<()>()));
            assert!(futures_util::poll!(&mut running).is_pending());
            let turn = crate::downloads::TurnReservations::default();
            let mut assistant = std::pin::pin!(check_resource_updates_for_state(
                &state, "1.21".into(), Some("Aurora".into()), "mod".into(), CheckOwner::Assistant(Some(&turn)),
            ));
            assert!(futures_util::poll!(&mut assistant).is_pending());
            state.control.cancel_resource_checks(&check_target("1.21", Some("Aurora-2")));
            assert_eq!(state.control.list().len(), 5);
            assert!(futures_util::poll!(&mut running).is_pending());
            state.control.cancel_resource_checks(&check_target("1.21", Some("Aurora")));
            assert_eq!(running.await.unwrap_err(), CANCELLED);
            assert!(state.control.finish(&active, Some(CANCELLED)));
            assert!(futures_util::poll!(&mut assistant).is_pending());
            turn.cancel();
            assert!(assistant.await.is_err());
            assert!(pending.await.iter().all(Result::is_err));
            assert!(state.control.list().is_empty());
        });
        drop(state);
        cleanup_fixture(root);
    }

    fn resource_fixture() -> (PathBuf, Arc<LauncherState>) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/resource-tests")
            .join(uuid::Uuid::new_v4().to_string());
        for (id, metadata) in [
            (
                "fabric-test",
                serde_json::json!({"inheritsFrom":"1.21.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.9"}],"launcherMetadata":{"loaderVersion":"0.16.9"}}),
            ),
            ("1.21.1", serde_json::json!({"id":"1.21.1"})),
        ] {
            let directory = root.join("versions").join(id);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
        }
        let state = Arc::new(LauncherState::test_fixture(
            root.clone(),
            Persisted {
                config: crate::models::Config {
                    game_directory: root.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                ..Default::default()
            },
            crate::storage::test_client(),
        ));
        (root, state)
    }

    fn cleanup_fixture(root: PathBuf) {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests");
        assert!(
            root.is_absolute()
                && root.starts_with(parent)
                && root.file_name().unwrap().to_string_lossy().len() == 36
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resource_list_skips_a_vanished_entry() {
        let (root, state) = resource_fixture();
        let path = root.join("temporary.jar");
        fs::write(&path, b"temporary").unwrap();
        fs::remove_file(&path).unwrap();
        let row = local_resource(path, ResourceKind::Mod);
        drop(state);
        cleanup_fixture(root);
        assert!(row.unwrap().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn toggle_preserves_a_destination_created_while_the_source_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let source = directory.join("a.jar.disabled");
        let target = directory.join("a.jar");
        fs::write(&source, b"disabled").unwrap();
        let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&source).unwrap();
        let runtime = c8_runtime();
        let appeared = target.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            fs::write(appeared, b"external").unwrap();
            drop(lock);
        });
        let result = runtime.block_on(toggle_resource_for_state(
            &state, "fabric-test".into(), None, "mod".into(), "a.jar.disabled".into(),
        ));
        writer.join().unwrap();
        let files = (fs::read(&source), fs::read(&target));
        drop(state);
        cleanup_fixture(root);
        assert_eq!(files.0.unwrap(), b"disabled");
        assert_eq!(files.1.unwrap(), b"external");
        let error = expected(result.err().unwrap());
        assert_eq!(error.code, "resource.sameName");
        assert_eq!(error.params["file"], "a.jar");
    }

    #[test]
    fn cancelled_loader_registers_no_instance_and_finishes_cancelled() {
        let (root, state) = resource_fixture();
        let task = state.control.begin("resource", "project", "创建并安装").unwrap();
        state.control.cancel(&task);
        let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
            &state,
            &task,
            "Example".into(),
            "fabric-test".into(),
            None,
            |_| async { panic!("cancelled install must not start") },
        ));
        let error = result.err().unwrap();
        assert_eq!(error.code, "download.cancelled");
        finish_resource_task(&state, &task, Some(&error));
        assert!(state.snapshot().unwrap().instances.is_empty());
        assert!(!root.join("instances").exists());
        let jobs = state.control.list();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].status, "cancelled");
        assert_eq!(jobs[0].kind, "resource");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn resource_creation_records_the_instance_in_history() {
        let (root, state) = resource_fixture();
        let task = state.control.begin("resource", "project", "Install").unwrap();
        let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
            &state, &task, "Example".into(), "fabric-test".into(), None,
            |_| async { Ok(ResourceInstall {
                name: "Example".into(), file_name: "file.jar".into(), path: "mods/file.jar".into(),
                warning: None, update_id: None, dependency_count: 0, changed_count: 1, already_installed: false,
            }) },
        )).unwrap();
        finish_resource_task(&state, &task, None);
        let job = &state.control.list()[0];
        assert_eq!(job.result_instance_id.as_ref(), Some(&result.instance.id));
        assert_eq!(job.result_game_folder.as_ref(), Some(&result.instance.game_folder));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn cancellation_after_creation_keeps_instance_and_finishes_cancelled() {
        let (root, state) = resource_fixture();
        let task = state.control.begin("resource", "project", "创建并安装").unwrap();
        let install_state = state.clone();
        let install_task = task.clone();
        let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
            &state,
            &task,
            "Example".into(),
            "fabric-test".into(),
            None,
            move |_| async move {
                install_state.control.cancel(&install_task);
                install_state.control.checkpoint().await?;
                panic!("cancelled resource install must stop")
            },
        ));
        let error = result.err().unwrap();
        assert_eq!(error.code, "resource.installAfterCreate");
        assert_eq!(error.params["causeCode"], "download.cancelled");
        let instances = state.snapshot().unwrap().instances;
        assert_eq!(instances.len(), 1);
        assert_eq!(error.params["instanceId"], instances[0].id);
        assert_eq!(error.params["instanceName"], "Example");
        assert_eq!(error.params["versionId"], "Example");
        assert!(Path::new(&instances[0].game_directory).is_dir());
        finish_resource_task(&state, &task, Some(&error));
        assert_eq!(state.control.list().len(), 1);
        assert_eq!(state.control.list()[0].status, "cancelled");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn resource_failure_keeps_created_instance_and_retry_identity() {
        let (root, state) = resource_fixture();
        let task = state.control.begin("resource", "project", "创建并安装").unwrap();
        let result = tauri::async_runtime::block_on(create_resource_instance_then_install(
            &state,
            &task,
            "Example".into(),
            "fabric-test".into(),
            None,
            |_| async { Err(expected("磁盘写入失败")) },
        ));
        let error = result.err().unwrap();
        assert_eq!(error.code, "resource.installAfterCreate");
        assert_eq!(error.detail.as_deref(), Some("磁盘写入失败"));
        assert_eq!(state.snapshot().unwrap().instances.len(), 1);
        assert_eq!(
            error.params["instanceId"],
            state.snapshot().unwrap().instances[0].id
        );
        finish_resource_task(&state, &task, Some(&error));
        assert_eq!(state.control.list()[0].status, "failed");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn creating_a_resource_instance_does_not_complete_the_task_during_preparation() {
        let (root, state) = resource_fixture();
        let task = state.control.begin("resource", "project", "Fixture").unwrap();
        let progress = ResourceProgress::new(None, "fabric-test");
        progress.stage(&state, "resource-loader", "Prepare");
        progress.emit(&state, "download", 4, 10, 80, 200, "Game");
        progress.emit(&state, "complete", 10, 10, 200, 200, "Game finished");
        let job = task_row(&state, &task);
        assert_eq!(job.stage, "resource-loader");
        assert_eq!((job.completed, job.total, job.bytes_completed, job.bytes_total), (4, 10, 80, 200));
        progress.stage(&state, "resource-create", "Create");
        let job = task_row(&state, &task);
        assert_eq!((job.stage.as_str(), job.total, job.bytes_total), ("resource-create", 0, 0));
        progress.begin_plan(&state, [(10, true), (20, false)].into_iter()).unwrap();
        for bytes in [12, 4] {
            progress.emit(&state, "resource-download", 0, 1, bytes, 20, "Transfer");
            let row = task_row(&state, &task);
            assert_eq!(row.bytes_completed, 22);
            assert_eq!(row.remaining_bytes, Some(20 - bytes));
        }
        progress.emit(&state, "resource-download", 1, 1, 20, 20, "Verified");
        progress.stage(&state, "resource-commit", "Commit");
        assert_eq!(task_row(&state, &task).bytes_completed, 30);
        finish_resource_task(&state, &task, None);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn resource_progress_records_stages_and_bytes_in_the_same_task() {
        let (root, state) = resource_fixture();
        let task = state.control.begin("resource", "project", "创建并安装").unwrap();
        let progress = ResourceProgress::new(None, "fabric-test");
        progress.stage(&state, "resource-loader", "安装加载器");
        progress.emit(
            &state,
            "resource-download",
            0,
            1,
            12,
            24,
            "下载 example.jar",
        );
        let job = &state.control.list()[0];
        assert_eq!(job.id, task);
        assert_eq!(job.kind, "resource");
        assert_eq!(job.stage, "resource-download");
        assert_eq!((job.bytes_completed, job.bytes_total), (12, 24));
        progress.emit(&state, "complete", 1, 1, 24, 24, "资源安装完成");
        finish_resource_task(&state, &task, None);
        assert_eq!(state.control.list().len(), 1);
        assert_eq!(state.control.list()[0].status, "completed");
        drop(state);
        cleanup_fixture(root);
    }

    fn version_only_fixture() -> (PathBuf, Arc<LauncherState>) {
        let (root, state) = resource_fixture();
        state
            .update(|data| {
                data.instances.push(Instance {
                    id: "shared-fabric".into(),
                    name: "Shared Fabric".into(),
                    version_id: "fabric-test".into(),
                    game_directory: root.to_string_lossy().into_owned(),
                    game_folder: root.to_string_lossy().into_owned(),
                    kind: "version".into(),
                    isolated: false,
                    ..Default::default()
                });
                Ok(())
            })
            .unwrap();
        (root, state)
    }

    #[test]
    fn version_only_resource_writes_and_recovery_refuse_a_pending_restore() {
        let (root, state) = version_only_fixture();
        let folder = root.join("instance-backups/shared-fabric");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("restore-in-progress.json"), b"interrupted").unwrap();
        let id = u2_pending_resource_transaction(&root.join("mods"));
        let write = require_resource_stopped(&state, "fabric-test", None);
        let recover = recover_resource_update_inner(
            &state, "fabric-test", None, ResourceKind::Mod, &id, &[],
        );
        drop(state);
        cleanup_fixture(root);
        assert_eq!(write.unwrap_err().code, "instance.restorePending");
        assert_eq!(recover.err().unwrap().code, "instance.restorePending");
    }

    #[test]
    fn m5_a_version_only_resource_target_uses_the_stored_isolation() {
        let (root, state) = version_only_fixture();
        let data = state.snapshot().unwrap();
        let directory =
            resource_directory(&data, "fabric-test", None, ResourceKind::Mod).unwrap();
        assert_eq!(
            directory,
            root.join("mods"),
            "a version-only request must use the shared instance, not the global flag"
        );
        require_target_stopped(&state, "fabric-test", None).unwrap();
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn m5_planner_targets_only_visible_instances_of_the_active_folder() {
        let holder = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/resource-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let active = holder.path().join("active");
        let other = holder.path().join("other");
        for (root, base) in [(&active, "1.21.1"), (&other, "1.20.1")] {
            for (id, metadata) in [
                (
                    "fabric-test",
                    serde_json::json!({"id":"fabric-test","inheritsFrom":base,"mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient"}),
                ),
                (base, serde_json::json!({"id": base, "mainClass": "net.minecraft.client.main.Main"})),
            ] {
                let directory = root.join("versions").join(id);
                fs::create_dir_all(&directory).unwrap();
                fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
                fs::write(directory.join(format!("{id}.jar")), b"jar").unwrap();
            }
        }
        let mut config = crate::models::Config {
            game_directory: active.to_string_lossy().into_owned(),
            game_folders: vec![
                crate::models::GameFolder { path: active.to_string_lossy().into_owned(), label: "A".into(), active: true, ..Default::default() },
                crate::models::GameFolder { path: other.to_string_lossy().into_owned(), label: "B".into(), active: false, ..Default::default() },
            ],
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = LauncherState::test_fixture(
            holder.path().join("data"),
            Persisted {
                config,
                instances: vec![
                    Instance {
                        id: "visible".into(), name: "Visible".into(), version_id: "fabric-test".into(),
                        game_directory: active.join("versions/fabric-test").to_string_lossy().into_owned(),
                        game_folder: active.to_string_lossy().into_owned(), kind: "version".into(),
                        isolated: true, ..Default::default()
                    },
                    Instance {
                        id: "hidden".into(), name: "Hidden".into(), version_id: "fabric-test".into(),
                        game_directory: active.join("mods-hidden").to_string_lossy().into_owned(),
                        game_folder: active.to_string_lossy().into_owned(), kind: "version".into(),
                        hidden: true, isolated: true, ..Default::default()
                    },
                    Instance {
                        id: "missing".into(), name: "Missing".into(), version_id: "fabric-test".into(),
                        game_directory: active.join("mods-missing").to_string_lossy().into_owned(),
                        game_folder: active.to_string_lossy().into_owned(), kind: "version".into(),
                        folder_missing_since: Some("2026-01-01T00:00:00Z".into()), ..Default::default()
                    },
                    Instance {
                        id: "other-folder".into(), name: "Other".into(), version_id: "fabric-test".into(),
                        game_directory: other.join("versions/fabric-test").to_string_lossy().into_owned(),
                        game_folder: other.to_string_lossy().into_owned(), kind: "version".into(),
                        isolated: true, ..Default::default()
                    },
                ],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        let candidates = target_candidates(&state).unwrap();
        let instances: Vec<_> = candidates
            .iter()
            .filter(|candidate| candidate.kind == "instance")
            .map(|candidate| candidate.instance_id.clone().unwrap())
            .collect();
        assert_eq!(instances, vec!["visible"]);
        let visible = candidates
            .iter()
            .find(|candidate| candidate.instance_id.as_deref() == Some("visible"))
            .unwrap();
        assert_eq!(visible.game_version.as_deref(), Some("1.21.1"));
        assert_eq!(visible.loader.as_deref(), Some("fabric"));
        drop(state);
    }

    #[test]
    fn planner_candidates_resolve_inherited_metadata_and_version_directories() {
        let (root, state) = resource_fixture();
        let instance =
            crate::commands::create_instance_inner(&state, "Imported".into(), "fabric-test".into())
                .unwrap();
        state
            .update(|data| {
                data.instances[0].loader.clear();
                Ok(())
            })
            .unwrap();
        let context = resource_context(&state, &instance.version_id, Some(&instance.id)).unwrap();
        assert_eq!(context.game_version, "1.21.1");
        assert_eq!(context.loader.as_deref(), Some("fabric"));
        let candidates = target_candidates(&state).unwrap();
        let candidate = candidates
            .iter()
            .find(|candidate| candidate.instance_id.as_deref() == Some(&instance.id))
            .unwrap();
        assert_eq!(candidate.game_version.as_deref(), Some("1.21.1"));
        assert_eq!(candidate.loader.as_deref(), Some("fabric"));
        assert!(
            candidates
                .iter()
                .any(|candidate| candidate.kind == "version" && candidate.version_id == "fabric-test"),
            "a pre-existing loader parent stays a visible instance"
        );
        assert!(candidates
            .iter()
            .any(|candidate| candidate.kind == "version" && candidate.version_id == "1.21.1"));
        let error = resource_target(&state, "not-installed", None, ResourceKind::ResourcePack)
            .err()
            .unwrap();
        assert_eq!(error.code, "resource.versionMissing");
        assert_eq!(error.params["versionId"], "not-installed");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn planner_keeps_each_instance_but_omits_its_shared_version_directory() {
        let (root, state) = resource_fixture();
        for name in ["First", "Second"] {
            crate::commands::create_instance_inner(&state, name.into(), "fabric-test".into())
                .unwrap();
        }
        let candidates = target_candidates(&state).unwrap();
        assert_eq!(candidates.len(), 4);
        assert_eq!(
            candidates
                .iter()
                .filter(|row| row.kind == "instance")
                .count(),
            2
        );
        let mut versions: Vec<_> = candidates
            .iter()
            .filter(|row| row.kind == "version")
            .map(|row| row.version_id.as_str())
            .collect();
        versions.sort();
        assert_eq!(versions, ["1.21.1", "fabric-test"]);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn resolve_targets_keeps_compatible_rows_when_the_manifest_fetch_fails() {
        let (root, state) = resource_fixture();
        let instance = crate::commands::create_instance_inner(
            &state,
            "Existing Fabric".into(),
            "fabric-test".into(),
        )
        .unwrap();
        let project: Project = serde_json::from_value(serde_json::json!({
            "id": "fixture-project", "title": "Fixture", "project_type": "mod"
        }))
        .unwrap();
        let versions: Vec<Version> = serde_json::from_value(serde_json::json!([{
            "id": "fixture-version", "project_id": "fixture-project", "game_versions": ["1.21.1"],
            "loaders": ["fabric"], "version_type": "release", "files": []
        }]))
        .unwrap();
        for manifest in [
            Err("offline fixture".to_string()),
            Ok(serde_json::json!({"versions": "invalid fixture"})),
        ] {
            let plan = tauri::async_runtime::block_on(resolve_resource_targets_inner(
                &state,
                &project,
                &versions,
                ResourceKind::Mod,
                std::future::ready(manifest),
            ))
            .expect("missing official metadata must not block an already compatible target");
            assert!(plan.suggestion.is_none());
            assert!(plan.unsupported_reason.is_none());
            assert_eq!(
                plan.targets
                    .iter()
                    .filter(|row| row.compatible)
                    .map(|row| (
                        row.instance_id.as_deref(),
                        row.resource_version_id.as_deref()
                    ))
                    .collect::<Vec<_>>(),
                [
                    (Some(instance.id.as_str()), Some("fixture-version")),
                    (None, Some("fixture-version")),
                ]
            );
            assert_eq!(
                serde_json::to_value(plan).unwrap()["manifestUnavailable"],
                true
            );
        }
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn resolve_targets_explains_a_missing_manifest_without_compatible_rows() {
        let (root, state) = resource_fixture();
        let project: Project = serde_json::from_value(serde_json::json!({
            "id": "fixture-project", "title": "Fixture", "project_type": "mod"
        }))
        .unwrap();
        let versions: Vec<Version> = serde_json::from_value(serde_json::json!([{
            "id": "snapshot-version", "game_versions": ["26.1-snapshot-1"],
            "loaders": ["fabric"], "version_type": "release", "files": []
        }]))
        .unwrap();
        let plan = tauri::async_runtime::block_on(resolve_resource_targets_inner(
            &state,
            &project,
            &versions,
            ResourceKind::Mod,
            std::future::ready(Err("offline fixture".into())),
        ))
        .unwrap();
        assert!(plan.targets.iter().all(|row| !row.compatible));
        assert!(plan.suggestion.is_none());
        assert_eq!(
            plan.unsupported_reason.as_deref(),
            Some("manifestUnavailable")
        );
        assert_eq!(
            serde_json::to_value(plan).unwrap()["manifestUnavailable"],
            true
        );
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn explicit_recovery_refuses_a_running_version_directory_without_moving_files() {
        let (root, state) = resource_fixture();
        let data = state.snapshot().unwrap();
        let game_directory =
            crate::minecraft::game_directory(&data.config, "fabric-test", None).unwrap();
        let directory = resource_directory(&data, "fabric-test", None, ResourceKind::Mod).unwrap();
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("mod.jar"), b"original").unwrap();
        let before = crate::instances::collect_files(&directory).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let transaction = game_directory
            .join(".launcher-resource-history")
            .join("mods")
            .join(&id);
        fs::create_dir_all(&transaction).unwrap();
        fs::rename(&directory, transaction.join("before")).unwrap();
        fs::create_dir_all(transaction.join("next")).unwrap();
        fs::write(transaction.join("next/mod.jar"), b"new").unwrap();
        let after = crate::instances::collect_files(&transaction.join("next")).unwrap();
        fs::write(
            transaction.join("journal.json"),
            serde_json::to_vec(&serde_json::json!({
                "id": id, "name": "Recovery fixture", "createdAt": "2026-11-16T00:00:00Z",
                "directory": directory, "projects": [], "status": "committing",
                "beforeExists": true, "before": before, "after": after,
            }))
            .unwrap(),
        )
        .unwrap();
        let games = [crate::processes::RunningGame {
            game_id: "fixture-game".into(),
            pid: 7,
            version_id: "another-view".into(),
            instance_id: None,
            game_directory: game_directory.to_string_lossy().into_owned(),
            started_at: "now".into(),
            patched_lwjgl: None,
            library_root: String::new(),
        }];
        let error = recover_resource_update_inner(
            &state,
            "fabric-test",
            None,
            ResourceKind::Mod,
            &id,
            &games,
        )
        .err()
        .unwrap();
        assert_eq!(error.code, "resource.recoveryRunning");
        assert!(!directory.exists());
        assert_eq!(
            fs::read(transaction.join("before/mod.jar")).unwrap(),
            b"original"
        );
        assert_eq!(fs::read(transaction.join("next/mod.jar")).unwrap(), b"new");

        let result =
            recover_resource_update_inner(&state, "fabric-test", None, ResourceKind::Mod, &id, &[])
                .unwrap();
        assert_eq!(result.status, "recovered");
        assert_eq!(fs::read(directory.join("mod.jar")).unwrap(), b"original");
        assert_eq!(fs::read(transaction.join("next/mod.jar")).unwrap(), b"new");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn running_version_directory_protects_shared_game_files() {
        let (root, state) = resource_fixture();
        let mut data = state.snapshot().unwrap();
        data.config.version_isolation = true;
        let directory =
            crate::minecraft::game_directory(&data.config, "fabric-test", None).unwrap();
        let games = vec![crate::processes::RunningGame {
            game_id: "fixture-game".into(),
            pid: 7,
            version_id: "fabric-test".into(),
            instance_id: None,
            game_directory: directory.to_string_lossy().into_owned(),
            started_at: "now".into(),
            patched_lwjgl: None,
            library_root: String::new(),
        }];
        assert!(target_running(&data, "fabric-test", None, &games));
        assert!(!target_running(&data, "1.21.1", None, &games));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn dependency_preflight_rejects_unverifiable_required_dependency_before_creation() {
        let (root, state) = resource_fixture();
        let version: Version = serde_json::from_value(serde_json::json!({
            "id":"example-version", "project_id":"example", "game_versions":["1.21.1"], "loaders":["fabric"],
            "dependencies":[{"dependency_type":"required"}],
            "files":[{"filename":"example.jar","url":"https://cdn.modrinth.com/example.jar","primary":true,"size":3,"hashes":{"sha512":"a".repeat(128)}}]
        })).unwrap();
        let error = tauri::async_runtime::block_on(resource_transactions::preflight(
            &state,
            state.client().unwrap(),
            version,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
        ))
        .unwrap_err();
        assert!(error.contains("必需前置没有可核验"));
        assert!(state.snapshot().unwrap().instances.is_empty());
        assert!(!root.join("instances").exists());
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn project_details_without_target_or_with_vanilla_keep_browsable_versions() {
        for context in [
            None,
            Some(ResourceContext {
                game_version: "1.21.1".into(),
                loader: None,
            }),
        ] {
            let project: Project = serde_json::from_value(serde_json::json!({
                "id":"example", "title":"Example", "project_type":"mod", "versions":["version-id-not-game"]
            })).unwrap();
            let versions: Vec<Version> = serde_json::from_value(serde_json::json!([{
                "id":"version-id-not-game", "project_id":"example", "game_versions":["1.21.1"], "loaders":["fabric"], "files":[]
            }])).unwrap();
            let details = modrinth_details(project, versions, context.as_ref());
            assert_eq!(details.versions.len(), 1);
            assert!(!details.versions[0].compatible);
            assert_eq!(details.project.versions, ["1.21.1"]);
        }
    }

    #[test]
    fn vanilla_mod_target_returns_structured_loader_required() {
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests");
        let root = parent.join(uuid::Uuid::new_v4().to_string());
        let version = root.join("versions/1.21.1");
        fs::create_dir_all(&version).unwrap();
        fs::write(version.join("1.21.1.json"), r#"{"id":"1.21.1"}"#).unwrap();
        let state = LauncherState::test_fixture(
            root.clone(),
            Persisted {
                config: crate::models::Config {
                    game_directory: root.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        let error = resource_target(&state, "1.21.1", None, ResourceKind::Mod)
            .err()
            .unwrap();
        let value = serde_json::to_value(error).unwrap();
        assert_eq!(value["code"], "resource.loaderRequired");
        assert_eq!(value["params"]["versionId"], "1.21.1");
        assert!(root.starts_with(parent));
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interrupted_modrinth_downloads_retry_with_a_clean_temporary_file() {
        run_interrupted_download_case(None);
    }

    #[test]
    fn m04_cancelling_stalled_modrinth_headers_releases_the_owned_part() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let address = listener.local_addr().unwrap();
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/resource-tests")
                .join(uuid::Uuid::new_v4().to_string());
            let directory = root.join("mods");
            let state = LauncherState::test_fixture(
                root.join("data"),
                Persisted::default(),
                crate::storage::test_client(),
            );
            let client = reqwest::Client::builder().no_proxy()
                .resolve("cdn.modrinth.com", address)
                .timeout(Duration::from_secs(3)).build().unwrap();
            let file = ResourceFile {
                filename: "fixture.jar".into(),
                url: format!("http://cdn.modrinth.com:{}/fixture.jar", address.port()),
                primary: true,
                size: 3,
                hashes: FileHashes { sha512: format!("{:x}", Sha512::digest(b"abc")) },
            };
            let (seen, requested) = tokio::sync::oneshot::channel();
            let (release, released) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                configure_download_fixture_stream(&stream).unwrap();
                assert!(read_download_fixture_request(&mut stream).unwrap().starts_with(b"GET /fixture.jar"));
                seen.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(5)).unwrap();
            });
            let task = state.control.begin("resource", "example", "Fixture").unwrap();
            let mut download = Box::pin(download_verified_progress(
                &state, &file, &directory, None, ResourceKind::Mod, client, None,
            ));
            let cancel = async {
                tokio::time::timeout(Duration::from_secs(2), requested).await.unwrap().unwrap();
                state.control.cancel(&task);
            };
            use futures_util::future::{select, Either};
            match select(download.as_mut(), Box::pin(cancel)).await {
                Either::Left((result, _)) => panic!("transfer completed before cancellation: {result:?}"),
                Either::Right(((), _)) => {}
            };
            let result = tokio::time::timeout(Duration::from_millis(500), &mut download).await;
            let timed_out = result.is_err();
            let promptly_cancelled = result.is_ok_and(|result| result.is_err_and(|error| error.contains("任务已取消")));
            let part_left = fs::read_dir(&directory).unwrap().flatten().any(|entry| {
                entry.path().extension().is_some_and(|extension| extension == "part")
            });
            release.send(()).unwrap();
            server.join().unwrap();
            if timed_out {
                let _ = download.as_mut().await;
            }
            let installed = directory.join(&file.filename).exists();
            eprintln!("M04_MODRINTH promptly_cancelled={promptly_cancelled} part_left={part_left} installed={installed}");
            drop(download);
            drop(state);
            fs::remove_dir_all(root).unwrap();
            assert!(promptly_cancelled);
            assert!(!part_left && !installed);
        });
    }

    #[test]
    fn interrupted_modrinth_downloads_have_independent_parallel_fixtures() {
        let barrier = Arc::new(std::sync::Barrier::new(3));
        let workers: Vec<_> = (0..3)
            .map(|_| {
                let barrier = barrier.clone();
                std::thread::spawn(move || run_interrupted_download_case(Some(barrier)))
            })
            .collect();
        let results: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert_eq!(
            results
                .iter()
                .map(|result| result.0)
                .collect::<HashSet<_>>()
                .len(),
            3
        );
        assert_eq!(
            results
                .iter()
                .map(|result| &result.1)
                .collect::<HashSet<_>>()
                .len(),
            3
        );
    }

    fn run_interrupted_download_case(start: Option<Arc<std::sync::Barrier>>) -> (u16, PathBuf) {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests");
        let root = parent.join(uuid::Uuid::new_v4().to_string());
        let directory = root.join("mods");
        let state = Arc::new(LauncherState::test_fixture(
            root.join("data"),
            Persisted::default(),
            crate::storage::test_client(),
        ));
        let client = reqwest::Client::builder()
            .no_proxy()
            .resolve("cdn.modrinth.com", address)
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let file = ResourceFile {
            filename: "retry.jar".into(),
            url: format!("http://cdn.modrinth.com:{}/retry.jar", address.port()),
            primary: true,
            size: 6,
            hashes: FileHashes {
                sha512: format!("{:x}", Sha512::digest(b"abcdef")),
            },
        };
        let task = state.control.begin("resource", "example", "下载资源").unwrap();
        let progress = ResourceProgress::new(None, "1.21.1");
        if let Some(barrier) = start {
            barrier.wait();
        }
        // Start the unchanged serving deadline after state/client construction;
        // preparing independent clients under Cargo load is not HTTP work.
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            let mut served = 0;
            while served < 3 {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        configure_download_fixture_stream(&stream).unwrap();
                        let request = match read_download_fixture_request(&mut stream) {
                            Ok(request) => request,
                            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                                continue
                            }
                            Err(error) => panic!("local request headers failed: {error}"),
                        };
                        assert!(request.starts_with(b"GET /retry.jar HTTP/1.1\r\n"));
                        let response = if served < 2 {
                            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nab"
                        } else {
                            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nabcdef"
                        };
                        std::io::Write::write_all(&mut stream, response.as_bytes()).unwrap();
                        served += 1;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "download retry timed out after {served} complete requests"
                        );
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("local download fixture failed: {error}"),
                }
            }
            served
        });
        let downloaded = tauri::async_runtime::block_on(download_verified_progress(
            &state,
            &file,
            &directory,
            None,
            ResourceKind::Mod,
            client,
            Some(&progress),
        ))
        .unwrap();
        assert_eq!(server.join().unwrap(), 3);
        assert_eq!(fs::read(downloaded).unwrap(), b"abcdef");
        let job = &state.control.list()[0];
        assert_eq!(job.id, task);
        assert_eq!(job.stage, "resource-download");
        assert_eq!((job.bytes_completed, job.bytes_total), (6, 6));
        assert_eq!(crate::parts::file_count(&directory), 1);
        drop(state);
        cleanup_fixture(root.clone());
        (address.port(), root)
    }

    fn configure_download_fixture_stream(stream: &std::net::TcpStream) -> std::io::Result<()> {
        // Winsock inherits the listener's nonblocking mode. A read timeout
        // alone does not restore the blocking HTTP-header reads used here.
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))
    }

    #[test]
    fn download_fixture_accepted_stream_waits_for_delayed_headers() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut accepted, _) = listener.accept().unwrap();
        configure_download_fixture_stream(&accepted).unwrap();
        let (release, start) = std::sync::mpsc::channel();
        let writer = std::thread::spawn(move || {
            start.recv_timeout(Duration::from_secs(3)).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            std::io::Write::write_all(
                &mut client,
                b"GET /retry.jar HTTP/1.1\r\nHost: cdn.modrinth.com\r\n\r\n",
            )
            .unwrap();
        });
        let begin = std::time::Instant::now();
        release.send(()).unwrap();
        let request = read_download_fixture_request(&mut accepted);
        let elapsed = begin.elapsed();
        writer.join().unwrap();
        assert_eq!(
            request.expect("an accepted stream must wait for a request within its read timeout"),
            b"GET /retry.jar HTTP/1.1\r\nHost: cdn.modrinth.com\r\n\r\n"
        );
        assert!(elapsed >= Duration::from_millis(100));
    }

    fn read_download_fixture_request(reader: &mut impl std::io::Read) -> std::io::Result<Vec<u8>> {
        let mut request = Vec::new();
        let mut bytes = [0; 2048];
        loop {
            let count = reader.read(&mut bytes)?;
            if count == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "incomplete HTTP request",
                ));
            }
            if request.len() + count > 8192 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "fixture request headers too large",
                ));
            }
            request.extend_from_slice(&bytes[..count]);
            if request.windows(4).any(|part| part == b"\r\n\r\n") {
                return Ok(request);
            }
        }
    }

    #[test]
    fn download_fixture_request_waits_for_fragmented_http_headers() {
        let mut request = std::io::Cursor::new(b"GET /retry.jar HTTP/1.1\r\n".as_slice()).chain(
            std::io::Cursor::new(b"Host: cdn.modrinth.com\r\n\r\n".as_slice()),
        );
        assert_eq!(
            read_download_fixture_request(&mut request).unwrap(),
            b"GET /retry.jar HTTP/1.1\r\nHost: cdn.modrinth.com\r\n\r\n"
        );
    }

    #[test]
    fn download_fixture_request_rejects_eof_before_the_header_terminator() {
        let mut request =
            std::io::Cursor::new(b"GET /retry.jar HTTP/1.1\r\nHost: partial".as_slice());
        assert_eq!(
            read_download_fixture_request(&mut request)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn resource_types_and_download_hosts_reject_unsafe_targets() {
        assert!(ResourceKind::parse("modpack").is_err());
        for url in [
            "http://cdn.modrinth.com/file.jar",
            "https://cdn.modrinth.com.evil.example/file.jar",
            "https://cdn.modrinth.com:444/file.jar",
            "https://user@cdn.modrinth.com/file.jar",
            "file:///C:/example.jar",
        ] {
            assert!(cdn_url(url).is_err(), "{url}");
        }
        assert!(cdn_url("https://cdn.modrinth.com/data/test/versions/test/file.jar").is_ok());
        for value in ["../escape", "project/id", "foo?query=1", "foo%2fbar"] {
            assert!(identifier(value).is_err());
        }
    }

    #[test]
    fn neoforge_metadata_and_maven_coordinates_are_not_misidentified() {
        assert_eq!(
            detect_loader(&serde_json::json!({
                "libraries": [{"name": "net.neoforged:forge:1.20.1-47.1.106:client"}],
                "launcherMetadata": {"loader": "neoforge"}
            })),
            Some("neoforge")
        );
        assert_eq!(
            detect_loader(&serde_json::json!({
                "libraries": [{"name": "net.neoforged.fancymodloader:loader:4.0.45"}]
            })),
            Some("neoforge")
        );
        assert_eq!(
            detect_loader(&serde_json::json!({
                "libraries": [{"name": "net.minecraftforge:fmlcore:1.20.1-47.4.28"}]
            })),
            Some("forge")
        );
    }

    #[test]
    fn optifine_edition_comes_from_the_coordinate() {
        let profile = serde_json::json!({"libraries": [{"name": "optifine:OptiFine:1.12.2_HD_U_G5"}]});
        assert_eq!(loader_version(&profile, "optifine"), Some("HD_U_G5"));
    }

    #[test]
    fn inherited_fabric_versions_resolve_the_vanilla_target_and_reject_cycles() {
        let test_parent = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("resource-tests");
        let root = test_parent.join(format!("launcher-resource-test-{}", uuid::Uuid::new_v4()));
        for (id, json) in [
            (
                "fabric-test",
                serde_json::json!({"inheritsFrom":"1.21.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.16.0"}]}),
            ),
            (
                "1.21.1",
                serde_json::json!({"id":"1.21.1","mainClass":"net.minecraft.client.main.Main"}),
            ),
        ] {
            let dir = root.join("versions").join(id);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(format!("{id}.json")), json.to_string()).unwrap();
        }
        assert_eq!(
            version_context(&root, "fabric-test").unwrap(),
            ("1.21.1".into(), Some("fabric".into()))
        );
        fs::write(
            root.join("versions/1.21.1/1.21.1.json"),
            r#"{"inheritsFrom":"fabric-test"}"#,
        )
        .unwrap();
        assert!(version_context(&root, "fabric-test")
            .unwrap_err()
            .contains("循环"));
        // The unique absolute test directory is verified before recursive cleanup.
        assert!(
            root.is_absolute()
                && root.starts_with(&test_parent)
                && root
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("launcher-resource-test-")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resource_context_uses_verified_vanilla_metadata_when_an_official_folder_was_replaced() {
        use sha1::Digest as _;
        let holder = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/resource-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let game = holder.path().join("game");
        let data = holder.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let official = serde_json::to_vec(&serde_json::json!({
            "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main", "libraries": []
        })).unwrap();
        let manifest = serde_json::json!({
            "latest": {"release": "1.21.1", "snapshot": "1.21.1"},
            "versions": [{
                "id": "1.21.1", "type": "release",
                "url": "https://piston-meta.mojang.com/v1/packages/1.21.1.json",
                "sha1": format!("{:x}", sha1::Sha1::digest(&official)),
            }]
        });
        fs::write(data.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
        let verified = data.join("verified-profiles/versions/1.21.1/1.21.1.json");
        fs::create_dir_all(verified.parent().unwrap()).unwrap();
        fs::write(&verified, &official).unwrap();
        let version = game.join("versions/1.21.1");
        fs::create_dir_all(&version).unwrap();
        fs::write(version.join("1.21.1.json"), serde_json::json!({
            "id": "1.21.1", "type": "custom", "clientVersion": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "libraries": [{"name": "net.fabricmc:fabric-loader:0.16.9"}],
            "arguments": {"game": ["--username", "${auth_player_name}"]}
        }).to_string()).unwrap();
        let state = LauncherState::test_fixture(
            data,
            Persisted {
                config: crate::models::Config {
                    game_directory: game.to_string_lossy().into_owned(),
                    ..crate::models::Config::default()
                },
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        let context = resource_context(&state, "1.21.1", None).unwrap();
        assert_eq!(context.game_version, "1.21.1");
        assert_eq!(context.loader, None);
    }

    #[test]
    fn modrinth_details_preserve_real_fields_and_unknown_dependency_types() {
        let details = modrinth_details(
            Project {
                id: "sodium".into(),
                title: "Sodium".into(),
                project_type: "mod".into(),
                slug: Some("sodium".into()),
                description: Some("Rendering".into()),
                icon_url: Some("icon.png".into()),
                downloads: Some(100),
                author: Some("Author".into()),
                external_url: None,
            },
            vec![Version {
                id: "v1".into(),
                version_type: "release".into(),
                name: "1.0".into(),
                version_number: "1.0".into(),
                project_id: "sodium".into(),
                date_published: "2026-01-01".into(),
                game_versions: vec!["1.21.1".into()],
                loaders: vec!["fabric".into()],
                dependencies: vec![
                    Dependency {
                        dependency_type: "required".into(),
                        project_id: Some("dep".into()),
                        version_id: None,
                        file_name: Some("dep.jar".into()),
                    },
                    Dependency {
                        dependency_type: "other".into(),
                        project_id: Some("unknown-dep".into()),
                        version_id: None,
                        file_name: None,
                    },
                ],
                environment: String::new(),
                files: vec![],
            }],
            Some(&ResourceContext {
                game_version: "1.21.1".into(),
                loader: Some("fabric".into()),
            }),
        );
        assert_eq!(details.project.downloads, 100);
        assert_eq!(details.project.versions, ["1.21.1"]);
        assert!(details.versions.iter().all(|version| version.compatible));
        assert_eq!(details.dependencies[0].kind, "required");
        assert_eq!(details.dependencies[1].kind, "unknown");
    }

    // ---- C7: one request path, test endpoints and resource retry -------------

    use crate::parts::range_server::{RangeServer, Scripted};

    /// Points this thread's Modrinth and CurseForge clients at loopback servers,
    /// with no proxy (a system proxy on the test machine cannot reach them).
    struct Endpoints;

    impl Endpoints {
        fn set(state: &LauncherState, api: &RangeServer, cdn: &RangeServer) -> Self {
            state.update(|persisted| {
                persisted.config.proxy_mode = "none".into();
                Ok(())
            }).unwrap();
            TEST_ENDPOINTS.with(|endpoints| {
                *endpoints.borrow_mut() = Some(TestEndpoints {
                    modrinth_api: format!("http://{}", api.address),
                    curseforge_api: format!("http://{}", api.address),
                    cdn: cdn.address.parse().unwrap(),
                    prepared_version: None,
                })
            });
            Endpoints
        }

        /// Stands in for the Minecraft and loader install of a create request.
        fn preparing(self, version_id: &str) -> Self {
            TEST_ENDPOINTS.with(|endpoints| {
                if let Some(endpoints) = endpoints.borrow_mut().as_mut() {
                    endpoints.prepared_version = Some(version_id.into());
                }
            });
            self
        }
    }

    impl Drop for Endpoints {
        fn drop(&mut self) {
            TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
        }
    }

    fn port(server: &RangeServer) -> &str {
        server.address.rsplit(':').next().unwrap()
    }

    fn json(value: serde_json::Value) -> Scripted {
        Scripted::ok(value.to_string().as_bytes(), "\"j\"")
    }

    fn modrinth_project() -> Scripted {
        json(serde_json::json!({"id": "fixture-project", "title": "Fixture", "project_type": "mod"}))
    }

    fn modrinth_version(id: &str, day: u32, cdn: &RangeServer, bytes: &[u8]) -> serde_json::Value {
        serde_json::json!({
            "id": id, "project_id": "fixture-project", "game_versions": ["1.21.1"], "loaders": ["fabric"],
            "version_type": "release", "date_published": format!("2026-01-{day:02}T00:00:00Z"),
            "files": [{"filename": format!("{id}.jar"), "url": format!("http://cdn.modrinth.com:{}/data/{id}.jar", port(cdn)),
                "primary": true, "size": bytes.len(), "hashes": {"sha512": format!("{:x}", sha2::Sha512::digest(bytes))}}],
            "dependencies": []
        })
    }

    #[test]
    fn automatic_updates_require_a_later_publication_instant() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("beta.jar"), b"beta").unwrap();
        let hash = format!("{:x}", Sha512::digest(b"beta"));
        let cdn = RangeServer::new(vec![]);
        let mut current = modrinth_version("beta", 12, &cdn, b"beta");
        current["version_type"] = "beta".into();
        let mut release = modrinth_version("release", 10, &cdn, b"release");
        let runtime = c8_runtime();
        let mut offers = Vec::new();
        for date in [
            "2026-01-10T00:00:00Z", "2026-01-12T02:00:00+02:00",
            "2026-01-12T01:00:00+02:00", "unknown", "2026-01-12T00:00:00.001Z",
        ] {
            release["date_published"] = date.into();
            let api = RangeServer::new(vec![
                json(serde_json::json!({ &hash: current })),
                json(serde_json::json!([current, release])),
            ]);
            let _endpoints = Endpoints::set(&state, &api, &cdn);
            let (rows, identified, _) = runtime.block_on(resource_transactions::updates(
                &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
            )).unwrap();
            assert!(identified.contains("beta.jar"));
            offers.push(rows.len());
        }
        drop(state);
        cleanup_fixture(root);
        assert_eq!(offers, [0, 0, 0, 0, 1]);
    }

    #[test]
    fn modrinth_identification_proxy_authentication_stops_the_update_check() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a.jar"), b"fixture").unwrap();
        let cdn = RangeServer::new(Vec::new());
        let mut errors = Vec::new();
        for tunnel in [false, true] {
            let api = RangeServer::new(vec![Scripted::status(407)]);
            let _endpoints = Endpoints::set(&state, &api, &cdn);
            if tunnel {
                TEST_ENDPOINTS.with(|endpoints| {
                    endpoints.borrow_mut().as_mut().unwrap().modrinth_api = "https://fixture.invalid".into();
                });
                state.update(|data| {
                    data.config.proxy_mode = "custom".into();
                    data.config.proxy_scheme = "http".into();
                    data.config.proxy_host = "127.0.0.1".into();
                    data.config.proxy_port = port(&api).parse().unwrap();
                    Ok(())
                }).unwrap();
            }
            let result = c8_runtime().block_on(resource_transactions::updates(
                &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
            ));
            assert_eq!(api.count(), 1, "tunnel={tunnel}");
            errors.push(result.err());
        }
        drop(state);
        cleanup_fixture(root);
        assert_eq!(errors, vec![Some("proxy.authentication".to_owned()); 2]);
    }

    #[test]
    fn modrinth_identification_and_get_share_server_deadlines_in_both_directions() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("local.jar"), b"local").unwrap();
        let cdn = RangeServer::new(Vec::new());
        let runtime = c8_runtime();
        for (get_first, status) in [(true, 429), (false, 503)] {
            let api = RangeServer::new(vec![
                Scripted::status(status).with_headers(vec![("Retry-After", "60".into())]),
                json(serde_json::json!({})),
            ]);
            let _endpoints = Endpoints::set(&state, &api, &cdn);
            let client = client(&state, false).unwrap();
            let get = || runtime.block_on(api_json::<serde_json::Value>(&client, "search", &[])).err();
            let identify = || runtime.block_on(resource_transactions::updates(
                &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
            )).unwrap().2;
            let (first, second) = if get_first { (get(), identify()) } else { (identify(), get()) };
            assert_eq!(api.count(), 1, "GET first = {get_first}");
            assert_eq!(first.as_deref(), Some(MODRINTH_RATE_LIMITED));
            assert_eq!(second.as_deref(), Some(MODRINTH_RATE_LIMITED));
        }
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn a_later_modrinth_batch_failure_preserves_earlier_matches() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"same known mod in both batches";
        for index in 0..101 {
            fs::write(directory.join(format!("copy-{index}.jar")), bytes).unwrap();
        }
        let cdn = RangeServer::new(vec![]);
        let version = modrinth_version("known", 1, &cdn, bytes);
        let api = RangeServer::new(vec![
            json(serde_json::json!({ format!("{:x}", Sha512::digest(bytes)): version })),
            Scripted::status(503),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (_, identified, error) = c8_runtime().block_on(resource_transactions::updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
        )).unwrap();
        assert_eq!(api.count(), 2, "{error:?}");
        assert!(error.as_deref().is_some_and(|error| error.contains("503")), "{error:?}");
        assert_eq!(identified.len(), 101, "all copies of an identified hash belong to Modrinth");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn a_modrinth_outage_still_leaves_its_unidentified_files_to_curseforge() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"curseforge only while modrinth is down".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let runtime = c8_runtime();

        // Identification itself fails: nothing is Modrinth's, so CurseForge checks every file.
        let api = RangeServer::new(vec![Scripted::status(503)]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, identified, modrinth_error) = runtime
            .block_on(resource_transactions::updates(&state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod))
            .expect("a Modrinth outage is not a failed check");
        assert!(rows.is_empty() && identified.is_empty());
        assert!(modrinth_error.as_deref().is_some_and(|error| error.contains("503")), "{modrinth_error:?}");
        drop(endpoints);

        let current = c8_fingerprint_of(curseforge_file(1300, "a.jar", 1, &cdn, bytes), bytes);
        let mut current_page = current.clone();
        current_page["releaseType"] = serde_json::json!(1);
        let mut newest = curseforge_file(1301, "a-new.jar", 2, &cdn, b"newer curseforge only file".as_slice());
        newest["releaseType"] = serde_json::json!(1);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            c8_project_list(),
            json(serde_json::json!({"data": [current_page, newest]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, _, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "mod", &identified,
            ))
            .unwrap();
        assert_eq!(rows.iter().map(|row| row.new_file_id).collect::<Vec<_>>(), [Some(1301)]);
        drop(endpoints);

        // A project's versions fail after identification: its file stays Modrinth's.
        let version = modrinth_version("identified-before-outage", 1, &cdn, bytes);
        let api = RangeServer::new(vec![
            json(serde_json::json!({ format!("{:x}", Sha512::digest(bytes)): version })),
            Scripted::status(500),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, identified, modrinth_error) = runtime
            .block_on(resource_transactions::updates(&state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod))
            .expect("a Modrinth outage is not a failed check");
        assert!(rows.is_empty());
        assert_eq!(identified, HashSet::from(["a.jar".to_owned()]));
        assert!(modrinth_error.as_deref().is_some_and(|error| error.contains("500")), "{modrinth_error:?}");
        drop(endpoints);

        // A cancel still ends the whole check.
        let api = RangeServer::new(vec![Scripted::status(503)]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.begin("resource-check", "fixture", "检查资源更新").unwrap();
        state.control.cancel(&task);
        let result = runtime.block_on(resource_transactions::updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod,
        ));
        assert_eq!(result.map(|_| ()).unwrap_err(), CANCELLED);
        state.control.finish(&task, Some(CANCELLED));
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn applying_an_update_rechecks_the_installed_publication_time() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("beta.jar"), b"beta").unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"older", "\"o\"")]);
        let local = json(serde_json::json!({
            format!("{:x}", Sha512::digest(b"beta")): modrinth_version("beta", 12, &cdn, b"beta")
        }));
        let api = RangeServer::new(vec![
            local.clone(), json(modrinth_version("release", 10, &cdn, b"older")), local,
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let result = c8_runtime().block_on(resource_transactions::update_one(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "beta.jar", "release",
        ));
        let retained = fs::read(directory.join("beta.jar"));
        drop(state);
        cleanup_fixture(root);
        let error = result.err().expect("an older release replaced the installed build");
        assert_eq!(expected(error).code, "resource.notNewer");
        assert_eq!(cdn.count(), 0);
        assert_eq!(retained.unwrap(), b"beta");
    }

    #[test]
    fn modrinth_refuses_unrelated_files_at_download_and_disabled_names() {
        for (enabled, occupied) in [(true, "new.jar"), (false, "new.jar"), (false, "new.jar.disabled")] {
            let (root, state) = resource_fixture();
            let directory = mods(&state);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join(occupied), b"manual").unwrap();
            let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
            let api = RangeServer::new(vec![json(serde_json::json!({}))]);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let selected = serde_json::from_value(modrinth_version("new", 2, &cdn, b"new")).unwrap();
            let result = c8_runtime().block_on(resource_transactions::install(
                &state, &directory, "1.21.1", Some("fabric"), "Fixture", selected,
                ResourceKind::Mod, enabled, None,
            ));
            let original = fs::read(directory.join(occupied));
            let committed = journals(&state);
            drop(endpoints);
            drop(state);
            cleanup_fixture(root);
            let error = result.err().expect("unrelated file was displaced");
            assert!(error.contains("已存在不同内容的同名文件"), "{error}");
            assert_eq!(original.unwrap(), b"manual");
            assert!(committed.is_empty());
        }
    }

    #[test]
    fn modrinth_disabled_update_reports_only_the_displaced_copy() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("enabled.jar"), b"active").unwrap();
        fs::write(directory.join("old.jar.disabled"), b"old").unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
        let mut local = serde_json::Map::new();
        for (name, bytes) in [("enabled", &b"active"[..]), ("old", &b"old"[..])] {
            local.insert(format!("{:x}", Sha512::digest(bytes)), modrinth_version(name, 1, &cdn, bytes));
        }
        let api = RangeServer::new(vec![json(Value::Object(local))]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let selected = serde_json::from_value(modrinth_version("new", 2, &cdn, b"new")).unwrap();
        let installed = c8_runtime().block_on(resource_transactions::install(
            &state, &directory, "1.21.1", Some("fabric"), "Fixture", selected,
            ResourceKind::Mod, false, None,
        )).unwrap();
        let enabled = fs::read(directory.join("enabled.jar"));
        let disabled = fs::read(directory.join("new.jar.disabled"));
        let replaced = !directory.join("old.jar.disabled").exists();
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
        assert_eq!(enabled.unwrap(), b"active");
        assert_eq!(disabled.unwrap(), b"new");
        assert!(replaced);
        let warning = installed.warning.unwrap();
        assert!(warning.contains("old.jar.disabled") && !warning.contains("enabled.jar"));
    }

    fn modrinth_request(pin: Option<&str>) -> ResourceRequest {
        ResourceRequest {
            source: ResourceSource::Modrinth,
            project_id: "fixture-project".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(), instance_id: None, file_id: None, resource_version_id: pin.map(str::to_owned),
            },
        }
    }

    fn mods(state: &LauncherState) -> PathBuf {
        resource_target(state, "fabric-test", None, ResourceKind::Mod).unwrap().directory
    }

    fn task_row(state: &LauncherState, id: &str) -> crate::downloads::DownloadJob {
        state.control.list().into_iter().find(|job| job.id == id).unwrap()
    }

    fn journals(state: &LauncherState) -> Vec<String> {
        let history = mods(state).parent().unwrap().join(".launcher-resource-history").join("mods");
        let mut found = Vec::new();
        for entry in fs::read_dir(history).into_iter().flatten().flatten() {
            if let Ok(text) = fs::read_to_string(entry.path().join("journal.json")) {
                found.push(text);
            }
        }
        found
    }

    fn run(state: &Arc<LauncherState>, task: &str, request: ResourceRequest) -> AppResult<ResourceOutcome> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_resource_request(state, None, task, request))
    }

    #[test]
    fn c6_2_the_reserved_modrinth_version_is_the_file_written() {
        let (root, state) = resource_fixture();
        let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
        let cdn = RangeServer::new(vec![Scripted::ok(older, "\"o\"")]);
        // The pinned version is fetched by id; the newer one is never asked for.
        let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, older))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = modrinth_request(Some("older"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "older.jar");
        assert_eq!(fs::read(mods(&state).join("older.jar")).unwrap(), older);
        assert!(!mods(&state).join("newer.jar").exists());
        assert_eq!(api.header(0, ":path").as_deref(), Some("/project/fixture-project"));
        assert_eq!(api.header(1, ":path").as_deref(), Some("/version/older"));
        assert_eq!((cdn.count(), cdn.header(0, ":path").as_deref()), (1, Some("/data/older.jar")));
        let journals = journals(&state);
        assert_eq!(journals.len(), 1);
        assert!(journals[0].contains("older.jar") && !journals[0].contains("newer"), "{}", journals[0]);
        assert_eq!(task_row(&state, &task).status, "completed");
        let _ = newer;
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c6_2_a_version_response_for_another_id_writes_nothing() {
        let (root, state) = resource_fixture();
        let bytes = b"newer mod".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"n\"")]);
        // Asked for "older", the service answers with "newer".
        let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("newer", 2, &cdn, bytes))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = modrinth_request(Some("older"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.detail.as_deref(), Some("Modrinth 版本与项目标识不一致"));
        assert_eq!(cdn.count(), 0);
        assert!(!mods(&state).exists(), "no resource file");
        assert!(journals(&state).is_empty(), "no transaction");
        assert_eq!(task_row(&state, &task).status, "failed");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn cancelling_modrinth_identification_stops_later_batches() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        for index in 0..201 {
            fs::write(directory.join(format!("{index}.jar")), index.to_string()).unwrap();
        }
        let cdn = RangeServer::new(Vec::new());
        let empty = json(serde_json::json!({}));
        let api = RangeServer::new(vec![
            modrinth_project(), json(modrinth_version("new", 2, &cdn, b"new")),
            empty.clone().delayed(Duration::from_secs(1)), empty.clone(), empty,
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = modrinth_request(Some("new"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let (result, ()) = c8_runtime().block_on(async {
            let install = run_resource_request(&state, None, &task, request);
            let cancel = async {
                tokio::time::timeout(Duration::from_secs(30), async {
                    while api.count() < 3 {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }).await.unwrap();
                state.control.cancel(&task);
            };
            futures_util::future::join(install, cancel).await
        });
        assert_eq!(result.err().unwrap().code, "download.cancelled");
        assert_eq!(api.header(2, ":path").as_deref(), Some("/version_files"));
        assert_eq!(api.count(), 3, "no later identification requests after cancellation");
        assert_eq!(cdn.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn a_cancel_drops_a_stalled_modrinth_lookup_of_an_install_at_once() {
        let (root, state) = resource_fixture();
        let cdn = RangeServer::new(Vec::new());
        let runtime = c8_runtime();
        // The install stalls at each lookup in turn: (answers, requests seen at the cancel).
        for (label, script, stalled_at) in [
            ("the project request", vec![Scripted::silent()], 1),
            ("the version request", vec![modrinth_project(), Scripted::silent()], 2),
            (
                "a late project answer",
                vec![modrinth_project().delayed(Duration::from_secs(1)), Scripted::silent()],
                1,
            ),
        ] {
            let api = RangeServer::new(script);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let request = modrinth_request(Some("older"));
            let task = state.control.reserve_resource(request.clone()).unwrap();
            let (result, cancelled) = runtime.block_on(async {
                let install = run_resource_request(&state, None, &task, request);
                let cancel = async {
                    let deadline = std::time::Instant::now() + Duration::from_secs(60);
                    while api.count() < stalled_at && std::time::Instant::now() < deadline {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    state.control.cancel(&task);
                    std::time::Instant::now()
                };
                futures_util::future::join(install, cancel).await
            });
            let elapsed = cancelled.elapsed();
            let error = result.err().unwrap_or_else(|| panic!("{label}: installed after the cancel"));
            assert_eq!(error.code, "download.cancelled", "{label}: {error:?}");
            assert!(elapsed < Duration::from_secs(2), "{label}: the cancel waited {elapsed:?}");
            // Give a late answer time to arrive: no further lookup follows it.
            std::thread::sleep(Duration::from_millis(1200));
            assert_eq!(api.count(), stalled_at, "{label}: nothing is sent after the cancel");
            assert_eq!(task_row(&state, &task).status, "cancelled", "{label}");
            assert!(state.control.is_idle(), "{label}");
            drop(endpoints);
        }
        assert!(!mods(&state).exists(), "no resource file");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c6_2_the_reserved_curseforge_file_is_the_file_written() {
        let (root, state) = resource_fixture();
        // A synthetic key of the right shape, assembled here.
        let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
        crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
        let bytes = b"pinned curseforge mod".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"c\"")]);
        let file = serde_json::json!({"data": {
            "id": 123, "modId": 456, "gameId": 432, "isAvailable": true, "fileName": "pinned.jar",
            "fileLength": bytes.len(), "downloadUrl": format!("http://edge.forgecdn.net:{}/files/pinned.jar", port(&cdn)),
            "hashes": [{"algo": 1, "value": format!("{:x}", sha1::Sha1::digest(bytes))}, {"algo": 2, "value": format!("{:x}", md5::compute(bytes))}],
            "gameVersions": ["1.21.1", "Fabric"], "dependencies": []
        }});
        let project = serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
        }});
        let api = RangeServer::new(vec![json(project), json(file)]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: Some(123), resource_version_id: None },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "pinned.jar");
        assert_eq!(fs::read(mods(&state).join("pinned.jar")).unwrap(), bytes);
        assert_eq!(api.header(0, ":path").as_deref(), Some("/mods/456"));
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/456/files/123"));
        assert!(api.header(1, "x-api-key").is_some_and(|value| value == key), "the saved key is sent");
        assert_eq!((cdn.count(), cdn.header(0, ":path").as_deref()), (1, Some("/files/pinned.jar")));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn u0256_a_resource_retry_installs_the_version_the_first_run_chose() {
        let (root, state) = resource_fixture();
        let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
        // First run: "latest" resolves to "newer", then the CDN refuses the file.
        let cdn = RangeServer::new(vec![Scripted::status(404)]);
        let api = RangeServer::new(vec![
            modrinth_project(),
            json(serde_json::json!([modrinth_version("older", 1, &cdn, older), modrinth_version("newer", 2, &cdn, newer)])),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let request = modrinth_request(None);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        assert!(run(&state, &task, request).is_err());
        assert!(api.header(1, ":path").unwrap().starts_with("/project/fixture-project/version"));
        let row = task_row(&state, &task);
        assert_eq!((row.status.as_str(), row.retryable), ("failed", true));
        let pinned = modrinth_request(Some("newer"));
        assert_eq!(row.retry_request(), Some(crate::downloads::RetryRequest::Resource { request: pinned.clone() }));
        drop((endpoints, api, cdn));

        // The retry is a reserved task claimed with that exact request, and asks for "newer" by id.
        let (retried, planned) = state.control.queue_retry(&task).unwrap();
        assert_eq!(planned, crate::downloads::RetryRequest::Resource { request: pinned.clone() });
        let cdn = RangeServer::new(vec![Scripted::ok(newer, "\"n\"")]);
        let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("newer", 2, &cdn, newer))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        assert!(run(&state, &retried, modrinth_request(None)).is_err(), "the claim needs the identical request");
        let installed = run(&state, &retried, pinned).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "newer.jar");
        assert_eq!(api.header(1, ":path").as_deref(), Some("/version/newer"));
        assert_eq!(fs::read(mods(&state).join("newer.jar")).unwrap(), newer);
        let row = task_row(&state, &retried);
        assert_eq!((row.status.as_str(), row.retried_from.as_deref()), ("completed", Some(task.as_str())));
        assert!(!task_row(&state, &task).retryable, "the first row is not retried twice");
        drop(state);
        cleanup_fixture(root);
    }

    fn create_request(source: ResourceSource, kind: &str, file_id: Option<u64>, pin: Option<&str>) -> ResourceRequest {
        ResourceRequest {
            source,
            project_id: if source == ResourceSource::Curseforge { "456".into() } else { "fixture-project".into() },
            resource_type: kind.into(),
            target: ReservedTarget::Create {
                game_version: "1.21.1".into(), loader: "fabric".into(), loader_version: None,
                name: "Fixture".into(), file_id, resource_version_id: pin.map(str::to_owned),
            },
        }
    }

    #[test]
    fn resource_create_validates_the_real_folder_before_reservation() {
        for name in ["Pack: Lite".into(), "a".repeat(65), "Pack;Old".into()] {
            let mut request = create_request(ResourceSource::Modrinth, "mod", None, None);
            let ReservedTarget::Create { name: value, .. } = &mut request.target else { unreachable!() };
            *value = name.clone();
            assert_eq!(validate_resource_request(&request).unwrap_err().code,
                crate::errors::INSTANCE_FOLDER_NAME_INVALID, "{name}");
        }
    }

    #[test]
    fn resource_create_refuses_an_occupied_folder_before_lookup() {
        let (root, state) = resource_fixture();
        let api = RangeServer::new(vec![Scripted::status(400)]);
        let _endpoints = Endpoints::set(&state, &api, &api);
        let mut request = create_request(ResourceSource::Modrinth, "mod", None, None);
        let ReservedTarget::Create { name, .. } = &mut request.target else { unreachable!() };
        *name = "Fabric-Test".into();
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        drop(state);
        cleanup_fixture(root);
        assert_eq!(error.code, crate::errors::INSTANCE_FOLDER_NAME_TAKEN);
        assert_eq!(api.count(), 0);
    }

    fn save_curseforge_key(state: &LauncherState) -> String {
        // A synthetic key of the right shape, assembled here.
        let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
        crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
        key
    }

    fn curseforge_project() -> Scripted {
        json(serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
        }}))
    }

    fn curseforge_file(id: u64, name: &str, day: u32, cdn: &RangeServer, bytes: &[u8]) -> serde_json::Value {
        serde_json::json!({
            "id": id, "modId": 456, "gameId": 432, "isAvailable": true, "fileName": name,
            "fileLength": bytes.len(), "downloadUrl": format!("http://edge.forgecdn.net:{}/files/{name}", port(cdn)),
            "hashes": [{"algo": 1, "value": format!("{:x}", sha1::Sha1::digest(bytes))}, {"algo": 2, "value": format!("{:x}", md5::compute(bytes))}],
            "gameVersions": ["1.21.1", "Fabric"], "dependencies": [], "fileDate": format!("2026-01-{day:02}T00:00:00Z")
        })
    }

    fn curseforge_project_for(id: u64, name: &str) -> Scripted {
        json(serde_json::json!({"data": {
            "id": id, "gameId": 432, "name": name, "slug": format!("fixture-{id}"),
            "summary": name, "classId": 6, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": true
        }}))
    }

    fn curseforge_dependency_file(
        id: u64,
        mod_id: u64,
        name: &str,
        day: u32,
        cdn: &RangeServer,
        bytes: &[u8],
        dependencies: serde_json::Value,
    ) -> serde_json::Value {
        let mut file = curseforge_file(id, name, day, cdn, bytes);
        file["modId"] = serde_json::json!(mod_id);
        file["releaseType"] = serde_json::json!(1);
        file["dependencies"] = dependencies;
        file
    }

    fn curseforge_dependency(mod_id: u64, relation_type: u32) -> serde_json::Value {
        serde_json::json!({"modId": mod_id, "relationType": relation_type})
    }

    fn curseforge_existing_request(project_id: &str, file_id: Option<u64>) -> ResourceRequest {
        ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: project_id.into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id,
                resource_version_id: None,
            },
        }
    }

    fn curseforge_fingerprint_answer(mod_id: u64, file: serde_json::Value) -> Scripted {
        json(serde_json::json!({
            "data": {"exactMatches": [{"id": mod_id, "file": file}]}
        }))
    }

    fn instance_mods(state: &LauncherState, instance_id: &str) -> PathBuf {
        let data = state.snapshot().unwrap();
        let version_id = data
            .instances
            .iter()
            .find(|instance| instance.id == instance_id)
            .map(|instance| instance.version_id.clone())
            .unwrap_or_else(|| "fabric-test".into());
        resource_target(state, &version_id, Some(instance_id), ResourceKind::Mod).unwrap().directory
    }

    #[test]
    fn a_resource_create_hides_only_the_loader_folder_its_own_install_created() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let named = |source: ResourceSource, name: &str| {
            let mut request = if source == ResourceSource::Modrinth {
                create_request(source, "mod", None, Some("older"))
            } else {
                create_request(source, "mod", Some(123), None)
            };
            if let ReservedTarget::Create { name: target, .. } = &mut request.target {
                *target = name.into();
            }
            request
        };
        let bytes = b"created mod".as_slice();
        for (source, loader_folder) in [(ResourceSource::Modrinth, "fabric-new"), (ResourceSource::Curseforge, "fabric-newer")] {
            let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"m\"")]);
            let api = if source == ResourceSource::Modrinth {
                RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, bytes))])
            } else {
                RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(123, "pinned.jar", 1, &cdn, bytes)}))])
            };
            let _endpoints = Endpoints::set(&state, &api, &cdn).preparing(loader_folder);
            // The stand-in install creates its loader folder, as the real one would.
            let game = root.clone();
            let folder = loader_folder.to_owned();
            PREPARED_INSTALL.with(|hook| {
                *hook.borrow_mut() = Some(Box::new(move || {
                    let directory = game.join("versions").join(&folder);
                    fs::create_dir_all(&directory).unwrap();
                    fs::write(
                        directory.join(format!("{folder}.json")),
                        serde_json::json!({
                            "id": folder, "inheritsFrom": "1.21.1",
                            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }],
                            "launcherMetadata": { "loaderVersion": "0.16.9" }
                        })
                        .to_string(),
                    )
                    .unwrap();
                }))
            });
            let request = named(source, &format!("New {loader_folder}"));
            let task = state.control.reserve_resource(request.clone()).unwrap();
            let created = run(&state, &task, request).unwrap().created().unwrap();
            assert_eq!(created.instance.derived_from.as_deref(), Some(loader_folder), "{source:?}");
            drop((_endpoints, api, cdn));

            // A create that reuses a loader folder already on disk hides nothing.
            let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"m\"")]);
            let api = if source == ResourceSource::Modrinth {
                RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, bytes))])
            } else {
                RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(123, "pinned.jar", 1, &cdn, bytes)}))])
            };
            let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
            let request = named(source, &format!("Reused {loader_folder}"));
            let task = state.control.reserve_resource(request.clone()).unwrap();
            let reused = run(&state, &task, request).unwrap().created().unwrap();
            assert_eq!(reused.instance.derived_from, None, "{source:?}");
        }
        crate::instances::sync_version_instances(&state).unwrap();
        let mut visible: Vec<String> = crate::instances::visible_instances(&state.snapshot().unwrap())
            .into_iter()
            .map(|instance| instance.version_id)
            .collect();
        visible.sort();
        assert_eq!(
            visible,
            ["1.21.1", "New fabric-new", "New fabric-newer", "Reused fabric-new", "Reused fabric-newer", "fabric-test"],
            "only the loader folders the creates installed are hidden"
        );
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c6_2_a_modrinth_create_writes_the_reserved_version_into_its_new_instance() {
        let (root, state) = resource_fixture();
        let older = b"older mod".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(older, "\"o\"")]);
        let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("older", 1, &cdn, older))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let request = create_request(ResourceSource::Modrinth, "mod", None, Some("older"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let created = run(&state, &task, request).unwrap().created().unwrap();
        assert_eq!(fs::read(instance_mods(&state, &created.instance.id).join("older.jar")).unwrap(), older);
        assert_eq!(api.header(0, ":path").as_deref(), Some("/project/fixture-project"));
        assert_eq!(api.header(1, ":path").as_deref(), Some("/version/older"));
        assert_eq!((cdn.count(), cdn.header(0, ":path").as_deref()), (1, Some("/data/older.jar")));
        assert_eq!(state.snapshot().unwrap().instances.len(), 1);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c6_2_a_curseforge_create_writes_the_reserved_file_and_refuses_another() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let bytes = b"pinned curseforge mod".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"c\"")]);
        let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(123, "pinned.jar", 1, &cdn, bytes)}))]);
        let endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let request = create_request(ResourceSource::Curseforge, "mod", Some(123), None);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let created = run(&state, &task, request.clone()).unwrap().created().unwrap();
        assert_eq!(fs::read(instance_mods(&state, &created.instance.id).join("pinned.jar")).unwrap(), bytes);
        assert_eq!(api.header(0, ":path").as_deref(), Some("/mods/456"));
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/456/files/123"));
        assert_eq!(cdn.count(), 1);
        drop((endpoints, api, cdn));

        // Asked for file 123, the service answers with file 124: no instance, no download.
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"c\"")]);
        let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(124, "other.jar", 1, &cdn, bytes)}))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let task = state.control.reserve_resource(request.clone()).unwrap();
        assert!(run(&state, &task, request).is_err());
        assert_eq!((cdn.count(), state.snapshot().unwrap().instances.len()), (0, 1));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_create_installs_required_dependencies_in_one_transaction() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"create main mod".as_slice();
        let dep_bytes = b"create required dependency".as_slice();
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(dep_bytes, "\"d\""),
        ]);
        let mut main = curseforge_file(28001, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let dep = curseforge_dependency_file(
            28002,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let request = create_request(ResourceSource::Curseforge, "mod", Some(28001), None);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let created = run(&state, &task, request).unwrap().created().unwrap();
        let directory = instance_mods(&state, &created.instance.id);
        assert_eq!(fs::read(directory.join("main.jar")).unwrap(), main_bytes);
        assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
        assert_eq!(cdn.count(), 2);
        let history = resource_transactions::history(&directory).unwrap();
        assert_eq!(history.len(), 1, "one transaction holds both files");
        assert_eq!(
            history[0].projects,
            ["cf:456".to_owned(), "cf:789".to_owned()]
        );
        assert_eq!(state.snapshot().unwrap().instances.len(), 1);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_create_refuses_a_restricted_dependency_before_the_instance_exists() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"restricted create main".as_slice();
        let dep_bytes = b"restricted create dependency".as_slice();
        let cdn = RangeServer::new(Vec::new());
        let mut main = curseforge_file(28101, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let mut dep = curseforge_dependency_file(
            28102,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        dep.as_object_mut().unwrap().remove("downloadUrl");
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Restricted Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let request = create_request(ResourceSource::Curseforge, "mod", Some(28101), None);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyManualDownload", "{error:?}");
        assert_eq!(error.params["name"], "Restricted Dependency");
        assert_eq!(error.params["file"], "dependency.jar");
        assert_eq!(error.params["folder"], "mods");
        assert_eq!(
            error.params["url"],
            "https://www.curseforge.com/projects/789"
        );
        assert!(state.snapshot().unwrap().instances.is_empty());
        assert_eq!(cdn.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c6_2_a_curseforge_file_response_for_another_id_writes_nothing() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let bytes = b"other curseforge mod".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"o\"")]);
        // Asked for file 123, the service answers with file 124.
        let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(124, "other.jar", 1, &cdn, bytes)}))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: Some(123), resource_version_id: None },
            ..create_request(ResourceSource::Curseforge, "mod", None, None)
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.detail.as_deref(), Some("CurseForge 文件不属于所选项目"));
        assert_eq!(cdn.count(), 0);
        assert!(!mods(&state).exists());
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn u0256_a_curseforge_retry_installs_the_file_the_first_run_chose() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let (newer, older) = (b"newer curseforge mod".as_slice(), b"older curseforge mod".as_slice());
        let cdn = RangeServer::new(vec![Scripted::status(404)]);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": [curseforge_file(5000, "older.jar", 1, &cdn, older), curseforge_file(5001, "newer.jar", 2, &cdn, newer)]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let latest = ResourceRequest {
            target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: None, resource_version_id: None },
            ..create_request(ResourceSource::Curseforge, "mod", None, None)
        };
        let task = state.control.reserve_resource(latest.clone()).unwrap();
        assert!(run(&state, &task, latest.clone()).is_err());
        assert!(api.header(1, ":path").unwrap().starts_with("/mods/456/files?"));
        let pinned = ResourceRequest {
            target: ReservedTarget::Existing { version_id: "fabric-test".into(), instance_id: None, file_id: Some(5001), resource_version_id: None },
            ..latest
        };
        let row = task_row(&state, &task);
        assert_eq!((row.retryable, row.retry_request()), (true, Some(crate::downloads::RetryRequest::Resource { request: pinned.clone() })));
        drop((endpoints, api, cdn));

        let (retried, _) = state.control.queue_retry(&task).unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(newer, "\"n\"")]);
        let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": curseforge_file(5001, "newer.jar", 2, &cdn, newer)}))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        run(&state, &retried, pinned).unwrap();
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods/456/files/5001"));
        assert_eq!(fs::read(mods(&state).join("newer.jar")).unwrap(), newer);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn u0256_a_create_whose_instance_exists_is_retried_into_it_even_after_a_crash() {
        let (root, state) = resource_fixture();
        let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
        // "latest" resolves to "newer"; the instance is made; then the download fails.
        let cdn = RangeServer::new(vec![Scripted::status(404)]);
        let api = RangeServer::new(vec![
            modrinth_project(),
            json(serde_json::json!([modrinth_version("older", 1, &cdn, older), modrinth_version("newer", 2, &cdn, newer)])),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let create = create_request(ResourceSource::Modrinth, "mod", None, None);
        let task = state.control.reserve_resource(create.clone()).unwrap();
        let error = run(&state, &task, create.clone()).err().unwrap();
        assert_eq!(error.code, "resource.installAfterCreate");
        let instances = state.snapshot().unwrap().instances;
        assert_eq!(instances.len(), 1);
        let existing = ResourceRequest {
            target: ReservedTarget::Existing {
                version_id: instances[0].version_id.clone(), instance_id: Some(instances[0].id.clone()), file_id: None, resource_version_id: Some("newer".into()),
            },
            ..create
        };
        // Recorded when the instance was made, before the install, and saved at
        // once (u0256_a_replaced_payload_is_saved_at_once), so a crash keeps it too.
        let row = task_row(&state, &task);
        assert_eq!(row.retry_request(), Some(crate::downloads::RetryRequest::Resource { request: existing.clone() }));
        assert!(row.retryable);
        drop((endpoints, api, cdn));

        let (retried, planned) = state.control.queue_retry(&task).unwrap();
        assert_eq!(planned, crate::downloads::RetryRequest::Resource { request: existing.clone() });
        let cdn = RangeServer::new(vec![Scripted::ok(newer, "\"n\"")]);
        let api = RangeServer::new(vec![modrinth_project(), json(modrinth_version("newer", 2, &cdn, newer))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        run(&state, &retried, existing).unwrap().installed().unwrap();
        assert_eq!(fs::read(instance_mods(&state, &instances[0].id).join("newer.jar")).unwrap(), newer);
        assert_eq!(state.snapshot().unwrap().instances.len(), 1, "no second instance");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn u0256_a_create_that_fails_before_its_instance_stays_a_pinned_create() {
        let (root, state) = resource_fixture();
        let (older, newer) = (b"older mod".as_slice(), b"newer mod".as_slice());
        let cdn = RangeServer::new(vec![]);
        let api = RangeServer::new(vec![
            modrinth_project(),
            json(serde_json::json!([modrinth_version("older", 1, &cdn, older), modrinth_version("newer", 2, &cdn, newer)])),
        ]);
        // No stand-in for the loader step and no window: it fails before the instance.
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let create = create_request(ResourceSource::Modrinth, "mod", None, None);
        let task = state.control.reserve_resource(create.clone()).unwrap();
        assert!(run(&state, &task, create.clone()).is_err());
        assert!(state.snapshot().unwrap().instances.is_empty());
        let row = task_row(&state, &task);
        let pinned = create_request(ResourceSource::Modrinth, "mod", None, Some("newer"));
        assert_eq!((row.retryable, row.retry_request()), (true, Some(crate::downloads::RetryRequest::Resource { request: pinned })));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn u0256_a_pinned_shader_create_accepts_the_version_a_latest_run_chose() {
        let (root, state) = resource_fixture();
        let bytes = b"shader pack".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(bytes, "\"s\"")]);
        // The newest 1.21.1 version declares only OptiFine; a "latest" Fabric create accepts it.
        let mut version = modrinth_version("optifine-only", 1, &cdn, bytes);
        version["loaders"] = serde_json::json!(["optifine"]);
        version["files"][0]["filename"] = "optifine-only.zip".into();
        version["files"][0]["url"] = format!("http://cdn.modrinth.com:{}/data/optifine-only.zip", port(&cdn)).into();
        let project = json(serde_json::json!({"id": "fixture-project", "title": "Fixture", "project_type": "shader"}));
        let api = RangeServer::new(vec![project, json(version)]);
        let _endpoints = Endpoints::set(&state, &api, &cdn).preparing("fabric-test");
        let request = create_request(ResourceSource::Modrinth, "shader", None, Some("optifine-only"));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let created = run(&state, &task, request).unwrap().created().unwrap();
        let shaders = resource_target(&state, &created.instance.version_id, Some(&created.instance.id), ResourceKind::Shader).unwrap().directory;
        assert_eq!(fs::read(shaders.join("optifine-only.zip")).unwrap(), bytes);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c7_every_resource_install_takes_the_one_request_path() {
        let resources = crate::storage::executable_source(include_str!("resources.rs"));
        let curseforge = crate::storage::executable_source(include_str!("curseforge.rs"));
        let downloads = crate::storage::executable_source(include_str!("downloads.rs"));
        let body = |source: &str, marker: &str| -> String {
            source.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("\n}").unwrap().0.to_owned()
        };
        for (source, command) in [
            (&resources, "pub async fn install_resource("),
            (&resources, "pub async fn create_instance_for_resource("),
            (&curseforge, "pub async fn install_curseforge_resource("),
        ] {
            let body = body(source, command);
            assert!(body.contains("run_resource_request("), "{command}");
            assert!(!body.contains("with_reserved_resource_task("), "{command} installs only through the request path");
        }
        let run = body(&resources, "pub(crate) async fn run_resource_request(");
        let flat: String = run.split_whitespace().collect::<Vec<_>>().join(" ");
        for arm in [
            "(ResourceSource::Modrinth, true) => ResourceOutcome::Installed(install_modrinth(",
            "(ResourceSource::Curseforge, true) => { ResourceOutcome::Installed(crate::curseforge::install_curseforge(",
            "(ResourceSource::Modrinth, false) => ResourceOutcome::Created(create_with_modrinth(",
            "(ResourceSource::Curseforge, false) => { ResourceOutcome::Created(crate::curseforge::create_with_pinned_file(",
        ] {
            assert!(flat.contains(arm), "{arm}");
        }
        let validated = run.find("validate_resource_request(&request)?;").unwrap();
        for arm in ["install_modrinth(", "crate::curseforge::install_curseforge(", "create_with_modrinth(", "crate::curseforge::create_with_pinned_file("] {
            assert!(validated < run.find(arm).unwrap_or_else(|| panic!("{arm}")), "{arm}");
        }
        for (source, marker) in [
            (&resources, "async fn install_modrinth("),
            (&resources, "async fn create_with_modrinth("),
            (&curseforge, "pub(crate) async fn install_curseforge("),
            (&curseforge, "pub(crate) async fn create_with_pinned_file("),
        ] {
            assert!(body(source, marker).contains("with_reserved_resource_task("), "{marker}");
        }
        assert!(body(&downloads, "fn spawn_retry(").contains("crate::resources::run_queued_resource(app, state, id, request)"));
        let queued = body(&resources, "pub(crate) async fn run_queued_resource(");
        assert!(queued.find("run_resource_request(&state, Some(&app), &task, request)").unwrap() < queued.find("state.control.finish(&task").unwrap());
    }

    // ---- C8: CurseForge replacement, updates, retries and caching ------------

    fn c8_jar_bytes(mod_id: &str) -> Vec<u8> {
        c8_jar(mod_id, "1")
    }

    /// A jar declaring `mod_id`; each `version` gives different bytes.
    fn c8_jar(mod_id: &str, version: &str) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(
            "fabric.mod.json",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(format!(r#"{{"id":"{mod_id}","version":"{version}"}}"#).as_bytes())
            .unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn c8_snapshot(directory: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<_> = fs::read_dir(directory)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.path().is_file())
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect();
        files.sort_by(|left, right| left.0.cmp(&right.0));
        files
    }

    fn c8_fingerprint_of(file: serde_json::Value, bytes: &[u8]) -> serde_json::Value {
        let mut file = file;
        file["fileFingerprint"] =
            crate::curseforge::fingerprint::fingerprint_bytes(bytes).into();
        file
    }

    fn c8_fingerprint_answer(file: serde_json::Value) -> Scripted {
        json(serde_json::json!({
            "data": {"exactMatches": [{"id": 456, "file": file}]}
        }))
    }

    /// A project answer (`{"data": {...}}`) as the batch lookup (POST mods) lists it.
    fn c8_listed(project: serde_json::Value) -> Scripted {
        json(serde_json::json!({"data": [project["data"].clone()]}))
    }

    /// The fixture project as the batch lookup lists it.
    fn c8_project_list() -> Scripted {
        c8_listed(serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
        }}))
    }

    fn c8_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    fn c8_expect_error<T, E>(result: Result<T, E>, context: &str) -> E {
        match result {
            Ok(_) => panic!("{context} unexpectedly succeeded"),
            Err(error) => error,
        }
    }

    #[test]
    fn c8_installing_another_version_replaces_the_enabled_copy_in_one_journaled_commit() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        // Every copy has its own bytes, so a skipped download, a renamed old copy
        // or a rewritten disabled copy shows up below.
        let enabled_bytes = c8_jar("example", "2");
        let third_bytes = c8_jar("example", "3");
        let disabled_bytes = c8_jar("example", "0");
        let unknown_bytes = b"not a jar".to_vec();
        let other_bytes = c8_jar_bytes("other");
        fs::write(directory.join("example-2.jar"), &enabled_bytes).unwrap();
        fs::write(directory.join("example-3.jar"), &third_bytes).unwrap();
        fs::write(directory.join("example-0.jar.disabled"), &disabled_bytes).unwrap();
        fs::write(directory.join("unknown.jar"), &unknown_bytes).unwrap();
        fs::write(directory.join("other.jar"), &other_bytes).unwrap();

        let new_bytes = c8_jar("example", "1");
        let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"e\"")]);
        let file_id = 1001_u64;
        let file = curseforge_file(file_id, "example-1.jar", 2, &cdn, &new_bytes);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(file_id),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        let update_id = installed
            .update_id
            .clone()
            .expect("the replacement is journaled");
        assert_eq!(installed.file_name, "example-1.jar");
        assert!(
            installed
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains("example-2.jar") && warning.contains("example-3.jar")),
            "{:?}",
            installed.warning
        );
        assert_eq!(fs::read(directory.join("example-1.jar")).unwrap(), new_bytes);
        assert_eq!(cdn.count(), 1, "the new file is downloaded");
        assert!(!directory.join("example-2.jar").exists());
        assert!(!directory.join("example-3.jar").exists());
        assert_eq!(
            fs::read(directory.join("example-0.jar.disabled")).unwrap(),
            disabled_bytes
        );
        assert_eq!(fs::read(directory.join("unknown.jar")).unwrap(), unknown_bytes);
        assert_eq!(fs::read(directory.join("other.jar")).unwrap(), other_bytes);
        let journals = journals(&state);
        assert_eq!(journals.len(), 1, "{journals:?}");
        let journal: serde_json::Value = serde_json::from_str(&journals[0]).unwrap();
        assert_eq!(journal["projects"], serde_json::json!(["cf:456"]));

        let rolled_back = resource_transactions::rollback(&directory, &update_id).unwrap();
        assert_eq!(rolled_back.status, "rolledBack");
        assert_eq!(
            fs::read(directory.join("example-2.jar")).unwrap(),
            enabled_bytes,
            "rollback restores the replaced file byte for byte"
        );
        assert_eq!(
            fs::read(directory.join("example-3.jar")).unwrap(),
            third_bytes,
            "rollback restores the second enabled copy too"
        );
        assert!(!directory.join("example-1.jar").exists());
        assert_eq!(
            fs::read(directory.join("example-0.jar.disabled")).unwrap(),
            disabled_bytes
        );
        assert_eq!(fs::read(directory.join("unknown.jar")).unwrap(), unknown_bytes);
        assert_eq!(fs::read(directory.join("other.jar")).unwrap(), other_bytes);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_update_check_offers_the_newest_release_and_skips_modrinth_files() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"local curseforge update fixture".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(
            curseforge_file(1000, "a.jar", 1, &cdn, bytes),
            bytes,
        );
        let mut current_page = c8_fingerprint_of(
            curseforge_file(1000, "a.jar", 1, &cdn, bytes),
            bytes,
        );
        current_page["releaseType"] = serde_json::json!(1);
        let mut newest = curseforge_file(1001, "a-1001.jar", 2, &cdn, b"new release".as_slice());
        newest["releaseType"] = serde_json::json!(1);
        let mut beta = curseforge_file(1002, "a-1002.jar", 3, &cdn, b"new beta".as_slice());
        beta["releaseType"] = serde_json::json!(2);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            c8_project_list(),
            json(serde_json::json!({"data": [current_page, newest, beta]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "curseforge");
        assert_eq!(rows[0].new_file_id, Some(1001));
        assert!(!rows[0].manual_only);
        assert!(rows[0].enabled);
        assert_eq!(api.count(), 3);
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"), "projects are looked up in one batch");

        let skip: HashSet<String> = ["a.jar".to_owned()].into_iter().collect();
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &skip,
            ))
            .unwrap();
        assert!(rows.is_empty());
        assert!(!skipped);
        assert_eq!(api.count(), 3, "a skipped file is never fingerprinted");

        if crate::curseforge_key::builtin_cf_key().is_none() {
            crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", "").unwrap();
            let (rows, skipped, _) = runtime
                .block_on(crate::curseforge::curseforge_updates(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    &HashSet::new(),
                ))
                .unwrap();
            assert!(rows.is_empty());
            assert!(skipped);
            assert_eq!(api.count(), 3, "without a key nothing is requested");
        }
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_fingerprint_match_with_the_wrong_size_or_sha1_is_not_an_identity() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"fingerprint identity fixture".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let identity =
            c8_fingerprint_of(curseforge_file(1000, "a.jar", 1, &cdn, bytes), bytes);
        let runtime = c8_runtime();
        for (label, matched) in [
            ("wrong size", {
                let mut file = identity.clone();
                file["fileLength"] = serde_json::json!(bytes.len() + 1);
                file
            }),
            ("wrong sha1", {
                let mut file = identity.clone();
                file["hashes"][0]["value"] = serde_json::json!("0".repeat(40));
                file
            }),
            ("another mod", {
                let mut file = identity.clone();
                file["modId"] = serde_json::json!(789);
                file
            }),
            ("another game", {
                let mut file = identity.clone();
                file["gameId"] = serde_json::json!(1);
                file
            }),
        ] {
            let api = RangeServer::new(vec![c8_fingerprint_answer(matched)]);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let (rows, skipped, _) = runtime
                .block_on(crate::curseforge::curseforge_updates(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    &HashSet::new(),
                ))
                .unwrap();
            assert!(rows.is_empty(), "{label}");
            assert!(!skipped);
            assert_eq!(
                api.header(0, ":path").as_deref(),
                Some("/fingerprints/432"),
                "{label}: the game's fingerprint endpoint"
            );
            assert_eq!(
                api.count(),
                1,
                "{label}: an unverified match must not be looked up"
            );
            drop(endpoints);
        }
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_file_the_author_keeps_on_curseforge_is_a_manual_update() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = b"old manual download".as_slice();
        fs::write(directory.join("old.jar"), old_bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(
            curseforge_file(1000, "old.jar", 1, &cdn, old_bytes),
            old_bytes,
        );
        let mut newest = curseforge_file(
            1001,
            "new.jar",
            2,
            &cdn,
            b"new manual download".as_slice(),
        );
        newest["releaseType"] = serde_json::json!(1);
        let project_page = "https://www.curseforge.com/minecraft/mc-mods/fixture";
        let project = serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": false,
            "links": {"websiteUrl": project_page}
        }});
        let runtime = c8_runtime();
        let run_updates = |project: serde_json::Value, files: Vec<serde_json::Value>| {
            let api = RangeServer::new(vec![
                c8_fingerprint_answer(current.clone()),
                c8_listed(project),
                json(serde_json::json!({"data": files})),
            ]);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let (rows, skipped, _) = runtime
                .block_on(crate::curseforge::curseforge_updates(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    &HashSet::new(),
                ))
                .unwrap();
            assert!(!skipped);
            drop(endpoints);
            rows
        };

        let rows = run_updates(project.clone(), vec![current.clone(), newest.clone()]);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].manual_only);
        assert_eq!(rows[0].project_url.as_deref(), Some(project_page));
        assert_eq!(rows[0].new_file_id, Some(1001));

        let mut allowed = project.clone();
        allowed["data"]["allowModDistribution"] = serde_json::json!(true);
        let mut without_url = newest.clone();
        without_url.as_object_mut().unwrap().remove("downloadUrl");
        let rows = run_updates(allowed, vec![current.clone(), without_url]);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].manual_only);
        assert_eq!(rows[0].project_url.as_deref(), Some(project_page));

        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current.clone()),
            json(project.clone()),
            json(serde_json::json!({"data": newest})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let before = c8_snapshot(&directory);
        let error = c8_expect_error(
            runtime.block_on(crate::curseforge::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "old.jar",
                1001,
            )),
            "an update the author keeps manual",
        );
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("禁止第三方分发")),
            "{error:?}"
        );
        assert_eq!(c8_snapshot(&directory), before);
        assert!(journals(&state).is_empty());
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_update_keeps_a_disabled_file_disabled_and_a_foreign_file_changes_nothing() {
        {
            let (root, state) = resource_fixture();
            save_curseforge_key(&state);
            let directory = mods(&state);
            fs::create_dir_all(&directory).unwrap();
            let old_bytes = b"old disabled file".as_slice();
            fs::write(directory.join("old.jar.DISABLED"), old_bytes).unwrap();
            let new_bytes = b"new file for a disabled slot".as_slice();
            let cdn = RangeServer::new(vec![Scripted::ok(new_bytes, "\"n\"")]);
            let current = c8_fingerprint_of(
                curseforge_file(1000, "old.jar", 1, &cdn, old_bytes),
                old_bytes,
            );
            let new_file = curseforge_file(1001, "new.jar", 2, &cdn, new_bytes);
            let api = RangeServer::new(vec![
                c8_fingerprint_answer(current.clone()),
                curseforge_project(),
                json(serde_json::json!({"data": new_file})),
            ]);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let runtime = c8_runtime();
            let installed = runtime
                .block_on(crate::curseforge::update_one(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    "old.jar.DISABLED",
                    1001,
                ))
                .unwrap();
            assert_eq!(installed.file_name, "new.jar.disabled");
            assert!(installed.update_id.is_some());
            assert!(!directory.join("old.jar.DISABLED").exists());
            assert_eq!(
                fs::read(directory.join("new.jar.disabled")).unwrap(),
                new_bytes
            );
            assert_eq!(journals(&state).len(), 1);
            drop(endpoints);
            drop(state);
            cleanup_fixture(root);
        }

        {
            let (root, state) = resource_fixture();
            save_curseforge_key(&state);
            let directory = mods(&state);
            fs::create_dir_all(&directory).unwrap();
            let old_bytes = b"foreign update current".as_slice();
            fs::write(directory.join("old.jar"), old_bytes).unwrap();
            let cdn = RangeServer::new(Vec::new());
            let current = c8_fingerprint_of(
                curseforge_file(1000, "old.jar", 1, &cdn, old_bytes),
                old_bytes,
            );
            let mut foreign =
                curseforge_file(1001, "new.jar", 2, &cdn, b"foreign new file".as_slice());
            foreign["modId"] = serde_json::json!(789);
            let api = RangeServer::new(vec![
                c8_fingerprint_answer(current),
                curseforge_project(),
                json(serde_json::json!({"data": foreign})),
            ]);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let before = c8_snapshot(&directory);
            let runtime = c8_runtime();
            let error = c8_expect_error(
                runtime.block_on(crate::curseforge::update_one(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    "old.jar",
                    1001,
                )),
                "an update with a file from another mod",
            );
            assert!(
                error
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("文件不属于所选项目")),
                "{error:?}"
            );
            assert_eq!(c8_snapshot(&directory), before);
            assert!(journals(&state).is_empty());
            drop(endpoints);
            drop(state);
            cleanup_fixture(root);
        }

        {
            let (root, state) = resource_fixture();
            save_curseforge_key(&state);
            let directory = mods(&state);
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join("foreign.jar"), b"nobody can identify this").unwrap();
            let cdn = RangeServer::new(Vec::new());
            let api = RangeServer::new(vec![json(serde_json::json!({
                "data": {"exactMatches": []}
            }))]);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let before = c8_snapshot(&directory);
            let runtime = c8_runtime();
            let error = c8_expect_error(
                runtime.block_on(crate::curseforge::update_one(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    "foreign.jar",
                    1001,
                )),
                "an update of an unidentified file",
            );
            assert!(
                error
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("无法确认此文件的 CurseForge 身份")),
                "{error:?}"
            );
            assert_eq!(api.count(), 1);
            assert_eq!(c8_snapshot(&directory), before);
            assert!(journals(&state).is_empty());
            drop(endpoints);
            drop(state);
            cleanup_fixture(root);
        }
    }

    #[test]
    fn c8_requests_retry_after_429_and_answers_are_cached() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"retry and cache fixture".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(
            curseforge_file(1000, "a.jar", 1, &cdn, bytes),
            bytes,
        );
        let mut current_page = current.clone();
        current_page["releaseType"] = serde_json::json!(1);
        let mut newest = curseforge_file(
            1001,
            "new.jar",
            2,
            &cdn,
            b"new retried file".as_slice(),
        );
        newest["releaseType"] = serde_json::json!(1);
        let api = RangeServer::new(vec![
            Scripted::status(429).with_headers(vec![("Retry-After", "0".into())]),
            c8_fingerprint_answer(current),
            c8_project_list(),
            json(serde_json::json!({"data": [current_page, newest]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].new_file_id, Some(1001));
        assert_eq!(
            api.count(),
            4,
            "one retried fingerprint request and the three answers"
        );

        let (rows, _, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].new_file_id, Some(1001));
        assert_eq!(
            api.count(),
            4,
            "the same requests are served from the answer cache"
        );
        drop(endpoints);

        let api = RangeServer::new(vec![
            Scripted::status(401),
            Scripted::status(401),
            Scripted::status(401),
            Scripted::status(401),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let error = c8_expect_error(
            runtime.block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            )),
            "a 401 answer",
        );
        assert!(error.contains("拒绝访问"), "{error}");
        assert_eq!(api.count(), 1, "401 is final and is not retried");
        drop(endpoints);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_staged_replace_sets_aside_the_same_mod_but_refuses_another() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = {
            use std::io::Write;
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            zip.start_file(
                "fabric.mod.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(br#"{"id":"example","version":"old"}"#).unwrap();
            zip.finish().unwrap().into_inner()
        };
        fs::write(directory.join("example.jar"), &old_bytes).unwrap();
        let new_bytes = c8_jar_bytes("example");
        // One answer for this install, one for the refused second attempt below.
        let cdn = RangeServer::new(vec![
            Scripted::ok(&new_bytes, "\"e\""),
            Scripted::ok(&new_bytes, "\"e\""),
        ]);
        let file = curseforge_file(1001, "example.jar", 2, &cdn, &new_bytes);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file.clone()})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(1001),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request.clone())
            .unwrap()
            .installed()
            .unwrap();
        let update_id = installed
            .update_id
            .clone()
            .expect("the replaced file is journaled");
        assert_eq!(installed.file_name, "example.jar");
        assert!(
            installed
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains("example.jar")),
            "{:?}",
            installed.warning
        );
        assert_eq!(fs::read(directory.join("example.jar")).unwrap(), new_bytes);
        let found = journals(&state);
        assert_eq!(found.len(), 1, "{found:?}");
        let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
        let history = directory
            .parent()
            .unwrap()
            .join(".launcher-resource-history")
            .join("mods");
        let transaction = history.join(journal["id"].as_str().unwrap());
        assert_eq!(
            fs::read(transaction.join("staged-replaced").join("example.jar")).unwrap(),
            old_bytes,
            "the previous copy is in the journal"
        );
        let rolled_back = resource_transactions::rollback(&directory, &update_id).unwrap();
        assert_eq!(rolled_back.status, "rolledBack");
        assert_eq!(
            fs::read(directory.join("example.jar")).unwrap(),
            old_bytes,
            "rollback restores the old bytes byte for byte"
        );
        drop(_endpoints);

        // A same-named JAR declaring another mod is not a duplicate of the file
        // being installed, so it is still refused and the live folder is unchanged.
        let other_bytes = c8_jar_bytes("other");
        fs::write(directory.join("example.jar"), &other_bytes).unwrap();
        let before = c8_snapshot(&directory);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = c8_expect_error(
            run(&state, &task, request),
            "a same-named jar of another mod",
        );
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("同名文件")),
            "{error:?}"
        );
        assert_eq!(c8_snapshot(&directory), before, "the refused install changes nothing");
        assert_eq!(journals(&state).len(), 1, "the refused install makes no journal");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_an_exact_file_with_another_enabled_copy_is_journaled_and_rolls_back() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = c8_jar_bytes("example");
        let copy_bytes = {
            use std::io::Write;
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            zip.start_file(
                "fabric.mod.json",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(br#"{"id":"example","version":"copy"}"#).unwrap();
            zip.finish().unwrap().into_inner()
        };
        fs::write(directory.join("example-1.jar"), &bytes).unwrap();
        fs::write(directory.join("example-2.jar"), &copy_bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let file_id = 2001_u64;
        let file = curseforge_file(file_id, "example-1.jar", 2, &cdn, &bytes);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file.clone()})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(file_id),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request.clone())
            .unwrap()
            .installed()
            .unwrap();
        let update_id = installed
            .update_id
            .clone()
            .expect("another enabled copy makes this a journaled replace");
        assert_eq!(installed.file_name, "example-1.jar");
        assert!(
            installed
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains("example-2.jar")),
            "{:?}",
            installed.warning
        );
        assert_eq!(fs::read(directory.join("example-1.jar")).unwrap(), bytes);
        assert!(!directory.join("example-2.jar").exists());
        assert_eq!(journals(&state).len(), 1);
        let rolled_back = resource_transactions::rollback(&directory, &update_id).unwrap();
        assert_eq!(rolled_back.status, "rolledBack");
        assert_eq!(
            fs::read(directory.join("example-2.jar")).unwrap(),
            copy_bytes,
            "rollback restores the enabled copy that was set aside"
        );
        drop(_endpoints);

        // With no other enabled copy the same install is an already-selected
        // version: no journal and no directory change.
        fs::remove_file(directory.join("example-2.jar")).unwrap();
        let before = c8_snapshot(&directory);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "example-1.jar");
        assert!(installed.update_id.is_none(), "the exact version alone is already installed");
        assert_eq!(installed.warning.as_deref(), Some("资源已是选定版本。"));
        assert_eq!(c8_snapshot(&directory), before);
        assert_eq!(journals(&state).len(), 1, "no second journal is made");
        assert_eq!(cdn.count(), 0, "the exact file needs no download");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_disabled_update_leaves_enabled_copies_and_refuses_a_new_name() {
        {
            let (root, state) = resource_fixture();
            save_curseforge_key(&state);
            let directory = mods(&state);
            fs::create_dir_all(&directory).unwrap();
            let old_bytes = c8_jar("example", "old");
            let duplicate_bytes = c8_jar("example", "9");
            let new_bytes = c8_jar("example", "new");
            fs::write(directory.join("old.jar.disabled"), &old_bytes).unwrap();
            fs::write(directory.join("example-9.jar"), &duplicate_bytes).unwrap();
            let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"n\"")]);
            let current = c8_fingerprint_of(
                curseforge_file(3000, "old.jar", 1, &cdn, &old_bytes),
                &old_bytes,
            );
            let new_file = curseforge_file(3001, "new.jar", 2, &cdn, &new_bytes);
            let api = RangeServer::new(vec![
                c8_fingerprint_answer(current),
                curseforge_project(),
                json(serde_json::json!({"data": new_file})),
            ]);
            let _endpoints = Endpoints::set(&state, &api, &cdn);
            let runtime = c8_runtime();
            let installed = runtime
                .block_on(crate::curseforge::update_one(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    "old.jar.disabled",
                    3001,
                ))
                .unwrap();
            assert_eq!(installed.file_name, "new.jar.disabled");
            assert!(installed.update_id.is_some());
            assert!(!directory.join("old.jar.disabled").exists());
            assert_eq!(
                fs::read(directory.join("new.jar.disabled")).unwrap(),
                new_bytes
            );
            assert_eq!(
                fs::read(directory.join("example-9.jar")).unwrap(),
                duplicate_bytes,
                "the enabled copy is untouched"
            );
            assert!(
                directory.join("example-9.jar").exists(),
                "the enabled copy stays enabled"
            );
            assert_eq!(journals(&state).len(), 1);
            drop(state);
            cleanup_fixture(root);
        }

        {
            let (root, state) = resource_fixture();
            save_curseforge_key(&state);
            let directory = mods(&state);
            fs::create_dir_all(&directory).unwrap();
            let old_bytes = c8_jar("example", "old");
            let blocked_bytes = c8_jar("example", "blocked");
            let new_bytes = c8_jar("example", "new");
            fs::write(directory.join("old.jar.disabled"), &old_bytes).unwrap();
            fs::write(directory.join("new.jar"), &blocked_bytes).unwrap();
            let cdn = RangeServer::new(Vec::new());
            let current = c8_fingerprint_of(
                curseforge_file(3100, "old.jar", 1, &cdn, &old_bytes),
                &old_bytes,
            );
            let new_file = curseforge_file(3101, "new.jar", 2, &cdn, &new_bytes);
            let api = RangeServer::new(vec![
                c8_fingerprint_answer(current),
                curseforge_project(),
                json(serde_json::json!({"data": new_file})),
            ]);
            let _endpoints = Endpoints::set(&state, &api, &cdn);
            let before = c8_snapshot(&directory);
            let runtime = c8_runtime();
            let error = c8_expect_error(
                runtime.block_on(crate::curseforge::update_one(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    "old.jar.disabled",
                    3101,
                )),
                "a disabled update whose new name already exists",
            );
            assert!(
                error
                    .detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("同名文件")),
                "{error:?}"
            );
            assert_eq!(c8_snapshot(&directory), before);
            assert!(
                journals(&state).is_empty(),
                "the refused update leaves no journal"
            );
            drop(state);
            cleanup_fixture(root);
        }
    }

    #[test]
    fn curseforge_update_cannot_use_a_higher_id_as_a_later_time() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a.jar"), b"old").unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
        let current = c8_fingerprint_of(curseforge_file(4000, "a.jar", 10, &cdn, b"old"), b"old");
        let mut candidate = curseforge_file(4001, "b.jar", 10, &cdn, b"new");
        candidate["releaseType"] = 1.into();
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current), c8_project_list(),
            json(serde_json::json!({"data": [candidate]})), curseforge_project(),
            json(serde_json::json!({"data": candidate})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let (rows, _, _) = runtime.block_on(crate::curseforge::curseforge_updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "mod", &HashSet::new(),
        )).unwrap();
        let applied = runtime.block_on(crate::curseforge::update_one(
            &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "a.jar", 4001,
        ));
        drop(state);
        cleanup_fixture(root);
        assert_eq!((rows.len(), applied.is_ok(), cdn.count()), (0, false, 0));
    }

    #[test]
    fn curseforge_update_rechecks_the_identified_bytes_in_the_stage() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("a.jar");
        fs::write(&path, b"old").unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(b"new", "\"n\"")]);
        let current = c8_fingerprint_of(curseforge_file(4000, "a.jar", 10, &cdn, b"old"), b"old");
        let candidate = curseforge_file(4001, "b.jar", 11, &cdn, b"new");
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current), curseforge_project(),
            json(serde_json::json!({"data": candidate})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let applied = c8_runtime().block_on(async {
            let mut update = std::pin::pin!(crate::curseforge::update_one(
                &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "a.jar", 4001,
            ));
            while api.count() == 0 {
                assert!(futures_util::poll!(&mut update).is_pending());
                tokio::task::yield_now().await;
            }
            fs::write(&path, b"own").unwrap();
            update.await
        });
        let retained = fs::read(&path);
        drop(state);
        cleanup_fixture(root);
        let error = applied.err().expect("an unrelated replacement was displaced");
        assert_eq!(error.code, "resource.planChanged");
        assert_eq!(cdn.count(), 0);
        assert_eq!(retained.unwrap(), b"own");
    }

    #[test]
    fn c8_an_older_file_is_not_an_update_and_never_downgrades() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"current later file".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(
            curseforge_file(4000, "a.jar", 20, &cdn, bytes),
            bytes,
        );
        let mut current_page = curseforge_file(4000, "a.jar", 20, &cdn, bytes);
        current_page["releaseType"] = serde_json::json!(1);
        let mut older = curseforge_file(4001, "older.jar", 10, &cdn, b"older release".as_slice());
        older["releaseType"] = serde_json::json!(1);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            c8_project_list(),
            json(serde_json::json!({"data": [current_page, older.clone()]})),
            curseforge_project(),
            json(serde_json::json!({"data": older})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert!(rows.is_empty(), "an older release is not an update");
        let before = c8_snapshot(&directory);
        let error = c8_expect_error(
            runtime.block_on(crate::curseforge::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "a.jar",
                4001,
            )),
            "an update to an older file",
        );
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("更新不会降级")),
            "{error:?}"
        );
        assert_eq!(c8_snapshot(&directory), before);
        assert!(journals(&state).is_empty());
        assert_eq!(api.count(), 5);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_no_beta_or_alpha_fallback_for_a_release() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"release only current".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(
            curseforge_file(5000, "a.jar", 1, &cdn, bytes),
            bytes,
        );
        let mut current_page = curseforge_file(5000, "a.jar", 1, &cdn, bytes);
        current_page["releaseType"] = serde_json::json!(1);
        let mut beta = curseforge_file(5001, "beta.jar", 2, &cdn, b"newer beta".as_slice());
        beta["releaseType"] = serde_json::json!(2);
        let mut alpha = curseforge_file(5002, "alpha.jar", 3, &cdn, b"newer alpha".as_slice());
        alpha["releaseType"] = serde_json::json!(3);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            c8_project_list(),
            json(serde_json::json!({"data": [current_page, beta, alpha]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = c8_runtime()
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert!(rows.is_empty(), "a newer beta or alpha is not offered as an update");
        assert_eq!(api.count(), 3);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_curseforge_failure_keeps_modrinth_rows_but_a_cancel_stops_the_check() {
        let row = || resource_transactions::ResourceUpdate {
            file_name: "a.jar".into(),
            name: "Fixture".into(),
            current_version: "1".into(),
            new_version: "2".into(),
            project_id: "456".into(),
            new_version_id: "2".into(),
            enabled: true,
            source: "modrinth".into(),
            new_file_id: None,
            manual_only: false,
            project_url: None,
        };
        let (rows, skipped, incomplete, error) = curseforge_part(Ok((vec![row()], true, false))).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(skipped && !incomplete);
        assert!(error.is_none());

        let error = c8_expect_error(
            curseforge_part(Err(CANCELLED.into())),
            "a cancelled update check",
        );
        assert_eq!(error.code, "download.cancelled");

        let (rows, skipped, incomplete, error) = curseforge_part(Err("CurseForge 请求失败（HTTP 500）".into())).unwrap();
        assert!(rows.is_empty());
        assert!(!skipped && !incomplete);
        assert_eq!(error.as_deref(), Some("CurseForge 请求失败（HTTP 500）"));
    }

    #[test]
    fn c8_a_file_verified_under_two_mods_is_not_an_identity() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"ambiguous local file".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let first = c8_fingerprint_of(curseforge_file(6000, "a.jar", 1, &cdn, bytes), bytes);
        let mut second = c8_fingerprint_of(curseforge_file(6001, "a.jar", 1, &cdn, bytes), bytes);
        second["modId"] = serde_json::json!(789);
        let api = RangeServer::new(vec![json(serde_json::json!({
            "data": {"exactMatches": [
                {"id": 456, "file": first},
                {"id": 789, "file": second},
            ]}
        }))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = c8_runtime()
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert!(rows.is_empty(), "the same bytes under two mods identify neither");
        assert_eq!(api.count(), 1, "an ambiguous identity makes no project request");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_bad_folder_entries_do_not_stop_the_update_check() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = root.join("m");
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"identified among bad entries".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        fs::create_dir(directory.join("x.jar")).unwrap();
        let bad_name = format!("{}.jar", "z".repeat(157));
        assert!(validate_id(&bad_name).is_err());
        fs::write(directory.join(&bad_name), b"invalid name").unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(curseforge_file(7000, "a.jar", 1, &cdn, bytes), bytes);
        let mut newer = curseforge_file(7001, "a-new.jar", 2, &cdn, b"new release".as_slice());
        newer["releaseType"] = serde_json::json!(1);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            c8_project_list(),
            json(serde_json::json!({
                "data": [curseforge_file(7000, "a.jar", 1, &cdn, bytes), newer]
            })),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = c8_runtime()
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert_eq!(rows.len(), 1, "the readable identified file is still checked");
        assert_eq!(rows[0].file_name, "a.jar");
        assert_eq!(rows[0].new_file_id, Some(7001));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_the_project_page_rejects_missing_insecure_and_credentialed_links() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"project page fixture".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(curseforge_file(8000, "a.jar", 1, &cdn, bytes), bytes);
        let current_page = curseforge_file(8000, "a.jar", 1, &cdn, bytes);
        let mut newest = curseforge_file(8001, "a-new.jar", 2, &cdn, b"new release".as_slice());
        newest["releaseType"] = serde_json::json!(1);
        newest.as_object_mut().unwrap().remove("downloadUrl");
        let project = |link: Option<&str>| {
            let mut project = serde_json::json!({"data": {
                "id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
                "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
            }});
            if let Some(link) = link {
                project["data"]["links"] = serde_json::json!({"websiteUrl": link});
            }
            project
        };
        let fallback = "https://www.curseforge.com/projects/456";
        let runtime = c8_runtime();
        for (label, link, expected) in [
            ("missing", None, fallback),
            ("http", Some("http://www.curseforge.com/minecraft/mc-mods/x"), fallback),
            (
                "userinfo",
                Some("https://user@www.curseforge.com/minecraft/mc-mods/x"),
                fallback,
            ),
            (
                "valid",
                Some("https://www.curseforge.com/minecraft/mc-mods/x"),
                "https://www.curseforge.com/minecraft/mc-mods/x",
            ),
        ] {
            let api = RangeServer::new(vec![
                c8_fingerprint_answer(current.clone()),
                c8_listed(project(link)),
                json(serde_json::json!({"data": [current_page.clone(), newest.clone()]})),
            ]);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let (rows, skipped, _) = runtime
                .block_on(crate::curseforge::curseforge_updates(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    &HashSet::new(),
                ))
                .unwrap();
            assert!(!skipped, "{label}");
            assert_eq!(rows.len(), 1, "{label}");
            assert!(rows[0].manual_only, "{label}");
            assert_eq!(rows[0].project_url.as_deref(), Some(expected), "{label}");
            drop(endpoints);
        }
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn a_curseforge_page_limit_keeps_other_projects_updates() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let local = |name: &str, project: u64, id: u64| {
            let bytes = name.as_bytes();
            fs::write(directory.join(name), bytes).unwrap();
            let mut file = c8_fingerprint_of(curseforge_file(id, name, 1, &cdn, bytes), bytes);
            file["modId"] = project.into();
            serde_json::json!({"id": project, "file": file})
        };
        let project = |id: u64| serde_json::json!({
            "id": id, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
        });
        let mut answers = vec![
            json(serde_json::json!({"data": {"exactMatches": [local("a.jar", 456, 1), local("b.jar", 789, 2)]}})),
            json(serde_json::json!({"data": [project(456), project(789)]})),
        ];
        for page in 0..10 {
            let files: Vec<_> = (0..50).map(|index| {
                let mut beta = curseforge_file(100 + page * 50 + index, "beta.jar", 3, &cdn, b"beta");
                beta["releaseType"] = 2.into();
                beta
            }).collect();
            answers.push(json(serde_json::json!({"data": files, "pagination": {"totalCount": 502}})));
        }
        let mut release = curseforge_file(901, "release.jar", 2, &cdn, b"release");
        release["modId"] = 789.into();
        release["releaseType"] = 1.into();
        answers.push(json(serde_json::json!({"data": [release]})));
        let api = RangeServer::new(answers);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let result = c8_runtime().block_on(crate::curseforge::curseforge_updates(
            &state, &directory, "1.21.1", Some("fabric"), ResourceKind::Mod, "mod", &HashSet::new(),
        ));
        let (rows, skipped, incomplete, error) = curseforge_part(result).unwrap();
        assert!(incomplete && !skipped && error.is_none(), "{error:?}");
        assert_eq!(rows.iter().map(|row| row.new_file_id).collect::<Vec<_>>(), [Some(901)]);
        assert_eq!(api.count(), 13);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_release_on_a_later_file_page_is_offered() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"paged update fixture".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(curseforge_file(9000, "a.jar", 1, &cdn, bytes), bytes);
        let current_page = curseforge_file(9000, "a.jar", 1, &cdn, bytes);
        let betas: Vec<_> = (0..50_u64)
            .map(|index| {
                let mut beta = curseforge_file(
                    9100 + index,
                    &format!("beta-{index}.jar"),
                    10,
                    &cdn,
                    b"beta release".as_slice(),
                );
                beta["releaseType"] = serde_json::json!(2);
                beta
            })
            .collect();
        let mut release = curseforge_file(9200, "release.jar", 2, &cdn, b"release file".as_slice());
        release["releaseType"] = serde_json::json!(1);
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            c8_project_list(),
            json(serde_json::json!({"data": betas})),
            json(serde_json::json!({"data": [release, current_page]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = c8_runtime()
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].new_file_id, Some(9200));
        assert!(
            api.header(2, ":path")
                .as_deref()
                .is_some_and(|path| path.contains("index=0")),
            "{:?}",
            api.header(2, ":path")
        );
        assert!(
            api.header(3, ":path")
                .as_deref()
                .is_some_and(|path| path.contains("index=50")),
            "{:?}",
            api.header(3, ":path")
        );
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_retry_classes_and_retry_after_on_5xx() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a.jar"), b"retry fixture").unwrap();
        let cdn = RangeServer::new(Vec::new());
        let runtime = c8_runtime();
        let run_check = |api: &RangeServer| {
            let _endpoints = Endpoints::set(&state, api, &cdn);
            runtime.block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
        };

        for (status, label) in [(403_u16, "拒绝访问"), (404, "不存在")] {
            let api = RangeServer::new(vec![Scripted::status(status)]);
            let error = c8_expect_error(run_check(&api), "a final CurseForge error");
            assert!(error.contains(label), "{status}: {error}");
            assert_eq!(api.count(), 1, "HTTP {status} is not retried");
        }

        let api = RangeServer::new((0..4).map(|_| Scripted::status(503)).collect());
        let error = c8_expect_error(run_check(&api), "four 503 answers");
        assert!(error.contains("HTTP 503"), "{error}");
        assert_eq!(api.count(), 4, "the first request and three retries");

        let api = RangeServer::new(vec![
            Scripted::status(503).with_headers(vec![("Retry-After", "5".into())]),
            json(serde_json::json!({"data": {"exactMatches": []}})),
        ]);
        // Five seconds: without Retry-After the wait is 500 ms, and the pacer
        // shared with the other tests cannot add three and a half seconds.
        let started = std::time::Instant::now();
        let (rows, skipped, _) = run_check(&api).unwrap();
        assert!(rows.is_empty());
        assert!(!skipped);
        assert!(
            started.elapsed() >= Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(api.count(), 2);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_uncached_requests_are_paced() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let first_bytes = b"paced first".as_slice();
        let second_bytes = b"paced second".as_slice();
        fs::write(directory.join("a.jar"), first_bytes).unwrap();
        fs::write(directory.join("b.jar"), second_bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let first = c8_fingerprint_of(
            curseforge_file(10000, "a.jar", 1, &cdn, first_bytes),
            first_bytes,
        );
        let mut second = c8_fingerprint_of(
            curseforge_file(10001, "b.jar", 1, &cdn, second_bytes),
            second_bytes,
        );
        second["modId"] = serde_json::json!(789);
        let current_page = curseforge_file(10000, "a.jar", 1, &cdn, first_bytes);
        let projects = serde_json::json!({"data": [
            {"id": 456, "gameId": 432, "name": "Fixture", "slug": "fixture", "summary": "Fixture",
                "classId": 6, "downloadCount": 0.0, "authors": []},
            {"id": 789, "gameId": 432, "name": "Other", "slug": "other", "summary": "Other",
                "classId": 6, "downloadCount": 0.0, "authors": []},
        ]});
        // Fingerprints, the project batch, then one file page per mod.
        let api = RangeServer::new(vec![
            json(serde_json::json!({"data": {"exactMatches": [
                {"id": 456, "file": first},
                {"id": 789, "file": second},
            ]}})),
            json(projects),
            json(serde_json::json!({"data": [current_page]})),
            json(serde_json::json!({"data": []})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let started = std::time::Instant::now();
        let (rows, skipped, _) = c8_runtime()
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        let elapsed = started.elapsed();
        assert!(!skipped);
        assert!(rows.is_empty());
        assert_eq!(api.count(), 4, "four uncached requests");
        assert!(
            elapsed >= Duration::from_millis(750),
            "four requests must be paced over at least 750 ms: {elapsed:?}"
        );
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_modrinth_identified_files_are_skipped_by_curseforge() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"modrinth identified local file".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let version = modrinth_version("identified", 1, &cdn, bytes);
        let hash = format!("{:x}", sha2::Sha512::digest(bytes));
        let mut by_hash = serde_json::Map::new();
        by_hash.insert(hash, version.clone());
        let api = RangeServer::new(vec![
            json(serde_json::Value::Object(by_hash)),
            json(serde_json::json!([version])),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let (rows, identified, modrinth_error) = runtime
            .block_on(resource_transactions::updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
            ))
            .unwrap();
        assert!(rows.is_empty() && modrinth_error.is_none());
        assert_eq!(
            identified,
            ["a.jar".to_owned()].into_iter().collect::<HashSet<_>>()
        );
        assert_eq!(
            api.header(0, ":path").as_deref(),
            Some("/version_files"),
            "Modrinth identifies the local SHA-512"
        );
        assert_eq!(api.count(), 2);
        drop(endpoints);

        let curseforge = RangeServer::new(vec![Scripted::status(403)]);
        let _endpoints = Endpoints::set(&state, &curseforge, &cdn);
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &identified,
            ))
            .unwrap();
        assert!(rows.is_empty());
        assert!(!skipped);
        assert_eq!(
            curseforge.count(),
            0,
            "a file Modrinth identified is never sent to CurseForge"
        );
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_cancel_drops_a_stalled_curseforge_request_at_once() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"stalled request fixture".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(curseforge_file(11000, "a.jar", 1, &cdn, bytes), bytes);
        let runtime = c8_runtime();
        // The check stalls at each of its requests in turn: (answers, requests seen).
        for (label, script, stalled_at) in [
            ("the fingerprint request", vec![Scripted::silent()], 1),
            (
                "a retry wait",
                vec![
                    Scripted::status(503).with_headers(vec![("Retry-After", "10".into())]),
                    Scripted::silent(),
                ],
                1,
            ),
            ("the project batch", vec![c8_fingerprint_answer(current.clone()), Scripted::silent()], 2),
            (
                "a file page",
                vec![c8_fingerprint_answer(current.clone()), c8_project_list(), Scripted::silent()],
                3,
            ),
        ] {
            let api = RangeServer::new(script);
            let endpoints = Endpoints::set(&state, &api, &cdn);
            let task = state.control.begin("resource-check", "fabric-test", "检查资源更新").unwrap();
            let skip = HashSet::new();
            // Timed from the cancel: other tests share the process-wide pacer.
            let (result, cancelled) = runtime.block_on(async {
                let check = crate::curseforge::curseforge_updates(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    &skip,
                );
                let cancel = async {
                    // A build that stops before the stall fails below instead of hanging here
                    // (the pacer is shared with every other test, so reaching it can be slow).
                    let deadline = std::time::Instant::now() + Duration::from_secs(60);
                    while api.count() < stalled_at && std::time::Instant::now() < deadline {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    state.control.cancel(&task);
                    std::time::Instant::now()
                };
                futures_util::future::join(check, cancel).await
            });
            let elapsed = cancelled.elapsed();
            assert_eq!(result.map(|_| ()).unwrap_err(), CANCELLED, "{label}");
            assert!(elapsed < Duration::from_secs(2), "{label}: the cancel waited {elapsed:?}");
            assert_eq!(api.count(), stalled_at, "{label}: nothing is sent after the cancel");
            state.control.finish(&task, Some(CANCELLED));
            drop(endpoints);
        }

        // Updating one file stalls at the project request, then at the download.
        let stalled_cdn = RangeServer::new(vec![Scripted::silent()]);
        let new_file = curseforge_file(11001, "a-new.jar", 2, &stalled_cdn, b"stalled new file".as_slice());
        for (label, script, cdn) in [
            ("the project request", vec![c8_fingerprint_answer(current.clone()), Scripted::silent()], &cdn),
            (
                "the file download",
                vec![
                    c8_fingerprint_answer(current.clone()),
                    curseforge_project(),
                    json(serde_json::json!({"data": new_file})),
                ],
                &stalled_cdn,
            ),
        ] {
            let api = RangeServer::new(script);
            let endpoints = Endpoints::set(&state, &api, cdn);
            let before = c8_snapshot(&directory);
            let task = state.control.begin("resource-update", "a.jar", "更新资源及必需前置").unwrap();
            let (result, cancelled) = runtime.block_on(async {
                let update = crate::curseforge::update_one(
                    &state,
                    &directory,
                    "1.21.1",
                    Some("fabric"),
                    Some("fabric"),
                    ResourceKind::Mod,
                    "mod",
                    "a.jar",
                    11001,
                );
                let cancel = async {
                    let deadline = std::time::Instant::now() + Duration::from_secs(60);
                    while (api.count() < 2 || (std::ptr::eq(cdn, &stalled_cdn) && cdn.count() == 0))
                        && std::time::Instant::now() < deadline
                    {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    state.control.cancel(&task);
                    std::time::Instant::now()
                };
                futures_util::future::join(update, cancel).await
            });
            let error = c8_expect_error(result, label);
            assert_eq!(error.code, "download.cancelled", "{label}: {error:?}");
            assert!(cancelled.elapsed() < Duration::from_secs(2), "{label}: {:?}", cancelled.elapsed());
            assert_eq!(c8_snapshot(&directory), before, "{label}");
            assert!(journals(&state).is_empty(), "{label}");
            state.control.finish(&task, Some(CANCELLED));
            drop(endpoints);
        }
        assert_eq!(stalled_cdn.count(), 1, "the download was reached once");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_retry_waits_until_an_http_date_retry_after() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("a.jar"), b"dated retry fixture").unwrap();
        let cdn = RangeServer::new(Vec::new());
        // Timed from before the date is made; the date is more than four whole
        // seconds ahead once its seconds are cut off. Without the date the wait
        // is 500 ms, and the shared pacer cannot add three and a half seconds.
        let started = std::time::Instant::now();
        let date = (chrono::Utc::now() + chrono::Duration::seconds(5))
            .format("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        let api = RangeServer::new(vec![
            Scripted::status(503).with_headers(vec![("Retry-After", date.clone())]),
            json(serde_json::json!({"data": {"exactMatches": []}})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = c8_runtime()
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(rows.is_empty() && !skipped);
        assert_eq!(api.count(), 2);
        assert!(
            started.elapsed() >= Duration::from_secs(4),
            "Retry-After {date} was not honoured: {:?}",
            started.elapsed()
        );
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_removed_project_or_file_list_skips_only_that_file() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let local = |name: &str, mod_id: u64, file_id: u64| {
            let bytes = format!("{name} removed project fixture").into_bytes();
            fs::write(directory.join(name), &bytes).unwrap();
            let mut file = c8_fingerprint_of(curseforge_file(file_id, name, 1, &cdn, &bytes), &bytes);
            file["modId"] = serde_json::json!(mod_id);
            file
        };
        // a.jar: its file list is gone (404); b.jar: CurseForge no longer returns
        // its project; c.jar: a normal update.
        let a = local("a.jar", 456, 12000);
        let b = local("b.jar", 789, 12100);
        let c = local("c.jar", 321, 12200);
        let fingerprints = json(serde_json::json!({"data": {"exactMatches": [
            {"id": 456, "file": a}, {"id": 789, "file": b}, {"id": 321, "file": c},
        ]}}));
        let project = |id: u64| serde_json::json!({
            "id": id, "gameId": 432, "name": format!("Fixture {id}"), "slug": "fixture", "summary": "Fixture",
            "classId": 6, "downloadCount": 0.0, "authors": [], "allowModDistribution": true
        });
        let mut release = curseforge_file(12201, "c-new.jar", 2, &cdn, b"c release".as_slice());
        release["modId"] = serde_json::json!(321);
        release["releaseType"] = serde_json::json!(1);
        let api = RangeServer::new(vec![
            fingerprints,
            json(serde_json::json!({"data": [project(456), project(321)]})),
            Scripted::status(404),
            json(serde_json::json!({"data": [release]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(!skipped);
        assert_eq!(rows.len(), 1, "only c.jar has an update");
        assert_eq!(rows[0].file_name, "c.jar");
        assert_eq!(rows[0].new_file_id, Some(12201));
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"), "one batch for all three projects");
        assert!(api.header(2, ":path").is_some_and(|path| path.starts_with("/mods/456/files")));
        assert!(api.header(3, ":path").is_some_and(|path| path.starts_with("/mods/321/files")));
        assert_eq!(api.count(), 4, "no request for the project CurseForge did not return");
        drop(endpoints);

        // A service failure is not one file's problem: the CurseForge part fails.
        fs::remove_file(directory.join("b.jar")).unwrap();
        fs::remove_file(directory.join("c.jar")).unwrap();
        let a = local("a.jar", 456, 12000);
        let mut answers = vec![
            json(serde_json::json!({"data": {"exactMatches": [{"id": 456, "file": a}]}})),
            json(serde_json::json!({"data": [project(456)]})),
        ];
        answers.extend((0..4).map(|_| Scripted::status(500)));
        let api = RangeServer::new(answers);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = c8_expect_error(
            runtime.block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            )),
            "a file list that keeps failing",
        );
        assert!(error.contains("HTTP 500"), "{error}");
        assert_eq!(api.count(), 6);
        drop(_endpoints);

        // A 404 for the whole project batch skips those projects, it does not end the check.
        let a = local("a.jar", 456, 12000);
        let api = RangeServer::new(vec![
            json(serde_json::json!({"data": {"exactMatches": [{"id": 456, "file": a}]}})),
            Scripted::status(404),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, skipped, _) = runtime
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert!(rows.is_empty() && !skipped);
        assert_eq!(api.header(1, ":path").as_deref(), Some("/mods"));
        assert_eq!(api.count(), 2);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_a_download_address_off_the_cdn_makes_a_manual_row() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = b"off cdn fixture".as_slice();
        fs::write(directory.join("a.jar"), bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let current = c8_fingerprint_of(curseforge_file(13000, "a.jar", 1, &cdn, bytes), bytes);
        let mut newest = curseforge_file(13001, "a-new.jar", 2, &cdn, b"off cdn release".as_slice());
        newest["releaseType"] = serde_json::json!(1);
        newest["downloadUrl"] = serde_json::json!("https://files.example.invalid/a-new.jar");
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current.clone()),
            c8_project_list(),
            json(serde_json::json!({"data": [current, newest]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let (rows, _, _) = c8_runtime()
            .block_on(crate::curseforge::curseforge_updates(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                &HashSet::new(),
            ))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].manual_only, "a download the launcher would refuse is offered as a manual download");
        assert_eq!(rows[0].project_url.as_deref(), Some("https://www.curseforge.com/projects/456"));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_updating_a_file_that_is_gone_asks_nothing() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let api = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = c8_expect_error(
            c8_runtime().block_on(crate::curseforge::update_one(
                &state,
                &directory,
                "1.21.1",
                Some("fabric"),
                Some("fabric"),
                ResourceKind::Mod,
                "mod",
                "gone.jar",
                14001,
            )),
            "an update of a file that was moved away",
        );
        assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("待更新资源不存在")), "{error:?}");
        assert_eq!(api.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c8_reselecting_the_installed_file_installs_missing_dependencies_and_skips_when_none() {
        // 1) A dependency-free file already installed still short-circuits with 2 API calls.
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = c8_jar("example", "1");
        fs::write(directory.join("example-1.jar"), &bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let plain_file = curseforge_file(15000, "example-1.jar", 2, &cdn, &bytes);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": plain_file})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(15000));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert!(installed.update_id.is_none());
        assert!(installed.already_installed);
        assert_eq!(installed.warning.as_deref(), Some("资源已是选定版本。"));
        assert_eq!(api.count(), 2, "a dependency-free file already there makes no extra lookups");
        drop((endpoints, api, cdn));

        // 2) Re-installing a present root whose required dependency is missing
        // installs the missing dependency in one transaction without re-downloading the root.
        let dep_bytes = b"missing required dependency".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(dep_bytes, "\"d\"")]);
        let mut file = curseforge_file(15001, "example-1.jar", 2, &cdn, &bytes);
        file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let root_fp = c8_fingerprint_of(file.clone(), &bytes);
        let dep = curseforge_dependency_file(
            15002,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file})),
            curseforge_fingerprint_answer(456, root_fp),
            curseforge_project_for(789, "Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(15001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert!(installed.update_id.is_some());
        assert!(!installed.already_installed);
        assert_eq!(installed.dependency_count, 1);
        assert_eq!(cdn.count(), 1, "only the missing dependency is downloaded; the root is reused");
        assert_eq!(fs::read(directory.join("example-1.jar")).unwrap(), bytes);
        assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
        let found = journals(&state);
        assert_eq!(found.len(), 1);
        let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
        assert_eq!(journal["projects"], serde_json::json!(["cf:456", "cf:789"]));
        drop(state);
        cleanup_fixture(root);
    }

    /// Windows and macOS folders ignore case: `New.jar` is the selected `new.jar`.
    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn c8_a_file_whose_name_differs_only_in_case_is_the_selected_file() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let bytes = c8_jar("example", "1");
        fs::write(directory.join("New.jar"), &bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let file = curseforge_file(16001, "new.jar", 2, &cdn, &bytes);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "mod".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(16001),
                resource_version_id: None,
            },
        };
        let install = |file: &serde_json::Value| {
            let api = RangeServer::new(vec![curseforge_project(), json(serde_json::json!({"data": file}))]);
            let _endpoints = Endpoints::set(&state, &api, &cdn);
            let task = state.control.reserve_resource(request.clone()).unwrap();
            run(&state, &task, request.clone()).unwrap().installed().unwrap()
        };
        let installed = install(&file);
        assert!(installed.update_id.is_none(), "{:?}", installed.warning);
        assert_eq!(installed.warning.as_deref(), Some("资源已是选定版本。"));
        assert_eq!(fs::read(directory.join("New.jar")).unwrap(), bytes);
        assert!(journals(&state).is_empty());

        // With another enabled copy, only that copy moves aside; New.jar stays.
        let copy = c8_jar("example", "2");
        fs::write(directory.join("example-2.jar"), &copy).unwrap();
        let installed = install(&file);
        assert!(installed.update_id.is_some());
        let names: Vec<_> = c8_snapshot(&directory).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["New.jar"], "the selected file stays and the copy is set aside");
        assert_eq!(fs::read(directory.join("New.jar")).unwrap(), bytes);
        assert_eq!(cdn.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    // ---- CurseForge required dependencies ---------------------------------------

    #[test]
    fn c9_curseforge_required_dependency_is_installed_in_the_same_transaction() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"curseforge main mod".as_slice();
        let dep_bytes = b"curseforge required dependency".as_slice();
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(dep_bytes, "\"d\""),
        ]);
        let mut main = curseforge_file(20001, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let dep = curseforge_dependency_file(
            20002,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(20001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let (updates, snapshots) = std::sync::mpsc::channel();
        state.control.set_emitter(move |snapshot| {
            updates.send(serde_json::to_value(snapshot).unwrap()["tasks"][0].clone()).unwrap();
        });
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        state.control.unbind_events();
        let total = (main_bytes.len() + dep_bytes.len()) as u64;
        let rows: Vec<_> = snapshots.iter().skip_while(|row| row["stage"] != "resource-download").collect();
        assert_eq!(rows.first().unwrap()["bytesCompleted"], 0);
        assert_eq!(rows.last().unwrap()["bytesCompleted"], total);
        assert!(rows.iter().all(|row| row["total"] == 2 && row["bytesTotal"] == total));
        assert!(rows.iter().any(|row| row["completed"] == 1 && row["bytesCompleted"] == main_bytes.len()));
        assert!(rows.windows(2).all(|w| w[0]["bytesCompleted"].as_u64() <= w[1]["bytesCompleted"].as_u64()));
        assert_eq!(installed.file_name, "main.jar");
        assert!(installed.update_id.is_some());
        assert!(
            installed
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains("1 个必需前置")),
            "{:?}",
            installed.warning
        );
        assert_eq!(fs::read(mods(&state).join("main.jar")).unwrap(), main_bytes);
        assert_eq!(
            fs::read(mods(&state).join("dependency.jar")).unwrap(),
            dep_bytes
        );
        assert_eq!(cdn.count(), 2, "the main file and its dependency are downloaded");
        let found = journals(&state);
        assert_eq!(found.len(), 1, "{found:?}");
        let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
        assert_eq!(journal["projects"], serde_json::json!(["cf:456", "cf:789"]));
        assert_eq!(task_row(&state, &task).status, "completed");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_two_level_required_dependency_chain_is_installed() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"chain main".as_slice();
        let first_bytes = b"chain first dependency".as_slice();
        let second_bytes = b"chain second dependency".as_slice();
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(first_bytes, "\"f\""),
            Scripted::ok(second_bytes, "\"s\""),
        ]);
        let mut main = curseforge_file(21001, "main.jar", 3, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let first = curseforge_dependency_file(
            21002,
            789,
            "first.jar",
            2,
            &cdn,
            first_bytes,
            serde_json::json!([curseforge_dependency(790, 3)]),
        );
        let second = curseforge_dependency_file(
            21003,
            790,
            "second.jar",
            1,
            &cdn,
            second_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "First"),
            json(serde_json::json!({"data": [first]})),
            curseforge_project_for(790, "Second"),
            json(serde_json::json!({"data": [second]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(21001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert!(
            installed
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains("2 个必需前置")),
            "{:?}",
            installed.warning
        );
        for (name, bytes) in [
            ("main.jar", main_bytes),
            ("first.jar", first_bytes),
            ("second.jar", second_bytes),
        ] {
            assert_eq!(fs::read(mods(&state).join(name)).unwrap(), bytes, "{name}");
        }
        let found = journals(&state);
        assert_eq!(found.len(), 1, "{found:?}");
        let journal: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
        assert_eq!(
            journal["projects"],
            serde_json::json!(["cf:456", "cf:789", "cf:790"])
        );
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_dependency_cycle_writes_nothing() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"cycle main".as_slice();
        let dep_bytes = b"cycle dependency".as_slice();
        let cdn = RangeServer::new(Vec::new());
        let mut main = curseforge_file(22001, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let dep = curseforge_dependency_file(
            22002,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([curseforge_dependency(456, 3)]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(22001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyCycle", "{error:?}");
        assert!(
            error.detail.as_deref().is_some_and(|detail| detail.contains("循环依赖")),
            "{error:?}"
        );
        assert!(
            error.params["project"] == "Fixture" || error.params["project"] == "Dependency",
            "{error:?}"
        );
        assert_eq!(cdn.count(), 0, "a cycle is refused before any download");
        assert!(!mods(&state).exists(), "the live folder is not created");
        assert!(journals(&state).is_empty());
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_already_installed_dependency_is_skipped() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let dep_bytes = b"already installed dependency".as_slice();
        fs::write(directory.join("dependency.jar"), dep_bytes).unwrap();
        let main_bytes = b"main with installed dependency".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(main_bytes, "\"m\"")]);
        let mut main = curseforge_file(23001, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let dep = c8_fingerprint_of(
            curseforge_dependency_file(
                23002,
                789,
                "dependency.jar",
                1,
                &cdn,
                dep_bytes,
                serde_json::json!([]),
            ),
            dep_bytes,
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_fingerprint_answer(789, dep),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(23001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "main.jar");
        assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
        assert_eq!(cdn.count(), 1, "the installed dependency is not downloaded again");
        assert_eq!(api.count(), 3);
        assert!(
            api.header(2, ":path").as_deref() == Some("/fingerprints/432"),
            "{:?}",
            api.header(2, ":path")
        );
        assert!(
            !(0..api.count()).any(|index| api
                .header(index, ":path")
                .is_some_and(|path| path.starts_with("/mods/789"))),
            "a dependency already installed is not looked up"
        );
        let journal: serde_json::Value =
            serde_json::from_str(&journals(&state)[0]).unwrap();
        assert_eq!(journal["projects"], serde_json::json!(["cf:456", "cf:789"]));
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_optional_dependency_is_never_installed() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"optional dependency main".as_slice();
        let dep_bytes = b"required dependency".as_slice();
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(dep_bytes, "\"d\""),
        ]);
        let mut main = curseforge_file(24001, "main.jar", 3, &cdn, main_bytes);
        // Relation types: 1 EmbeddedLibrary, 2 OptionalDependency, 3 RequiredDependency,
        // 4 Tool, 6 Include. Only 3 may be resolved and installed.
        main["dependencies"] = serde_json::json!([
            curseforge_dependency(789, 3),
            curseforge_dependency(790, 2),
            curseforge_dependency(791, 1),
            curseforge_dependency(792, 4),
            curseforge_dependency(793, 6),
        ]);
        let dep = curseforge_dependency_file(
            24002,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Required"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(24001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.dependency_count, 1);
        assert_eq!(fs::read(mods(&state).join("dependency.jar")).unwrap(), dep_bytes);
        for skipped in [790, 791, 792, 793] {
            let prefix = format!("/mods/{skipped}");
            assert!(
                !(0..api.count()).any(|index| api
                    .header(index, ":path")
                    .is_some_and(|path| path.starts_with(&prefix))),
                "non-required relation project {skipped} must never be resolved"
            );
        }
        assert_eq!(cdn.count(), 2);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_dependency_prefers_a_release_over_a_newer_beta() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"release preference main".as_slice();
        let release_bytes = b"older release dependency".as_slice();
        let beta_bytes = b"newer beta dependency".as_slice();
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(release_bytes, "\"r\""),
        ]);
        let mut main = curseforge_file(24501, "main.jar", 3, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let mut beta = curseforge_dependency_file(
            24502,
            789,
            "dependency-beta.jar",
            3,
            &cdn,
            beta_bytes,
            serde_json::json!([]),
        );
        beta["releaseType"] = serde_json::json!(2);
        let release = curseforge_dependency_file(
            24503,
            789,
            "dependency-release.jar",
            1,
            &cdn,
            release_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Dependency"),
            json(serde_json::json!({"data": [beta, release]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(24501));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(
            fs::read(mods(&state).join("dependency-release.jar")).unwrap(),
            release_bytes,
            "a release wins even when a newer beta is listed first"
        );
        assert!(!mods(&state).join("dependency-beta.jar").exists());
        assert_eq!(cdn.count(), 2);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_incompatible_project_refuses_before_writing() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let incompatible_bytes = b"enabled incompatible project".as_slice();
        fs::write(directory.join("incompatible.jar"), incompatible_bytes).unwrap();
        let main_bytes = b"main with incompatible dependency".as_slice();
        let cdn = RangeServer::new(Vec::new());
        let mut main = curseforge_file(25001, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(999, 5)]);
        let incompatible = c8_fingerprint_of(
            curseforge_dependency_file(
                25002,
                999,
                "incompatible.jar",
                1,
                &cdn,
                incompatible_bytes,
                serde_json::json!([]),
            ),
            incompatible_bytes,
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main.clone()})),
            curseforge_fingerprint_answer(999, incompatible.clone()),
            curseforge_project_for(999, "Incompatible Mod"),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(25001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request.clone()).err().unwrap();
        assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
        assert_eq!(
            error.params["project"],
            "Incompatible Mod (incompatible.jar)",
            "incompatible refusal must name the project, not a raw id"
        );
        assert_eq!(cdn.count(), 0);
        assert_eq!(
            fs::read(directory.join("incompatible.jar")).unwrap(),
            incompatible_bytes
        );
        assert!(!directory.join("main.jar").exists());
        assert!(journals(&state).is_empty());
        drop((endpoints, api));

        // Even when the project lookup returns 404, fall back to the local filename (not bare id).
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_fingerprint_answer(999, incompatible),
            Scripted::status(404),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
        assert_eq!(error.params["project"], "incompatible.jar");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_restricted_dependency_stops_with_manual_download() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"main with restricted dependency".as_slice();
        let dep_bytes = b"restricted dependency".as_slice();
        let cdn = RangeServer::new(Vec::new());
        let mut main = curseforge_file(26001, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let mut dep = curseforge_dependency_file(
            26002,
            789,
            "dependency-1.2.3.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        dep.as_object_mut().unwrap().remove("downloadUrl");
        let dep_project = json(serde_json::json!({"data": {
            "id": 789, "gameId": 432, "name": "Restricted Dependency", "slug": "restricted-dep",
            "summary": "Restricted", "classId": 6, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": false,
            "links": {"websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/restricted-dep"}
        }}));
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            dep_project,
            json(serde_json::json!({"data": [dep]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(26001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyManualDownload", "{error:?}");
        assert_eq!(error.params["name"], "Restricted Dependency");
        assert_eq!(error.params["file"], "dependency-1.2.3.jar");
        assert_eq!(error.params["folder"], "mods");
        assert_eq!(
            error.params["url"],
            "https://www.curseforge.com/minecraft/mc-mods/restricted-dep"
        );
        assert_eq!(cdn.count(), 0);
        assert!(!mods(&state).exists());
        assert!(journals(&state).is_empty());
        drop((endpoints, api));

        // Same-class resource-pack dependency reports folder = "resourcepacks" and
        // rejects an untrusted websiteUrl (bare curseforge.com without www.).
        let pack_main_bytes = b"pack main".as_slice();
        let pack_dep_bytes = b"pack restricted dep".as_slice();
        let mut pack_main = curseforge_file(26101, "pack-main.zip", 2, &cdn, pack_main_bytes);
        pack_main["gameVersions"] = serde_json::json!(["1.21.1"]);
        pack_main["dependencies"] = serde_json::json!([curseforge_dependency(790, 3)]);
        let mut pack_dep = curseforge_dependency_file(
            26102,
            790,
            "pack-dep-2.0.zip",
            1,
            &cdn,
            pack_dep_bytes,
            serde_json::json!([]),
        );
        pack_dep["gameVersions"] = serde_json::json!(["1.21.1"]);
        pack_dep.as_object_mut().unwrap().remove("downloadUrl");
        let pack_root_project = json(serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Pack Root", "slug": "pack-root",
            "summary": "Pack", "classId": 12, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": true
        }}));
        let pack_dep_project = json(serde_json::json!({"data": {
            "id": 790, "gameId": 432, "name": "Restricted Pack Dep", "slug": "pack-dep",
            "summary": "Pack Dep", "classId": 12, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": false,
            "links": {"websiteUrl": "https://curseforge.com/minecraft/texture-packs/pack-dep"}
        }}));
        let api = RangeServer::new(vec![
            pack_root_project,
            json(serde_json::json!({"data": pack_main})),
            pack_dep_project,
            json(serde_json::json!({"data": [pack_dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "resourcepack".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(26101),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyManualDownload", "{error:?}");
        assert_eq!(error.params["name"], "Restricted Pack Dep");
        assert_eq!(error.params["file"], "pack-dep-2.0.zip");
        assert_eq!(error.params["folder"], "resourcepacks");
        assert_eq!(
            error.params["url"],
            "https://www.curseforge.com/projects/790",
            "only https://www.curseforge.com links are trusted"
        );
        assert_eq!(cdn.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_failing_dependency_download_rolls_back_the_main_file() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"main downloaded before the failing dependency".as_slice();
        let dep_bytes = b"dependency that cannot be downloaded".as_slice();
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::status(404),
        ]);
        let mut main = curseforge_file(27001, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let dep = curseforge_dependency_file(
            27002,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Failing Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(27001));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert!(
            error
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("HTTP 404")),
            "{error:?}"
        );
        assert_eq!(cdn.count(), 2, "the main file was attempted before the dependency failed");
        assert!(!mods(&state).join("main.jar").exists(), "the main file is rolled back");
        assert!(!mods(&state).join("dependency.jar").exists());
        assert!(journals(&state).is_empty(), "no journal for a discarded stage");
        assert_eq!(task_row(&state, &task).status, "failed");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_cross_category_resourcepack_installs_when_required_mod_is_enabled() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let mods_dir = mods(&state);
        let packs_dir = resource_target(&state, "fabric-test", None, ResourceKind::ResourcePack)
            .unwrap()
            .directory;
        fs::create_dir_all(&mods_dir).unwrap();
        let emf_bytes = b"entity model features mod jar".as_slice();
        fs::write(mods_dir.join("emf.jar"), emf_bytes).unwrap();
        let pack_bytes = b"fresh animations resource pack zip".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(pack_bytes, "\"p\"")]);
        let pack_project = json(serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Fresh Animations", "slug": "fresh-animations",
            "summary": "Pack", "classId": 12, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": true
        }}));
        let mut pack_file = curseforge_file(29001, "fresh-animations.zip", 2, &cdn, pack_bytes);
        pack_file["gameVersions"] = serde_json::json!(["1.21.1"]);
        pack_file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let emf_file = c8_fingerprint_of(
            curseforge_dependency_file(
                29002,
                789,
                "emf.jar",
                1,
                &cdn,
                emf_bytes,
                serde_json::json!([]),
            ),
            emf_bytes,
        );
        let api = RangeServer::new(vec![
            pack_project,
            json(serde_json::json!({"data": pack_file})),
            curseforge_project_for(789, "Entity Model Features"),
            curseforge_fingerprint_answer(789, emf_file),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "resourcepack".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(29001),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "fresh-animations.zip");
        assert!(installed.update_id.is_some());
        assert_eq!(fs::read(packs_dir.join("fresh-animations.zip")).unwrap(), pack_bytes);
        assert!(
            !packs_dir.join("emf.jar").exists(),
            "cross-category mod dependency must never be written into resourcepacks/"
        );
        assert_eq!(fs::read(mods_dir.join("emf.jar")).unwrap(), emf_bytes);
        assert_eq!(cdn.count(), 1);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn a_curseforge_shader_refuses_an_incompatible_mod_that_is_enabled() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let mods_dir = mods(&state);
        let shaders_dir = resource_target(&state, "fabric-test", None, ResourceKind::Shader)
            .unwrap()
            .directory;
        fs::create_dir_all(&mods_dir).unwrap();
        let mod_bytes = b"enabled mod the shader conflicts with".as_slice();
        fs::write(mods_dir.join("incompatible.jar"), mod_bytes).unwrap();
        let shader_bytes = b"shader pack zip".as_slice();
        let cdn = RangeServer::new(vec![Scripted::ok(shader_bytes, "\"s\"")]);
        let shader_project = json(serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Shader", "slug": "shader",
            "summary": "Shader", "classId": 6552, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": true
        }}));
        let mut shader_file = curseforge_file(29051, "shader.zip", 2, &cdn, shader_bytes);
        shader_file["gameVersions"] = serde_json::json!(["1.21.1"]);
        shader_file["dependencies"] = serde_json::json!([curseforge_dependency(999, 5)]);
        let mod_file = c8_fingerprint_of(
            curseforge_dependency_file(29052, 999, "incompatible.jar", 1, &cdn, mod_bytes, serde_json::json!([])),
            mod_bytes,
        );
        let api = RangeServer::new(vec![
            shader_project,
            json(serde_json::json!({"data": shader_file})),
            curseforge_fingerprint_answer(999, mod_file),
            curseforge_project_for(999, "Incompatible Mod"),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "shader".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(29051),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyIncompatible", "{error:?}");
        assert_eq!(error.params["project"], "Incompatible Mod (incompatible.jar)");
        assert_eq!(cdn.count(), 0);
        assert!(!shaders_dir.join("shader.zip").exists());
        assert_eq!(fs::read(mods_dir.join("incompatible.jar")).unwrap(), mod_bytes);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_cross_category_dependency_refuses_when_missing_or_disabled() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let mods_dir = mods(&state);
        let packs_dir = resource_target(&state, "fabric-test", None, ResourceKind::ResourcePack)
            .unwrap()
            .directory;
        let shaders_dir = resource_target(&state, "fabric-test", None, ResourceKind::Shader)
            .unwrap()
            .directory;
        let cdn = RangeServer::new(Vec::new());
        let pack_bytes = b"fresh animations zip".as_slice();
        let pack_project = json(serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Fresh Animations", "slug": "fresh-animations",
            "summary": "Pack", "classId": 12, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": true
        }}));
        let mut pack_file = curseforge_file(29101, "fresh-animations.zip", 2, &cdn, pack_bytes);
        pack_file["gameVersions"] = serde_json::json!(["1.21.1"]);
        pack_file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);

        // 1) Required mod completely missing -> coded resource.dependencyInstallFirst before staging.
        let api = RangeServer::new(vec![
            pack_project.clone(),
            json(serde_json::json!({"data": pack_file.clone()})),
            curseforge_project_for(789, "Entity Model Features"),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "resourcepack".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(29101),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request.clone()).err().unwrap();
        assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
        assert_eq!(error.params["name"], "Entity Model Features");
        assert_eq!(cdn.count(), 0);
        assert!(!packs_dir.exists());
        drop((endpoints, api));

        // 2) Required mod exists only as .jar.disabled -> disabled files do NOT count!
        fs::create_dir_all(&mods_dir).unwrap();
        fs::write(mods_dir.join("emf.jar.disabled"), b"disabled emf").unwrap();
        let api = RangeServer::new(vec![
            pack_project,
            json(serde_json::json!({"data": pack_file})),
            curseforge_project_for(789, "Entity Model Features"),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
        assert_eq!(error.params["name"], "Entity Model Features");
        assert_eq!(cdn.count(), 0);
        assert!(!packs_dir.exists());
        drop((endpoints, api));

        // 3) Shader requiring a missing mod -> same coded refusal before staging.
        let shader_bytes = b"shader pack zip".as_slice();
        let shader_project = json(serde_json::json!({"data": {
            "id": 456, "gameId": 432, "name": "Complementary", "slug": "complementary",
            "summary": "Shader", "classId": 6552, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": true
        }}));
        let mut shader_file = curseforge_file(29102, "complementary.zip", 2, &cdn, shader_bytes);
        shader_file["gameVersions"] = serde_json::json!(["1.21.1"]);
        shader_file["dependencies"] = serde_json::json!([curseforge_dependency(790, 3)]);
        let api = RangeServer::new(vec![
            shader_project,
            json(serde_json::json!({"data": shader_file})),
            curseforge_project_for(790, "Iris Shaders"),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let shader_request = ResourceRequest {
            source: ResourceSource::Curseforge,
            project_id: "456".into(),
            resource_type: "shader".into(),
            target: ReservedTarget::Existing {
                version_id: "fabric-test".into(),
                instance_id: None,
                file_id: Some(29102),
                resource_version_id: None,
            },
        };
        let task = state.control.reserve_resource(shader_request.clone()).unwrap();
        let error = run(&state, &task, shader_request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
        assert_eq!(error.params["name"], "Iris Shaders");
        assert_eq!(cdn.count(), 0);
        assert!(!shaders_dir.exists());
        drop(state);
        cleanup_fixture(root);
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn c9_curseforge_case_only_name_root_with_installed_dependency_sets_aside_duplicate() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let root_bytes = c8_jar("example", "1");
        let dep_bytes = c8_jar("depmod", "1");
        fs::write(directory.join("New.jar"), &root_bytes).unwrap();
        fs::write(directory.join("dependency.jar"), &dep_bytes).unwrap();
        let cdn = RangeServer::new(Vec::new());
        let mut file = curseforge_file(16101, "new.jar", 2, &cdn, &root_bytes);
        file["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let root_fp = c8_fingerprint_of(file.clone(), &root_bytes);
        let dep_fp = c8_fingerprint_of(
            curseforge_dependency_file(
                16102,
                789,
                "dependency.jar",
                1,
                &cdn,
                &dep_bytes,
                serde_json::json!([]),
            ),
            &dep_bytes,
        );
        let request = curseforge_existing_request("456", Some(16101));

        // 1) Root + dependency already present and no duplicate copy -> no journal, already installed.
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file.clone()})),
            json(serde_json::json!({
                "data": {"exactMatches": [
                    {"id": 456, "file": root_fp.clone()},
                    {"id": 789, "file": dep_fp.clone()},
                ]}
            })),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request.clone()).unwrap().installed().unwrap();
        assert!(installed.update_id.is_none());
        assert!(installed.already_installed);
        assert!(journals(&state).is_empty());
        assert_eq!(cdn.count(), 0);
        drop((endpoints, api));

        // 2) Add another enabled copy of the same mod (also CurseForge-identified as another file
        // of project 456): root is NEVER marked keep, goes through download(SetAside), moves
        // example-2.jar aside, and keeps both New.jar and dependency.jar with 0 CDN calls.
        let copy_bytes = c8_jar("example", "2");
        fs::write(directory.join("example-2.jar"), &copy_bytes).unwrap();
        let old_copy_fp = c8_fingerprint_of(
            curseforge_file(16100, "example-2.jar", 1, &cdn, &copy_bytes),
            &copy_bytes,
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": file})),
            json(serde_json::json!({
                "data": {"exactMatches": [
                    {"id": 456, "file": old_copy_fp},
                    {"id": 456, "file": root_fp},
                    {"id": 789, "file": dep_fp},
                ]}
            })),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert!(installed.update_id.is_some());
        assert_eq!(
            installed.changed_count, 0,
            "reusing the root unchanged while only moving a duplicate aside writes 0 files"
        );
        assert!(
            installed
                .warning
                .as_deref()
                .is_some_and(|warning| warning.contains("example-2.jar")),
            "{:?}",
            installed.warning
        );
        let names: Vec<_> = c8_snapshot(&directory).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["New.jar", "dependency.jar"]);
        assert_eq!(fs::read(directory.join("New.jar")).unwrap(), root_bytes);
        assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
        assert_eq!(cdn.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_disabled_dependency_is_installed_and_disabled_incompatible_is_ignored() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let dep_bytes = b"disabled required dependency bytes".as_slice();
        let incompatible_bytes = b"disabled incompatible mod bytes".as_slice();
        let main_bytes = b"main with disabled dep and disabled incompatible".as_slice();
        // Both exist only as .jar.disabled!
        fs::write(directory.join("dependency.jar.disabled"), dep_bytes).unwrap();
        fs::write(directory.join("incompatible.jar.disabled"), incompatible_bytes).unwrap();
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(dep_bytes, "\"d\""),
        ]);
        let mut main = curseforge_file(29201, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([
            curseforge_dependency(789, 3),
            curseforge_dependency(999, 5),
        ]);
        let dep = curseforge_dependency_file(
            29202,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        // Because all local files are disabled, installed_dependencies skips fingerprinting them
        // (0 fingerprint calls) and resolves 789 from the API while ignoring disabled 999.
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(29201));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(api.count(), 4, "a disabled conflict needs no metadata lookup");
        assert_eq!(installed.file_name, "main.jar");
        assert_eq!(fs::read(directory.join("main.jar")).unwrap(), main_bytes);
        assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
        assert_eq!(cdn.count(), 2);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_unavailable_dependency_returns_coded_error_naming_project() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"main with unavailable dep".as_slice();
        let cdn = RangeServer::new(Vec::new());
        let mut main = curseforge_file(29301, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Forge Only Library"),
            json(serde_json::json!({"data": []})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(29301));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyUnavailable", "{error:?}");
        assert_eq!(error.params["name"], "Forge Only Library");
        assert_eq!(cdn.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_many_required_dependencies_stop_before_fetching() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"bundle mod with 80 required deps".as_slice();
        let cdn = RangeServer::new(Vec::new());
        let mut main = curseforge_file(29401, "bundle.jar", 2, &cdn, main_bytes);
        let deps: Vec<_> = (1000..1080)
            .map(|id| curseforge_dependency(id, 3))
            .collect();
        main["dependencies"] = serde_json::json!(deps);
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(29401));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyLimit", "{error:?}");
        assert_eq!(
            api.count(),
            2,
            "64-project cap must refuse before fetching any of the 80 dependencies"
        );
        assert_eq!(cdn.count(), 0);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_dependency_download_reports_byte_progress_mid_transfer() {
        // 1) One-go path (< 1 MiB): cut mid-stream and verify intermediate byte progress was recorded.
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"small main".as_slice();
        let small_dep_bytes: Vec<u8> = (0..256 * 1024).map(|index| (index % 251) as u8).collect();
        let cut = 64 * 1024;
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(&small_dep_bytes, "\"s\"").cut(cut),
        ]);
        let mut main = curseforge_file(29501, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let small_dep = curseforge_dependency_file(
            29502,
            789,
            "small-dep.jar",
            1,
            &cdn,
            &small_dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(789, "Small Dep"),
            json(serde_json::json!({"data": [small_dep]})),
        ]);
        let endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(29501));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        assert!(run(&state, &task, request).is_err());
        let row = task_row(&state, &task);
        assert!(
            row.bytes_completed > 0 && row.bytes_completed < small_dep_bytes.len() as u64,
            "expected mid-transfer byte progress on one-go download, got {}/{}",
            row.bytes_completed,
            row.bytes_total
        );
        assert_eq!(row.bytes_total, (main_bytes.len() + small_dep_bytes.len()) as u64);
        assert_eq!((row.completed, row.total), (1, 2));
        assert!(row.bytes_completed > main_bytes.len() as u64);
        drop((endpoints, api, cdn));

        // 2) Resumable part path (>= 1 MiB): cut mid-stream and verify Reporting emitted byte progress.
        let big_dep_bytes = c9_big_jar("bigdep", "1");
        let big_cut = 300 * 1024;
        let cdn = RangeServer::new(vec![
            Scripted::ok(main_bytes, "\"m\""),
            Scripted::ok(&big_dep_bytes, "\"b\"").cut(big_cut),
        ]);
        let mut main = curseforge_file(29601, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(790, 3)]);
        let big_dep = curseforge_dependency_file(
            29602,
            790,
            "big-dep.jar",
            1,
            &cdn,
            &big_dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_project_for(790, "Big Dep"),
            json(serde_json::json!({"data": [big_dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(29601));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        assert!(run(&state, &task, request).is_err());
        let row = task_row(&state, &task);
        assert!(
            row.bytes_completed > 0 && row.bytes_completed < big_dep_bytes.len() as u64,
            "expected mid-transfer byte progress on resumable part download, got {}/{}",
            row.bytes_completed,
            row.bytes_total
        );
        assert_eq!(row.bytes_total, (main_bytes.len() + big_dep_bytes.len()) as u64);
        assert_eq!((row.completed, row.total), (1, 2));
        assert!(row.bytes_completed > main_bytes.len() as u64);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_reused_root_with_missing_dependency_counts_only_written_files() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let main_bytes = b"already present root mod jar".as_slice();
        let dep_bytes = b"missing required dependency jar".as_slice();
        fs::write(directory.join("main.jar"), main_bytes).unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(dep_bytes, "\"d\"")]);
        let mut main = curseforge_file(29701, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(789, 3)]);
        let main_fp = c8_fingerprint_of(main.clone(), main_bytes);
        let dep = curseforge_dependency_file(
            29702,
            789,
            "dependency.jar",
            1,
            &cdn,
            dep_bytes,
            serde_json::json!([]),
        );
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            curseforge_fingerprint_answer(456, main_fp),
            curseforge_project_for(789, "Dependency"),
            json(serde_json::json!({"data": [dep]})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(29701));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "main.jar");
        assert!(!installed.already_installed);
        assert_eq!(installed.dependency_count, 1);
        assert_eq!(
            installed.changed_count, 1,
            "the reused unchanged root file must not be counted as added or updated"
        );
        assert_eq!(
            installed.warning.as_deref(),
            Some("已校验 1 个必需前置，本次新增或更新 1 个资源")
        );
        assert_eq!(cdn.count(), 1, "only the missing dependency is downloaded");
        let row = task_row(&state, &task);
        assert_eq!(serde_json::to_value(&row).unwrap()["networkBytes"], dep_bytes.len() as u64);
        let total = (main_bytes.len() + dep_bytes.len()) as u64;
        assert_eq!((row.completed, row.total), (2, 2));
        assert_eq!((row.bytes_completed, row.bytes_total), (total, total));
        assert_eq!(fs::read(directory.join("main.jar")).unwrap(), main_bytes);
        assert_eq!(fs::read(directory.join("dependency.jar")).unwrap(), dep_bytes);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_curseforge_unknown_class_dependency_is_check_only_and_refuses_install_first() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let main_bytes = b"main depending on unknown class project".as_slice();
        let cdn = RangeServer::new(Vec::new());
        let mut main = curseforge_file(29801, "main.jar", 2, &cdn, main_bytes);
        main["dependencies"] = serde_json::json!([curseforge_dependency(799, 3)]);
        let unknown_class_project = json(serde_json::json!({"data": {
            "id": 799, "gameId": 432, "name": "Unknown Category Dependency", "slug": "unknown-cat",
            "summary": "Unknown classId", "classId": null, "downloadCount": 0.0, "authors": [],
            "allowModDistribution": true
        }}));
        let api = RangeServer::new(vec![
            curseforge_project(),
            json(serde_json::json!({"data": main})),
            unknown_class_project,
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = curseforge_existing_request("456", Some(29801));
        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = run(&state, &task, request).err().unwrap();
        assert_eq!(error.code, "resource.dependencyInstallFirst", "{error:?}");
        assert_eq!(error.params["name"], "Unknown Category Dependency");
        assert!(
            error.params.get("folder").is_none(),
            "unknown class has no known target folder: {:?}",
            error.params
        );
        assert_eq!(
            api.count(),
            3,
            "unknown class_id must refuse check-only without fetching dependency files"
        );
        assert_eq!(cdn.count(), 0);
        assert!(!mods(&state).exists());
        assert!(journals(&state).is_empty());
        drop(state);
        cleanup_fixture(root);
    }

    // ---- C9: resource parts outside the staged copy ----------------------------

    const C9_MIB: usize = 1024 * 1024;

    /// A jar of more than 2 MiB declaring `mod_id` (stored, so it stays that
    /// large), so its download goes through a resumable part.
    fn c9_big_jar(mod_id: &str, version: &str) -> Vec<u8> {
        use std::io::Write;
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("fabric.mod.json", stored).unwrap();
        zip.write_all(format!(r#"{{"id":"{mod_id}","version":"{version}"}}"#).as_bytes()).unwrap();
        zip.start_file("data.bin", stored).unwrap();
        zip.write_all(&(0..2 * C9_MIB + 7).map(|index| (index * 31 % 251) as u8).collect::<Vec<_>>()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn c9_only_a_refusing_answer_ends_a_resource_download_at_once() {
        let failure = |status| match crate::parts::classify(status, None, 0, 10) {
            crate::parts::Reply::Fail(message) => message,
            other => panic!("{status}: {other:?}"),
        };
        for status in [400, 403, 404, 410] {
            assert!(refused(&failure(status)), "{status}");
        }
        for status in [408, 429, 500, 503] {
            assert!(!refused(&failure(status)), "{status}");
        }
        assert!(!refused(crate::parts::STALLED) && !refused(crate::parts::RANGE_MISMATCH));
    }

    /// Downloads a Modrinth file of more than 1 MiB from `cdn` into a fresh
    /// folder with its own parts folder (`parts`), as an install does.
    fn c9_download(
        root: &Path,
        label: &str,
        bytes: &[u8],
        cdn: &RangeServer,
        reuse: Option<&crate::parts::Reuse>,
    ) -> (Result<PathBuf, String>, PathBuf) {
        let state = LauncherState::test_fixture(root.join(format!("data-{label}")), Persisted::default(), crate::storage::test_client());
        let directory = root.join(format!("next-{label}"));
        let address: std::net::SocketAddr = cdn.address.parse().unwrap();
        let client = reqwest::Client::builder().no_proxy().resolve("cdn.modrinth.com", address).build().unwrap();
        let file = ResourceFile {
            filename: "big.jar".into(),
            url: c9_url(cdn),
            primary: true,
            size: bytes.len() as u64,
            hashes: FileHashes { sha512: format!("{:x}", Sha512::digest(bytes)) },
        };
        let result = c8_runtime().block_on(download_verified_progress(&state, &file, &directory, reuse, ResourceKind::Mod, client, None));
        (result, directory)
    }

    fn c9_url(cdn: &RangeServer) -> String {
        format!("http://cdn.modrinth.com:{}/data/big.jar", port(cdn))
    }

    fn c9_bytes() -> Vec<u8> {
        (0..2 * C9_MIB + 7).map(|index| (index * 7 % 251) as u8).collect()
    }

    #[test]
    fn modrinth_proxy_authentication_ends_small_and_resumable_downloads_immediately() {
        let (root, state) = resource_fixture();
        let parts = crate::parts::Reuse::new(crate::parts::PartStore::new(root.join("parts")));
        let runtime = c8_runtime();
        let mut outcomes = Vec::new();
        for tunnel in [true, false] {
            for size in [3, crate::parts::RESUME_MIN] {
                let proxy = RangeServer::repeating(vec![Scripted::status(407)]);
                let builder = reqwest::Client::builder();
                let (client, url) = if tunnel {
                    let tunnel = reqwest::Proxy::all(format!("http://{}", proxy.address)).unwrap();
                    (builder.proxy(tunnel), "https://cdn.modrinth.com/data/test.jar".to_owned())
                } else {
                    (builder.no_proxy().resolve("cdn.modrinth.com", proxy.address.parse().unwrap()), c9_url(&proxy))
                };
                let file = ResourceFile {
                    filename: "test.jar".into(), primary: true, url, size,
                    hashes: FileHashes { sha512: "a".repeat(128) },
                };
                let result = runtime.block_on(download_verified_progress(
                    &state, &file, &root.join("next"), Some(&parts), ResourceKind::Mod, client.build().unwrap(), None,
                ));
                outcomes.push((proxy.count(), result.unwrap_err()));
            }
        }
        drop(state);
        cleanup_fixture(root);
        assert_eq!(outcomes, vec![(1, "proxy.authentication".to_owned()); 4]);
    }

    #[test]
    fn modrinth_cooldown_applies_to_one_shot_and_resumable_requests() {
        let (root, state) = resource_fixture();
        let bytes = c9_bytes();
        let cdn = RangeServer::new(vec![
            Scripted::status(503).with_headers(vec![("Retry-After", "60".into())]),
            Scripted::ranged(&bytes, "\"unexpected\""),
        ]);
        let (first, _) = c9_download(&root, "small", &bytes[..20], &cdn, None);
        assert_eq!(first.unwrap_err(), MODRINTH_RATE_LIMITED);
        let parts = crate::parts::Reuse::new(crate::parts::PartStore::new(root.join("parts")));
        let (second, _) = c9_download(&root, "large", &bytes, &cdn, Some(&parts));
        assert_eq!(second.unwrap_err(), MODRINTH_RATE_LIMITED);
        assert_eq!(cdn.count(), 1);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_a_large_modrinth_file_retries_only_what_a_retry_can_change() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
        let bytes = c9_bytes();
        let store = |label: &str| crate::parts::PartStore::new(root.join(format!("parts-{label}")));
        let empty = |label: &str| c9_tree(&root.join(format!("parts-{label}"))).is_empty();

        // A 404 ends at once.
        let cdn = RangeServer::new(vec![Scripted::status(404), Scripted::ranged(&bytes, "\"a\"")]);
        let (result, _) = c9_download(&root, "404", &bytes, &cdn, Some(&crate::parts::Reuse::new(store("404"))));
        assert_eq!(result.unwrap_err(), "Modrinth 资源下载失败（HTTP 404）");
        assert_eq!(cdn.count(), 1);

        // A 5xx is tried three times.
        let cdn = RangeServer::new(vec![Scripted::status(503), Scripted::status(503), Scripted::status(503), Scripted::ranged(&bytes, "\"b\"")]);
        let (result, _) = c9_download(&root, "503", &bytes, &cdn, Some(&crate::parts::Reuse::new(store("503"))));
        assert_eq!(result.unwrap_err(), "Modrinth 资源下载失败（HTTP 503）");
        assert_eq!(cdn.count(), 3);

        // Tries that continue the part are free: four cuts, then the rest.
        let cut = 300 * 1024;
        let mut script = vec![Scripted::ok(&bytes, "\"c\"").cut(cut)];
        script.extend((0..3).map(|_| Scripted::ranged(&bytes, "\"c\"").cut(cut)));
        script.push(Scripted::ranged(&bytes, "\"c\""));
        let cdn = RangeServer::new(script);
        let (result, directory) = c9_download(&root, "cuts", &bytes, &cdn, Some(&crate::parts::Reuse::new(store("cuts"))));
        assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
        assert_eq!(cdn.count(), 5);
        assert_eq!(cdn.header(4, "range").as_deref(), Some(format!("bytes={}-", 4 * cut).as_str()));
        assert_eq!(c9_tree(&directory), ["big.jar"]);
        assert!(empty("cuts"));
        // Had the stage failed, the verified file goes back to its part, complete.
        let reuse = crate::parts::Reuse::new(store("kept"));
        let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"k\"")]);
        let (result, directory) = c9_download(&root, "kept", &bytes, &cdn, Some(&reuse));
        assert!(result.is_ok());
        reuse.restore();
        assert!(c9_tree(&directory).is_empty(), "{:?}", c9_tree(&directory));
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), bytes.len() as u64).unwrap();
        assert!(store("kept").open(&key, bytes.len() as u64).unwrap().unwrap().complete());

        // A declared size that disagrees with the metadata ends at once.
        let cdn = RangeServer::new(vec![Scripted::ok(&bytes[..bytes.len() - 1], "\"d\""), Scripted::ranged(&bytes, "\"d\"")]);
        let (result, _) = c9_download(&root, "size", &bytes, &cdn, Some(&crate::parts::Reuse::new(store("size"))));
        assert_eq!(result.unwrap_err(), crate::parts::SIZE_MISMATCH);
        assert_eq!(cdn.count(), 1);

        // So does a body longer than the file, and its bytes are not kept.
        let longer = [bytes.as_slice(), b"extra"].concat();
        let cdn = RangeServer::new(vec![Scripted::ok(&longer, "\"e\"").without_length(), Scripted::ranged(&bytes, "\"e\"")]);
        let (result, directory) = c9_download(&root, "overrun", &bytes, &cdn, Some(&crate::parts::Reuse::new(store("overrun"))));
        assert_eq!(result.unwrap_err(), crate::parts::OVERRUN);
        assert_eq!(cdn.count(), 1);
        assert!(empty("overrun"), "{:?}", c9_tree(&root.join("parts-overrun")));
        assert!(c9_tree(&directory).is_empty());

        // A connection the library reports in English gets the launcher's wording.
        let gone = RangeServer::new(Vec::new());
        let (result, _) = c9_download(&root, "gone", &bytes, &gone, Some(&crate::parts::Reuse::new(store("gone"))));
        let error = result.unwrap_err();
        assert!(!error.is_ascii() && error.starts_with("Modrinth "), "{error}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn c9_the_parts_folder_of_a_game_root_is_found_from_the_live_folder_and_remembered() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
        let game = root.join("game");
        fs::create_dir_all(game.join("versions/fabric-test/mods")).unwrap();
        let state = LauncherState::test_fixture(
            root.join("data"),
            Persisted {
                config: crate::models::Config { game_directory: game.to_string_lossy().into_owned(), ..Default::default() },
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        let tail = |path: &Path| path.components().rev().take(3).map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let store = resource_parts(&state, &game.join("versions/fabric-test/mods")).expect("inside the game root");
        assert_eq!(tail(store.root()), ["parts", ".launcher-temp", "game"]);
        // Cleaned at startup even when the game root is set elsewhere later.
        let swept: Vec<_> = crate::parts::startup_stores(&state.data_dir, None).iter().map(|store| store.root().to_path_buf()).collect();
        assert!(swept.contains(&store.root().to_path_buf()), "{swept:?}");
        // The data directory's own folder is swept anyway and is not recorded.
        let inside = resource_parts(&state, &root.join("data").join("mods")).expect("inside the data directory");
        assert_eq!(inside.root(), root.join("data").join(".launcher-temp").join("parts"));
        assert_eq!(crate::parts::startup_stores(&state.data_dir, None).len(), 3);
        let record = fs::read_to_string(root.join("data").join(".launcher-temp").join("part-folders.json")).unwrap();
        assert_eq!(serde_json::from_str::<Vec<PathBuf>>(&record).unwrap(), [store.root().to_path_buf()]);
        // Elsewhere: no part, the one-go download.
        assert!(resource_parts(&state, &root.join("elsewhere").join("mods")).is_none());
        drop(state);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn c9_a_part_that_cannot_be_had_again_ends_the_download_with_its_tries() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
        let bytes = c9_bytes();
        let size = bytes.len() as u64;
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), size).unwrap();
        let store = crate::parts::PartStore::new(root.join("parts"));
        // Bytes of the right length that fail the hash, as often as asked.
        let wrong: Vec<u8> = bytes.iter().map(|byte| byte ^ 0x5A).collect();
        let cdn = RangeServer::new((0..4).map(|_| Scripted::ok(&wrong, "\"g\"")).collect());
        // Once the first try threw its part away, another download takes it.
        let (taken, release) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let (taken_tx, taken_rx) = taken;
        let (release_tx, release_rx) = release;
        let other = {
            let (store, key, sent) = (store.clone(), key.clone(), cdn.sent.clone());
            std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                while sent.load(std::sync::atomic::Ordering::SeqCst) < size as usize && std::time::Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
                while std::time::Instant::now() < deadline {
                    if let Ok(Some(part)) = store.open(&key, size) {
                        taken_tx.send(()).unwrap();
                        let _ = release_rx.recv_timeout(Duration::from_secs(60));
                        drop(part);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        let (result, directory) = c9_download(&root, "taken", &bytes, &cdn, Some(&crate::parts::Reuse::new(store.clone())));
        assert!(taken_rx.recv_timeout(Duration::from_secs(1)).is_ok(), "the other download took the part");
        release_tx.send(()).unwrap();
        other.join().unwrap();
        assert_eq!(result.unwrap_err(), "资源 SHA-512 或大小校验失败，未安装该文件");
        assert_eq!(cdn.count(), 1, "no fresh round of tries after the part was taken");
        assert!(c9_tree(&directory).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn c9_a_resumed_part_that_fails_the_hash_is_thrown_away_and_downloaded_again() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
        let bytes = c9_bytes();
        let store = crate::parts::PartStore::new(root.join("parts"));
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), bytes.len() as u64).unwrap();
        let cdn = RangeServer::new(vec![Scripted::ranged(&bytes, "\"w\""), Scripted::ranged(&bytes, "\"w\"")]);
        // A part from this origin whose first MiB is wrong.
        let mut part = store.open(&key, bytes.len() as u64).unwrap().unwrap();
        let origin = crate::parts::origin(&reqwest::Url::parse(&c9_url(&cdn)).unwrap());
        part.restart(crate::parts::Validator { origin, etag: Some("\"w\"".into()), last_modified: None }).unwrap();
        part.append(&vec![0xAA; C9_MIB]).unwrap();
        part.sync().unwrap();
        drop(part);
        let (result, directory) = c9_download(&root, "wrong", &bytes, &cdn, Some(&crate::parts::Reuse::new(store.clone())));
        assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
        assert_eq!(cdn.header(0, "range").as_deref(), Some(format!("bytes={C9_MIB}-").as_str()), "the kept bytes were tried");
        assert_eq!(cdn.header(1, "range"), None, "then the whole file");
        assert_eq!(c9_tree(&directory), ["big.jar"]);
        assert!(c9_tree(&root.join("parts")).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn c9_a_part_that_cannot_be_used_means_the_one_go_download() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-tests").join(uuid::Uuid::new_v4().to_string());
        let bytes = c9_bytes();
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), bytes.len() as u64).unwrap();
        // Held by another download: that part is left alone.
        let store = crate::parts::PartStore::new(root.join("parts"));
        let mut held = store.open(&key, bytes.len() as u64).unwrap().unwrap();
        held.restart(crate::parts::Validator { origin: "http://other.example".into(), etag: None, last_modified: None }).unwrap();
        held.append(&bytes[..1000]).unwrap();
        held.sync().unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"h\"")]);
        let (result, directory) = c9_download(&root, "held", &bytes, &cdn, Some(&crate::parts::Reuse::new(store.clone())));
        assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
        assert_eq!(cdn.header(0, "range"), None);
        assert_eq!(c9_tree(&directory), ["big.jar"], "nothing but the file in the folder");
        drop(held);
        let kept = store.open(&key, bytes.len() as u64).unwrap().unwrap();
        assert_eq!(kept.done(), 1000, "the other download's part is left as it was");
        drop(kept);
        // A parts folder that cannot be created.
        fs::write(root.join("blocker"), b"a file where the folder would be").unwrap();
        let blocked = crate::parts::PartStore::new(root.join("blocker").join("parts"));
        let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"b\"")]);
        let (result, directory) = c9_download(&root, "blocked", &bytes, &cdn, Some(&crate::parts::Reuse::new(blocked)));
        assert_eq!(fs::read(result.unwrap()).unwrap(), bytes);
        assert_eq!(c9_tree(&directory), ["big.jar"]);
        // Another file already under that name is refused before any download.
        let directory = root.join("next-taken");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("big.jar"), b"user bytes").unwrap();
        let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"t\"")]);
        let (result, _) = c9_download(&root, "taken", &bytes, &cdn, Some(&crate::parts::Reuse::new(store)));
        assert!(result.is_err());
        assert_eq!(cdn.count(), 0);
        assert_eq!(fs::read(directory.join("big.jar")).unwrap(), b"user bytes");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn c9_a_curseforge_update_that_fails_after_its_download_keeps_the_verified_file() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = c8_jar("example", "old");
        fs::write(directory.join("old.jar.disabled"), &old_bytes).unwrap();
        // The disabled name the update needs is taken by another file.
        fs::write(directory.join("new.jar.disabled"), b"another file").unwrap();
        let new_bytes = c9_big_jar("example", "new");
        let size = new_bytes.len() as u64;
        let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"s\"")]);
        let current = c8_fingerprint_of(curseforge_file(19000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
        let new_file = curseforge_file(19001, "new.jar", 2, &cdn, &new_bytes);
        let api = RangeServer::new(vec![c8_fingerprint_answer(current), curseforge_project(), json(serde_json::json!({"data": new_file}))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let before = c8_snapshot(&directory);
        let update = || {
            crate::curseforge::update_one(
                &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar.disabled", 19001,
            )
        };
        let error = c8_expect_error(c8_runtime().block_on(update()), "an update whose disabled name is taken");
        assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("已存在同名的停用文件")), "{error:?}");
        assert_eq!(c8_snapshot(&directory), before);
        assert!(journals(&state).is_empty());
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &format!("{:x}", sha1::Sha1::digest(&new_bytes)), size).unwrap();
        assert!(
            crate::parts::PartStore::new(c9_parts(&root)).open(&key, size).unwrap().unwrap().complete(),
            "the verified file went back to its part"
        );
        fs::remove_file(directory.join("new.jar.disabled")).unwrap();
        let installed = c8_runtime().block_on(update()).unwrap();
        assert_eq!(installed.file_name, "new.jar.disabled");
        assert_eq!(fs::read(directory.join("new.jar.disabled")).unwrap(), new_bytes);
        assert_eq!(cdn.count(), 1, "the file was downloaded once");
        assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0]);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_a_cancel_after_the_downloads_hands_them_back_to_their_parts() {
        let (root, state) = resource_fixture();
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("kept.jar"), b"live file").unwrap();
        let bytes = c9_bytes();
        let size = bytes.len() as u64;
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha512, &format!("{:x}", Sha512::digest(&bytes)), size).unwrap();
        let reuse = crate::parts::Reuse::new(crate::parts::PartStore::new(c9_parts(&root)));
        let task = state.control.begin("resource", "fixture", "Fixture").unwrap();
        let (reused, shared, verified, part_key, cancelled) = (&reuse, &state, &bytes, &key, &task);
        // The downloads are in place, then the install is cancelled at the
        // check before the journal.
        let result = c8_runtime().block_on(resource_transactions::stage_commit_checked(
            &state,
            &directory,
            "Fixture",
            Vec::new(),
            None,
            Some(&reuse),
            |_, _, _| true,
            |next, _| async move {
                let file = next.join("big.jar");
                fs::write(&file, verified).map_err(|e| e.to_string())?;
                reused.add(part_key, size, &file);
                shared.control.cancel(cancelled);
                Ok(())
            },
        ));
        assert_eq!(result.unwrap_err(), CANCELLED);
        state.control.finish(&task, Some(CANCELLED));
        assert_eq!(c9_tree(&directory), ["kept.jar"], "the live folder is unchanged");
        assert!(journals(&state).is_empty());
        let history = directory.parent().unwrap().join(".launcher-resource-history");
        assert!(c9_tree(&history).is_empty(), "{:?}", c9_tree(&history));
        let mut part = crate::parts::PartStore::new(c9_parts(&root)).open(&key, size).unwrap().unwrap();
        assert!(part.complete(), "the verified file is a complete part");
        let mut kept = Vec::new();
        part.hash_prefix(|chunk| kept.extend_from_slice(chunk)).unwrap();
        assert_eq!(kept, bytes);
        drop(part);
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_a_curseforge_update_downloads_in_one_go_when_the_parts_folder_cannot_be_used() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = c8_jar("example", "old");
        fs::write(directory.join("old.jar"), &old_bytes).unwrap();
        // A file where the parts folder would be.
        fs::write(root.join(".launcher-temp"), b"not a folder").unwrap();
        let new_bytes = c9_big_jar("example", "new");
        let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"f\"")]);
        let current = c8_fingerprint_of(curseforge_file(21000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
        let new_file = curseforge_file(21001, "new.jar", 2, &cdn, &new_bytes);
        let api = RangeServer::new(vec![c8_fingerprint_answer(current), curseforge_project(), json(serde_json::json!({"data": new_file}))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let installed = c8_runtime()
            .block_on(crate::curseforge::update_one(
                &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar", 21001,
            ))
            .unwrap();
        assert_eq!(installed.file_name, "new.jar");
        assert_eq!(fs::read(directory.join("new.jar")).unwrap(), new_bytes);
        assert!(!directory.join("old.jar").exists());
        assert_eq!((cdn.count(), cdn.header(0, "range")), (1, None));
        assert_eq!(fs::read(root.join(".launcher-temp")).unwrap(), b"not a folder");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_a_resumed_curseforge_part_that_fails_the_hash_is_thrown_away() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = c8_jar("example", "old");
        fs::write(directory.join("old.jar"), &old_bytes).unwrap();
        let new_bytes = c9_big_jar("example", "new");
        let size = new_bytes.len() as u64;
        let cdn = RangeServer::new(vec![Scripted::ranged(&new_bytes, "\"x\""), Scripted::ranged(&new_bytes, "\"x\"")]);
        let current = c8_fingerprint_of(curseforge_file(18000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
        let new_file = curseforge_file(18001, "new.jar", 2, &cdn, &new_bytes);
        let api = RangeServer::new(vec![c8_fingerprint_answer(current), curseforge_project(), json(serde_json::json!({"data": new_file}))]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let key = crate::parts::PartKey::new(crate::parts::Algo::Sha1, &format!("{:x}", sha1::Sha1::digest(&new_bytes)), size).unwrap();
        let store = crate::parts::PartStore::new(c9_parts(&root));
        let mut part = store.open(&key, size).unwrap().unwrap();
        let origin = crate::parts::origin(&reqwest::Url::parse(new_file["downloadUrl"].as_str().unwrap()).unwrap());
        part.restart(crate::parts::Validator { origin, etag: Some("\"x\"".into()), last_modified: None }).unwrap();
        part.append(&vec![0x55; C9_MIB]).unwrap();
        part.sync().unwrap();
        drop(part);
        let before = c8_snapshot(&directory);
        let update = || {
            crate::curseforge::update_one(
                &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar", 18001,
            )
        };
        let error = c8_expect_error(c8_runtime().block_on(update()), "a resumed part with wrong bytes");
        assert!(error.detail.as_deref().is_some_and(|detail| detail.contains("SHA-1")), "{error:?}");
        assert_eq!(cdn.header(0, "range").as_deref(), Some(format!("bytes={C9_MIB}-").as_str()));
        assert_eq!(c8_snapshot(&directory), before);
        assert!(journals(&state).is_empty());
        assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0], "the bad part is gone");
        let installed = c8_runtime().block_on(update()).unwrap();
        assert_eq!(cdn.header(1, "range"), None, "the next update downloads the whole file");
        assert_eq!(fs::read(directory.join(&installed.file_name)).unwrap(), new_bytes);
        drop(state);
        cleanup_fixture(root);
    }

    /// The launcher's parts folder for this fixture's game root.
    fn c9_parts(root: &Path) -> PathBuf {
        root.join(".launcher-temp").join("parts")
    }

    /// How many bytes the part for `key` (`<algo>-<hex>-<size>`) recorded.
    fn c9_recorded(root: &Path, key: &str) -> u64 {
        let text = fs::read_to_string(c9_parts(root).join(format!("{key}.json"))).expect("the part keeps its record");
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["done"].as_u64().unwrap()
    }

    /// Every file under `path`, relative, with `/` separators.
    fn c9_tree(path: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut pending = vec![path.to_path_buf()];
        while let Some(folder) = pending.pop() {
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                let entry_path = entry.path();
                if entry_path.is_dir() {
                    pending.push(entry_path);
                } else if !crate::parts::scanner_copy(&entry.file_name().to_string_lossy()) {
                    found.push(entry_path.strip_prefix(path).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        found.sort();
        found
    }

    /// Runs `work` and cancels `task` once the CDN has sent `bytes` bytes.
    fn c9_cancel_after<T>(state: &LauncherState, task: &str, cdn: &RangeServer, bytes: usize, work: impl std::future::Future<Output = T>) -> T {
        c8_runtime().block_on(async {
            let cancel = async {
                let deadline = std::time::Instant::now() + Duration::from_secs(60);
                while cdn.sent.load(std::sync::atomic::Ordering::SeqCst) < bytes && std::time::Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                // Let the launcher read what was sent before the cancel.
                tokio::time::sleep(Duration::from_millis(300)).await;
                state.control.cancel(task);
            };
            futures_util::future::join(work, cancel).await.0
        })
    }

    #[test]
    fn c9_a_cancelled_modrinth_install_keeps_its_part_outside_the_stage_and_the_next_install_resumes() {
        let (root, state) = resource_fixture();
        let bytes: Vec<u8> = (0..2 * C9_MIB + 7).map(|index| (index * 13 % 251) as u8).collect();
        let key = format!("sha512-{:x}-{}", sha2::Sha512::digest(&bytes), bytes.len());
        // The first answer stops after 1 MiB; the second follows the request's Range.
        let cdn = RangeServer::new(vec![Scripted::ok(&bytes, "\"r1\"").stall(C9_MIB), Scripted::ranged(&bytes, "\"r1\"")]);
        let version = modrinth_version("resumed", 1, &cdn, &bytes);
        let api = RangeServer::new(vec![
            modrinth_project(),
            json(version.clone()),
            modrinth_project(),
            json(version),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let request = modrinth_request(Some("resumed"));
        let history = mods(&state).parent().unwrap().join(".launcher-resource-history");

        let task = state.control.reserve_resource(request.clone()).unwrap();
        let error = c9_cancel_after(&state, &task, &cdn, C9_MIB, run_resource_request(&state, None, &task, request.clone()))
            .err()
            .expect("the install was cancelled");
        assert_eq!(error.code, "download.cancelled", "{error:?}");
        assert!(!mods(&state).join("resumed.jar").exists());
        assert!(journals(&state).is_empty());
        assert!(c9_tree(&history).is_empty(), "no staged copy is left: {:?}", c9_tree(&history));
        let done = c9_recorded(&root, &key);
        assert!(done > 0 && done <= C9_MIB as u64, "{done}");

        let task = state.control.reserve_resource(request.clone()).unwrap();
        let installed = run(&state, &task, request).unwrap().installed().unwrap();
        assert_eq!(installed.file_name, "resumed.jar");
        assert_eq!(fs::read(mods(&state).join("resumed.jar")).unwrap(), bytes);
        assert_eq!(cdn.header(1, "range").as_deref(), Some(format!("bytes={done}-").as_str()), "the second install resumes");
        assert_eq!(serde_json::to_value(task_row(&state, &task)).unwrap()["networkBytes"], bytes.len() as u64 - done);
        assert_eq!(cdn.header(1, "if-range").as_deref(), Some("\"r1\""), "only if the file is unchanged");
        assert_eq!(
            cdn.sent.load(std::sync::atomic::Ordering::SeqCst),
            C9_MIB + bytes.len() - done as usize,
            "only the missing bytes are sent again"
        );
        let journals = journals(&state);
        assert_eq!(journals.len(), 1);
        assert!(!journals[0].contains(".part") && !journals[0].contains(".json"), "{}", journals[0]);
        assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0], "the published part leaves nothing behind");
        drop(state);
        cleanup_fixture(root);
    }

    #[test]
    fn c9_a_cancelled_curseforge_update_keeps_its_part_and_the_next_update_resumes() {
        let (root, state) = resource_fixture();
        save_curseforge_key(&state);
        let directory = mods(&state);
        fs::create_dir_all(&directory).unwrap();
        let old_bytes = c8_jar("example", "old");
        let copy_bytes = c8_jar("example", "2");
        fs::write(directory.join("old.jar"), &old_bytes).unwrap();
        fs::write(directory.join("example-2.jar"), &copy_bytes).unwrap();
        let new_bytes = c9_big_jar("example", "new");
        let key = format!("sha1-{:x}-{}", sha1::Sha1::digest(&new_bytes), new_bytes.len());
        let cdn = RangeServer::new(vec![Scripted::ok(&new_bytes, "\"c1\"").stall(C9_MIB), Scripted::ranged(&new_bytes, "\"c1\"")]);
        let current = c8_fingerprint_of(curseforge_file(17000, "old.jar", 1, &cdn, &old_bytes), &old_bytes);
        let new_file = curseforge_file(17001, "new.jar", 2, &cdn, &new_bytes);
        // The second update is answered from the 5-minute answer cache.
        let api = RangeServer::new(vec![
            c8_fingerprint_answer(current),
            curseforge_project(),
            json(serde_json::json!({"data": new_file})),
        ]);
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let before = c8_snapshot(&directory);
        let update = || {
            crate::curseforge::update_one(
                &state, &directory, "1.21.1", Some("fabric"), Some("fabric"), ResourceKind::Mod, "mod", "old.jar", 17001,
            )
        };

        let task = state.control.begin("resource-update", "old.jar", "更新资源及必需前置").unwrap();
        let error = c8_expect_error(c9_cancel_after(&state, &task, &cdn, C9_MIB, update()), "a cancelled update");
        state.control.finish(&task, Some(CANCELLED));
        assert_eq!(error.code, "download.cancelled", "{error:?}");
        assert_eq!(c8_snapshot(&directory), before, "the folder is unchanged");
        assert!(journals(&state).is_empty());
        let done = c9_recorded(&root, &key);
        assert!(done > 0 && done <= C9_MIB as u64, "{done}");

        let task = state.control.begin("resource-update", "old.jar", "更新资源及必需前置").unwrap();
        let installed = c8_runtime().block_on(update()).unwrap();
        state.control.finish(&task, None);
        assert_eq!(installed.file_name, "new.jar");
        assert_eq!(cdn.header(1, "range").as_deref(), Some(format!("bytes={done}-").as_str()), "the second update resumes");
        assert_eq!(cdn.header(1, "if-range").as_deref(), Some("\"c1\""), "only if the file is unchanged");
        assert_eq!(cdn.sent.load(std::sync::atomic::Ordering::SeqCst), C9_MIB + new_bytes.len() - done as usize);
        // The resumed file still goes through the duplicate rules: the other copy is set aside.
        let names: Vec<_> = c8_snapshot(&directory).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["new.jar"]);
        assert_eq!(fs::read(directory.join("new.jar")).unwrap(), new_bytes);
        assert!(installed.warning.as_deref().is_some_and(|warning| warning.contains("example-2.jar")), "{:?}", installed.warning);
        assert_eq!(journals(&state).len(), 1);
        assert_eq!(crate::storage::left_behind(|| c9_tree(&c9_parts(&root))), [""; 0]);
        let rolled_back = resource_transactions::rollback(&directory, installed.update_id.as_deref().unwrap()).unwrap();
        assert_eq!(rolled_back.status, "rolledBack");
        assert_eq!(c8_snapshot(&directory), before, "rollback restores both old files");
        drop(state);
        cleanup_fixture(root);
    }
}

#[cfg(test)]
mod c9_wiring {
    #[test]
    fn single_request_downloads_use_the_part_stall_clock() {
        for (source, marker) in [
            (include_str!("resources.rs"), "async fn download_verified_progress("),
            (include_str!("curseforge.rs"), "async fn download("),
        ] {
            let source = crate::storage::executable_source(source);
            let body = source.split_once(marker).unwrap().1.split_once("\n}").unwrap().0;
            assert_eq!(body.matches("within_stall(").count(), 2, "{marker} headers and body");
            let transfers = source.split_once("mod tests {").unwrap().0;
            assert!(!transfers.contains("from_secs(600)") && !transfers.contains("if download { 600 }"));
        }
    }

    /// A staged resource file is moved in without replacing anything, and the
    /// part comes from outside the staged copy.
    #[test]
    fn c9_resource_parts_live_outside_the_stage_and_publish_without_replacing() {
        let resources = crate::storage::executable_source(include_str!("resources.rs"));
        let curseforge = crate::storage::executable_source(include_str!("curseforge.rs"));
        let transactions = crate::storage::executable_source(include_str!("resource_transactions.rs"));
        let body = |source: &str, marker: &str| -> String {
            let text = source.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("\n}").unwrap().0;
            text.chars().filter(|c| !c.is_whitespace()).collect()
        };
        let modrinth = body(&resources, "async fn download_verified_progress(");
        assert!(!modrinth.contains("part.publish(&"), "a Modrinth file never replaces what is in the stage");
        assert!(modrinth.contains("download_resumable(state,file,&url,directory,&expected,parts,key,&client,progress)"));
        assert!(body(&resources, "async fn download_resumable(").contains("crate::parts::publish_new_off_task("));
        let install = body(&transactions, "async fn install_from_scan(");
        assert!(install.contains("resource_parts(state,directory)"), "the parts folder is found from the live folder, not next/");
        let download = body(&curseforge, "async fn download(");
        assert!(download.contains("if!download_part(state,&client,&url,file,&expected,reuse,&temporary,progress).await?{"));
        let part = body(&curseforge, "async fn download_part(");
        assert!(part.contains("crate::parts::Reporting{hooks:&control,report:&report,}"), "CurseForge part downloads report byte progress");
        assert!(part.contains("crate::parts::publish_new_off_task(part,temporary)"), "the part never replaces a file");
        let replace = body(&curseforge, "async fn replace_with_file(");
        assert!(replace.contains("crate::resources::resource_parts(state,directory)"), "found from the live folder, not next/");
    }
}

#[cfg(test)]
mod c8_wiring {
    use super::*;
    use crate::parts::range_server::{RangeServer, Scripted};

    fn json(value: serde_json::Value) -> Scripted {
        Scripted::ok(value.to_string().as_bytes(), "\"j\"")
    }

    fn c8_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    struct Endpoints;

    impl Endpoints {
        fn set(state: &LauncherState, api: &RangeServer, cdn: &RangeServer) -> Self {
            state.update(|persisted| {
                persisted.config.proxy_mode = "none".into();
                Ok(())
            }).unwrap();
            TEST_ENDPOINTS.with(|endpoints| {
                *endpoints.borrow_mut() = Some(TestEndpoints {
                    modrinth_api: format!("http://{}", api.address),
                    curseforge_api: format!("http://{}", api.address),
                    cdn: cdn.address.parse().unwrap(),
                    prepared_version: None,
                })
            });
            Endpoints
        }
    }

    impl Drop for Endpoints {
        fn drop(&mut self) {
            TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
        }
    }

    fn modrinth_project() -> Scripted {
        json(serde_json::json!({"id": "fixture-project", "title": "Fixture", "project_type": "mod"}))
    }

    fn save_curseforge_key(state: &LauncherState) -> String {
        let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
        crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
        key
    }

    #[test]
    fn c8_curseforge_installs_and_updates_go_through_the_journaled_replace() {
        let resources = crate::storage::executable_source(include_str!("resources.rs"));
        let curseforge = crate::storage::executable_source(include_str!("curseforge.rs"));
        let body = |source: &str, marker: &str| -> String {
            source.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("
}").unwrap().0.to_owned()
        };
        // The update check runs CurseForge after Modrinth, skipping what Modrinth identified.
        let check = body(&resources, "pub(crate) async fn check_resource_updates_for_state(");
        let modrinth = check.find("resource_transactions::updates(").unwrap();
        let curse = check.find("crate::curseforge::curseforge_updates(").unwrap();
        assert!(modrinth < curse && check[curse..].contains("&identified,"));
        assert!(check.contains("curseforge_part("), "a CurseForge failure keeps the Modrinth rows");
        // A cancel is checked after CurseForge answered, before its failure becomes a notice.
        let guard = check.find("state.control.checkpoint().await.map_err(expected)?").unwrap();
        assert!(curse < guard && guard < check.find("curseforge_part(curseforge)").unwrap());
        // Installing into an instance resolves required dependencies through
        // the shared planner and commits every file in one journaled replace.
        let install = body(&curseforge, "pub(crate) async fn install_curseforge(");
        assert!(install.contains("prepare_install("));
        assert!(install.contains("install_prepared("));
        assert!(!install.contains("download(state"), "no direct write into the live folder");
        let prepare = body(&curseforge, "async fn prepare_install(");
        assert!(prepare.contains("resource_transactions::resolve_dependency_plan("));
        let commit = body(&curseforge, "async fn install_prepared(");
        let commit_compact: String = commit.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(commit_compact.contains("resource_transactions::install_entries(state,directory,name,InstallSource::Curseforge,root_destination,projects,entries,kind,Some(progress),reuse,fetch,)"));
        let update = body(&curseforge, "pub(crate) async fn update_one(");
        assert!(update.find("identify(&client, &key, &locals)").unwrap() < update.find("get_pinned_file(").unwrap());
        assert!(update.trim_end().ends_with("Ok(replace_with_file(state, directory, kind, &project, &file, local, enabled).await?)"));
        let replace = body(&curseforge, "async fn replace_with_file(");
        assert!(replace.find("require_no_pending(directory)").unwrap() < replace.find("stage_commit_checked(").unwrap());
        assert!(replace.contains("download(state, project, file, &next, kind, duplicates, reuse, None)"), "writes only into the staged copy");
        assert!(replace.contains("if enabled { Duplicates::SetAside(&aside) } else { Duplicates::Keep }"), "a disabled update leaves enabled copies alone");
    }

    /// Every CurseForge request made inside a task is raced against its cancel
    /// (requests outside a task, such as searches, must not be).
    #[test]
    fn c8_every_curseforge_request_in_a_task_can_be_cancelled() {
        let curseforge = crate::storage::executable_source(include_str!("curseforge.rs"));
        let body = |marker: &str| -> String {
            let text = curseforge.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("\n}").unwrap().0;
            text.chars().filter(|c| !c.is_whitespace()).collect()
        };
        for marker in [
            "async fn check_dependencies(",
            "async fn installed_dependencies(",
            "async fn project(",
            "async fn selected_file(",
            "pub(crate) async fn create_with_pinned_file(",
            "pub(crate) async fn install_curseforge(",
            "async fn projects(",
            "async fn newest_release(",
            "pub(crate) async fn curseforge_updates(",
            "pub(crate) async fn update_one(",
        ] {
            let text = body(marker);
            let mut calls = 0;
            for call in ["api(", "api_post(", "files_page(", "identify(", "get_pinned_file("] {
                for (at, _) in text.match_indices(call) {
                    if text[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    calls += 1;
                    assert!(
                        text[..at].ends_with("in_task(state,")
                            || text[..at].ends_with("in_task(self.state,")
                            || text[..at].ends_with("during_cancellable_io("),
                        "{marker} calls {call} outside in_task"
                    );
                }
            }
            assert!(calls > 0, "{marker} makes CurseForge requests");
        }
        let download = body("async fn download(");
        assert!(download.contains("within_stall(&control,client.get(url).send())"));
        assert!(download.contains("whileletSome(chunk)=crate::parts::within_stall(&control,stream.next()).await?"));
        // Searches, project details and version pages are not tasks: a
        // cancelled install must not stop them. Read the bodies that send the
        // requests, not only the command wrappers.
        for marker in [
            "pub async fn search_curseforge(",
            "pub(crate) async fn search_curseforge_for_discover(",
            "pub(crate) async fn search_curseforge_inner(",
            "pub async fn get_curseforge_project_details(",
            "pub async fn get_curseforge_project_versions(",
            "pub(crate) async fn curseforge_details_for_state(",
            "pub(crate) async fn curseforge_versions_page(",
            "async fn curseforge_source(",
        ] {
            let text = body(marker);
            assert!(!text.contains("in_task(") && !text.contains("during_cancellable_io("), "{marker}");
        }
        for marker in [
            "pub(crate) async fn search_curseforge_inner(",
            "pub(crate) async fn curseforge_details_for_state(",
            "pub(crate) async fn curseforge_versions_page(",
        ] {
            let text = body(marker);
            assert!(text.contains("api(") || text.contains("files_page_with_total("), "{marker} makes CurseForge requests");
        }
    }

    // ---- Discover paging and sorting ---------------------------------------

    fn discover_fixture() -> (crate::instances::StagingDirectory, LauncherState) {
        let folder = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/discover-paging-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let mut persisted = Persisted::default();
        persisted.config.game_directory = folder.path().join("game").to_string_lossy().into_owned();
        let state = LauncherState::test_fixture(
            folder.path().join("data"),
            persisted,
            crate::storage::test_client(),
        );
        (folder, state)
    }

    fn query_params(server: &RangeServer, request: usize) -> std::collections::HashMap<String, String> {
        let path = server.header(request, ":path").expect("a recorded request path");
        reqwest::Url::parse(&format!("http://test.invalid{path}"))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect()
    }

    fn facets(query: &SearchQuery) -> Vec<Vec<String>> {
        serde_json::from_str(query.param("facets").expect("facets")).unwrap()
    }

    fn modrinth_hit(id: &str) -> serde_json::Value {
        serde_json::json!({
            "project_id": id, "slug": id, "title": id, "description": "Rendering",
            "icon_url": "https://cdn.invalid/icon.png", "downloads": 1200, "author": "Author",
            "project_type": "mod", "versions": ["1.21.1"], "categories": ["fabric"]
        })
    }

    fn modrinth_search_answer() -> Scripted {
        json(serde_json::json!({
            "hits": [modrinth_hit("sodium"), modrinth_hit("iris")],
            "offset": 20, "limit": 15, "total_hits": 123
        }))
    }

    #[test]
    fn discover_modrinth_search_query_carries_paging_sort_and_target_facets() {
        let query = modrinth_search_query(
            "sodium",
            "mod",
            Some("1.21.1"),
            Some("fabric"),
            Some(20),
            Some(15),
            Some("downloads"),
        )
        .unwrap();
        assert_eq!(query.param("query"), Some("sodium"));
        assert_eq!(query.param("offset"), Some("20"));
        assert_eq!(query.param("limit"), Some("15"));
        assert_eq!(query.param("index"), Some("downloads"));
        assert_eq!(
            facets(&query),
            [vec!["project_type:mod"], vec!["versions:1.21.1"], vec!["categories:fabric"]]
        );
        let defaults = modrinth_search_query("", "shader", None, None, None, None, None).unwrap();
        assert_eq!((defaults.offset, defaults.limit), (0, SEARCH_PAGE_SIZE));
        assert_eq!(defaults.param("index"), Some("relevance"));
        for sort in ["relevance", "downloads", "follows", "newest", "updated"] {
            let query = modrinth_search_query("", "mod", None, None, None, None, Some(sort)).unwrap();
            assert_eq!(query.param("index"), Some(sort));
        }
        // index + limit may reach the 10000 window exactly.
        assert!(modrinth_search_query("", "mod", None, None, Some(9976), Some(24), None).is_ok());
    }

    #[test]
    fn discover_modrinth_mod_search_without_a_usable_loader_keeps_to_the_four_loaders() {
        let any = vec![
            "categories:fabric",
            "categories:forge",
            "categories:neoforge",
            "categories:quilt",
        ];
        for loader in [None, Some(""), Some("vanilla")] {
            let query =
                modrinth_search_query("", "mod", Some("1.21.1"), loader, None, None, None).unwrap();
            assert_eq!(
                facets(&query),
                [vec!["project_type:mod"], vec!["versions:1.21.1"], any.clone()],
                "{loader:?}"
            );
        }
        let packs = modrinth_search_query("", "resourcepack", None, None, None, None, None).unwrap();
        assert_eq!(facets(&packs), [vec!["project_type:resourcepack"]]);

        // The Discover command itself sends the any-of facet; the test above
        // would not catch a command that stopped asking for it.
        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(vec![modrinth_search_answer()]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        c8_runtime()
            .block_on(search_modrinth_for_discover(
                &state,
                "",
                "mod",
                Some("1.21.1"),
                None,
                None,
                None,
                None,
            ))
            .unwrap();
        let query = query_params(&api, 0);
        let sent: Vec<Vec<String>> = serde_json::from_str(&query["facets"]).unwrap();
        assert_eq!(sent[2], any, "the Discover command keeps the four-loader group");
    }

    #[test]
    fn optifine_modrinth_search_and_file_pages_only_filter_by_game() {
        for loader in ["any", "optifine"] {
            let search = modrinth_search_query("", "mod", Some("1.21.1"), Some(loader), None, None, None).unwrap();
            assert_eq!(facets(&search), [vec!["project_type:mod"], vec!["versions:1.21.1"]]);
        }
        let (folder, state) = discover_fixture();
        let versions = folder.path().join("game/versions");
        for (name, data) in [
            ("1.21.1", r#"{"id":"1.21.1"}"#),
            ("optifine-test", r#"{"inheritsFrom":"1.21.1","launcherMetadata":{"loader":"optifine"}}"#),
        ] {
            let dir = versions.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(format!("{name}.json")), data).unwrap();
        }
        let api = RangeServer::new(vec![modrinth_project(), json(serde_json::json!([modrinth_paging_version(1)]))]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let details = c8_runtime().block_on(modrinth_details_for_state(
            &state, "fixture-project".into(), Some("optifine-test".into()), None, "mod".into(),
        )).unwrap();
        let query = query_params(&api, 1);
        assert_eq!(query["game_versions"], r#"["1.21.1"]"#);
        assert!(!query.contains_key("loaders"));
        assert!(!details.details.versions[0].compatible);
    }

    #[test]
    fn assistant_modrinth_search_keeps_its_own_facets_and_limit() {
        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(vec![modrinth_search_answer()]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let result = c8_runtime()
            .block_on(search_modrinth_for_state(&state, "sodium", "mod", None, None, 50))
            .unwrap();
        assert_eq!(result["count"], 2);
        assert_eq!(result["hits"][0]["projectId"], "sodium");
        let query = query_params(&api, 0);
        assert_eq!(query.get("limit").map(String::as_str), Some("20"));
        assert_eq!(query.get("index").map(String::as_str), Some("relevance"));
        assert!(!query.contains_key("offset"));
        let facets: Vec<Vec<String>> = serde_json::from_str(&query["facets"]).unwrap();
        assert_eq!(facets, [vec!["project_type:mod"]], "no loader group for the assistant");
    }

    #[test]
    fn discover_modrinth_search_refuses_bad_requests_before_sending_anything() {
        let refused = |query: &str,
                       project_type: &str,
                       offset: Option<u32>,
                       limit: Option<u32>,
                       sort: Option<&str>| {
            modrinth_search_query(query, project_type, None, None, offset, limit, sort).unwrap_err()
        };
        assert_eq!(refused("", "mod", Some(9977), Some(24), None), SEARCH_PAGE_LIMIT);
        assert_eq!(refused("", "mod", Some(u32::MAX), Some(50), None), SEARCH_PAGE_LIMIT);
        for error in [
            refused("", "mod", None, Some(51), None),
            refused("", "mod", None, Some(0), None),
            refused("", "mod", None, None, Some("popularity")),
            refused("", "mod", None, None, Some("bogus")),
            refused("", "plugin", None, None, None),
            refused("x".repeat(501).as_str(), "mod", None, None, None),
            refused("a\nb", "mod", None, None, None),
        ] {
            assert!(error.starts_with(DISCOVER_REQUEST_INVALID), "{error}");
        }
        // The command path reports the Discover code and sends nothing.
        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(vec![modrinth_search_answer()]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        for (offset, limit, sort, code) in [
            (Some(9977), Some(24), None, "discover.pageLimit"),
            (None, Some(51), None, "discover.requestInvalid"),
            (None, None, Some("popularity"), "discover.requestInvalid"),
        ] {
            let error = runtime
                .block_on(search_modrinth_for_discover(
                    &state, "", "mod", None, None, offset, limit, sort,
                ))
                .err()
                .expect("a refused search");
            assert_eq!(error.code, code, "offset={offset:?} limit={limit:?} sort={sort:?}");
        }
        assert_eq!(api.count(), 0, "a refused search sends nothing");
    }

    #[test]
    fn discover_modrinth_search_returns_the_total_and_where_the_next_page_starts() {
        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(vec![modrinth_search_answer()]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let page = c8_runtime()
            .block_on(search_modrinth_for_discover(
                &state,
                "",
                "mod",
                Some("1.21.1"),
                Some("fabric"),
                Some(20),
                Some(15),
                Some("updated"),
            ))
            .unwrap();
        assert_eq!(page.total_hits, Some(123));
        assert_eq!(page.next_offset, 22);
        assert_eq!(page.hits[1].project_id, "iris");
        assert_eq!(page.hits[0].versions, ["1.21.1"]);
        let value = serde_json::to_value(&page).unwrap();
        assert_eq!(value["totalHits"], 123);
        assert_eq!(value["nextOffset"], 22);
        assert_eq!(value["hits"][0]["project_id"], "sodium");
        let query = query_params(&api, 0);
        assert!(api.header(0, ":path").is_some_and(|path| path.starts_with("/search?")));
        assert_eq!(query.get("offset").map(String::as_str), Some("20"));
        assert_eq!(query.get("limit").map(String::as_str), Some("15"));
        assert_eq!(query.get("index").map(String::as_str), Some("updated"));
        assert!(query
            .get("facets")
            .is_some_and(|facets| facets.contains("versions:1.21.1") && facets.contains("categories:fabric")));
    }

    #[test]
    fn discover_next_search_offset_counts_raw_hits_but_never_passes_the_request() {
        assert_eq!(next_search_offset(20, 15, 2), 22);
        assert_eq!(next_search_offset(20, 15, 40), 35);
        assert_eq!(next_search_offset(0, 24, 0), 0);
    }

    fn modrinth_paging_version(day: u32) -> serde_json::Value {
        serde_json::json!({
            "id": format!("version-{day:02}"),
            "project_id": "fixture-project",
            "version_type": "release",
            "name": format!("Version {day}"),
            "version_number": format!("1.0.{day}"),
            "date_published": format!("2026-01-{day:02}T00:00:00Z"),
            "game_versions": ["1.21.1"],
            "loaders": ["fabric"],
            "files": [],
            "dependencies": []
        })
    }

    #[test]
    fn aurora_modrinth_file_keeps_direct_requirements_and_conflicts() {
        let mut entry = modrinth_paging_version(1);
        entry["dependencies"] = serde_json::json!([
            {"project_id":"core", "dependency_type":"required", "file_name":"core.jar"},
            {"project_id":"core", "dependency_type":"required"},
            {"project_id":"legacy", "dependency_type":"incompatible"}
        ]);
        let version: Version = serde_json::from_value(entry).unwrap();
        let deps = version_lite(&version).dependencies;
        assert_eq!(deps.len(), 2);
        assert_eq!(deps[0].name.as_deref(), Some("core.jar"));
        assert_eq!(deps[0].kind, "required");
        assert_eq!(deps[1].project_id, "legacy");
        assert_eq!(deps[1].kind, "incompatible");
    }

    #[test]
    fn discover_modrinth_versions_page_continues_after_the_details_cap() {
        let (_folder, state) = discover_fixture();
        let versions: Vec<_> = (1..=35).map(modrinth_paging_version).collect();
        let api = RangeServer::new(vec![
            modrinth_project(),
            json(serde_json::Value::Array(versions.clone())),
            modrinth_project(),
            json(serde_json::Value::Array(versions)),
        ]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        let details = runtime
            .block_on(modrinth_details_for_state(
                &state,
                "fixture-project".into(),
                None,
                None,
                "mod".into(),
            ))
            .unwrap();
        assert_eq!(details.details.versions.len(), PROJECT_VERSION_PAGE);
        assert!(details.has_more_versions);
        let serialized = serde_json::to_value(&details).unwrap();
        assert_eq!(serialized["hasMoreVersions"], true);
        assert_eq!(
            serialized["versions"].as_array().unwrap().len(),
            PROJECT_VERSION_PAGE
        );
        let page = runtime
            .block_on(modrinth_versions_page(
                &state,
                "fixture-project".into(),
                None,
                None,
                "mod".into(),
                Some(PROJECT_VERSION_PAGE as u32),
            ))
            .unwrap();
        assert_eq!(page.versions.len(), 5);
        assert!(!page.has_more);
        let refused = runtime
            .block_on(modrinth_versions_page(
                &state,
                "fixture-project".into(),
                None,
                None,
                "mod".into(),
                Some(301),
            ))
            .err()
            .expect("version paging is bounded");
        assert_eq!(refused.code, "discover.versionPageLimit");
        assert_eq!(api.count(), 4, "the bounded page sends nothing");
    }

    fn curseforge_search_page() -> serde_json::Value {
        let project = |id: u64, class: u64| {
            serde_json::json!({
                "id": id, "gameId": 432, "name": format!("Fixture {id}"), "slug": format!("fixture-{id}"),
                "summary": "Fixture", "classId": class, "downloadCount": 10.0,
                "authors": [{"name": "Author"}]
            })
        };
        serde_json::json!({
            "data": [project(456, 6), project(457, 12), project(458, 6)],
            "pagination": {"totalCount": 250, "index": 24, "pageSize": 24}
        })
    }

    #[test]
    fn discover_curseforge_search_query_carries_paging_sort_and_order() {
        let (class, query) = crate::curseforge::curseforge_search_query(
            "sodium".into(),
            "mod",
            Some("1.21.1".into()),
            Some("fabric".into()),
            Some(24),
            Some(24),
            Some("popularity"),
        )
        .unwrap();
        assert_eq!(class, 6);
        for (name, value) in [
            ("gameId", "432"),
            ("classId", "6"),
            ("searchFilter", "sodium"),
            ("index", "24"),
            ("pageSize", "24"),
            ("sortField", "2"),
            ("sortOrder", "desc"),
            ("gameVersion", "1.21.1"),
            ("modLoaderType", "4"),
        ] {
            assert_eq!(query.param(name), Some(value), "{name}");
        }
        for (sort, field, order) in [
            (None, "6", "desc"),
            (Some("downloads"), "6", "desc"),
            (Some("totalDownloads"), "6", "desc"),
            (Some("updated"), "3", "desc"),
            (Some("lastUpdated"), "3", "desc"),
            (Some("featured"), "1", "desc"),
            (Some("popularity"), "2", "desc"),
            (Some("name"), "4", "asc"),
        ] {
            let (_, query) = crate::curseforge::curseforge_search_query(
                String::new(),
                "resourcepack",
                None,
                None,
                None,
                None,
                sort,
            )
            .unwrap();
            assert_eq!(
                (query.param("sortField"), query.param("sortOrder")),
                (Some(field), Some(order)),
                "{sort:?}"
            );
        }
        assert!(crate::curseforge::curseforge_search_query(
            String::new(),
            "mod",
            None,
            None,
            Some(9976),
            Some(24),
            None
        )
        .is_ok());
    }

    #[test]
    fn discover_curseforge_search_refuses_bad_requests_before_sending_anything() {
        let refused = |query: &str,
                       kind: &str,
                       game: Option<&str>,
                       loader: Option<&str>,
                       offset: Option<u32>,
                       limit: Option<u32>,
                       sort: Option<&str>| {
            crate::curseforge::curseforge_search_query(
                query.to_owned(),
                kind,
                game.map(str::to_owned),
                loader.map(str::to_owned),
                offset,
                limit,
                sort,
            )
            .unwrap_err()
        };
        assert_eq!(
            refused("", "mod", None, None, Some(9977), Some(24), None),
            SEARCH_PAGE_LIMIT
        );
        for error in [
            refused("", "mod", None, None, None, Some(51), None),
            refused("", "mod", None, None, None, Some(0), None),
            refused("", "mod", None, None, None, None, Some("relevance")),
            refused("", "mod", None, None, None, None, Some("follows")),
            refused("", "mod", None, None, None, None, Some("bogus")),
            refused("", "plugin", None, None, None, None, None),
            refused("", "mod", Some("1.21/../x"), None, None, None, None),
            refused("", "mod", None, Some("liteloader"), None, None, None),
            refused("x".repeat(501).as_str(), "mod", None, None, None, None, None),
        ] {
            assert!(error.starts_with(DISCOVER_REQUEST_INVALID), "{error}");
        }
        // The command path reports the Discover code and sends nothing.
        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        let api = RangeServer::new(vec![json(curseforge_search_page())]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        for (offset, limit, sort, code) in [
            (Some(9977), Some(24), None, "discover.pageLimit"),
            (None, Some(51), None, "discover.requestInvalid"),
            (None, None, Some("relevance"), "discover.requestInvalid"),
        ] {
            let error = runtime
                .block_on(crate::curseforge::search_curseforge_for_discover(
                    &state,
                    String::new(),
                    "mod".into(),
                    None,
                    None,
                    offset,
                    limit,
                    sort.map(str::to_owned),
                ))
                .err()
                .expect("a refused search");
            assert_eq!(error.code, code, "offset={offset:?} limit={limit:?} sort={sort:?}");
        }
        assert_eq!(api.count(), 0, "a refused search sends nothing");
    }

    #[test]
    fn discover_curseforge_search_returns_the_total_and_counts_skipped_hits_for_the_next_page() {
        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        let api = RangeServer::new(vec![json(curseforge_search_page())]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let page = c8_runtime()
            .block_on(crate::curseforge::search_curseforge_for_discover(
                &state,
                "sodium".into(),
                "mod".into(),
                Some("1.21.1".into()),
                Some("fabric".into()),
                Some(24),
                Some(24),
                Some("name".into()),
            ))
            .unwrap();
        assert_eq!(page.total_hits, Some(250));
        let ids: Vec<_> = page.hits.iter().map(|hit| hit.project_id.as_str()).collect();
        assert_eq!(ids, ["456", "458"], "a project of another class is left out");
        assert_eq!(page.next_offset, 27, "but it still counts for the next index");
        let value = serde_json::to_value(&page).unwrap();
        assert_eq!(value["totalHits"], 250);
        assert_eq!(value["nextOffset"], 27);
        assert!(api.header(0, ":path").is_some_and(|path| path.starts_with("/mods/search?")));
        let query = query_params(&api, 0);
        for (name, value) in [
            ("index", "24"),
            ("pageSize", "24"),
            ("sortField", "4"),
            ("sortOrder", "asc"),
            ("classId", "6"),
            ("gameVersion", "1.21.1"),
            ("modLoaderType", "4"),
        ] {
            assert_eq!(query.get(name).map(String::as_str), Some(value), "{name}");
        }
    }

    fn curseforge_paging_file(id: u64) -> serde_json::Value {
        serde_json::json!({
            "id": id, "modId": 98765, "gameId": 432, "isAvailable": id % 5 != 0,
            "fileName": format!("fixture-{id}.jar"), "fileLength": 1,
            "downloadUrl": null, "hashes": [],
            "gameVersions": ["1.21.1", "Fabric"], "dependencies": [],
            "fileDate": format!("2026-01-{:02}T00:00:00Z", id % 28 + 1)
        })
    }

    fn curseforge_files(ids: std::ops::Range<u64>, total: u64) -> Scripted {
        let files: Vec<_> = ids.map(curseforge_paging_file).collect();
        json(serde_json::json!({
            "data": files,
            "pagination": {"totalCount": total, "pageSize": 50}
        }))
    }

    /// Three raw pages of 50, 50 and 20 files where every fifth file is not
    /// available: the pages the drawer shows count only the available ones.
    #[test]
    fn discover_curseforge_versions_page_skips_unavailable_files_across_raw_pages() {
        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        let project = json(serde_json::json!({"data": {
            "id": 98765, "gameId": 432, "name": "Fixture", "slug": "fixture",
            "classId": 6, "downloadCount": 0.0, "authors": []
        }}));
        let api = RangeServer::new(vec![
            project,
            curseforge_files(1000..1050, 120),
            curseforge_files(1050..1100, 120),
            curseforge_files(1100..1120, 120),
        ]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let available: Vec<String> = (1000..1120_u64)
            .filter(|id| id % 5 != 0)
            .map(|id| id.to_string())
            .collect();
        let runtime = c8_runtime();
        let details = runtime
            .block_on(crate::curseforge::curseforge_details_for_state(
                &state,
                "98765".into(),
                None,
                None,
                "mod".into(),
            ))
            .unwrap();
        let ids = |versions: &[ResourceVersion]| -> Vec<String> {
            versions.iter().map(|version| version.id.clone()).collect()
        };
        assert_eq!(ids(&details.details.versions), available[..30]);
        assert!(details.has_more_versions);
        let versions = |offset: u32| {
            runtime
                .block_on(crate::curseforge::curseforge_versions_page(
                    &state,
                    "98765".into(),
                    None,
                    None,
                    "mod".into(),
                    Some(offset),
                ))
                .unwrap()
        };
        let second = versions(30);
        assert_eq!(ids(&second.versions), available[30..60]);
        assert!(second.has_more);
        // The project, the first raw page (kept from the details) and one more.
        assert_eq!(api.count(), 3, "the scan stops once the page is filled");
        let third = versions(60);
        assert_eq!(ids(&third.versions), available[60..90]);
        assert!(third.has_more);
        assert_eq!(api.count(), 4);
        let last = versions(90);
        assert_eq!(ids(&last.versions), available[90..]);
        assert!(!last.has_more);
        assert_eq!(api.count(), 4, "every raw page is already known");
    }

    #[test]
    fn discover_curseforge_versions_scan_stops_after_ten_raw_pages() {
        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        // No file is available, so the scan never fills a page.
        let unavailable = |ids: std::ops::Range<u64>| {
            let files: Vec<_> = ids
                .map(|id| {
                    let mut file = curseforge_paging_file(id);
                    file["isAvailable"] = false.into();
                    file
                })
                .collect();
            json(serde_json::json!({"data": files, "pagination": {"totalCount": 560, "pageSize": 50}}))
        };
        let mut script: Vec<Scripted> =
            (0..11_u64).map(|page| unavailable(page * 50..page * 50 + 50)).collect();
        script.push(unavailable(550..560));
        let api = RangeServer::new(script);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let page = c8_runtime()
            .block_on(crate::curseforge::curseforge_versions_page(
                &state,
                "98765".into(),
                None,
                None,
                "mod".into(),
                Some(0),
            ))
            .unwrap();
        assert!(page.versions.is_empty());
        assert!(!page.has_more);
        assert_eq!(api.count(), 10, "at most 500 raw files are scanned");
    }

    #[test]
    fn discover_frontend_keeps_the_webview_off_the_modrinth_api() {
        let launcher = include_str!("../../src/lib/launcher.ts");
        assert!(!launcher.contains("searchResources"), "the dead direct fetch is gone");
        assert!(!launcher.contains("api.modrinth.com"), "the WebView does not call Modrinth directly");
        let config: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = config["app"]["security"]["csp"].as_str().expect("the app CSP");
        assert!(!csp.contains("https://api.modrinth.com"), "connect-src no longer allows the API host");
        assert!(csp.contains("img-src 'self' data: blob: https:"), "cdn.modrinth.com images stay allowed");
        assert!(csp.contains("https://textures.minecraft.net"), "skin textures stay allowed");
    }

    #[test]
    fn discover_shares_the_full_server_cooldown_across_callers() {
        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        let api = RangeServer::new(vec![
            Scripted::status(429).with_headers(vec![("Retry-After", "60".into())]),
            Scripted::status(403),
        ]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let runtime = c8_runtime();
        for query in ["first", "second"] {
            let error = runtime
                .block_on(crate::curseforge::search_curseforge_for_discover(
                    &state, query.into(), "mod".into(), None, None, None, None, None,
                ))
                .err()
                .expect("a rate-limited search");
            assert_eq!(error.code, "discover.curseforgeRateLimited");
        }
        // The fixture routes both APIs to one origin.
        let error = runtime
            .block_on(search_modrinth_for_discover(&state, "", "mod", None, None, None, None, None))
            .err()
            .expect("a rate-limited search");
        assert_eq!(error.code, "discover.modrinthRateLimited");
        assert_eq!(api.count(), 1);
    }

    #[test]
    fn discover_search_failures_reach_the_page_with_mapped_codes() {
        let runtime = c8_runtime();
        // Modrinth: proxy authentication, rate limiting and a server failure
        // each map to their own code, never to the generic error.
        for (status, code) in [
            (407, "proxy.authentication"),
            (429, "discover.modrinthRateLimited"),
            (502, "discover.modrinthFailed"),
        ] {
            let (_folder, state) = discover_fixture();
            let api = RangeServer::new(vec![Scripted::status(status)]);
            let cdn = RangeServer::new(Vec::new());
            let _endpoints = Endpoints::set(&state, &api, &cdn);
            let error = runtime
                .block_on(search_modrinth_for_discover(
                    &state, "", "mod", None, None, None, None, None,
                ))
                .err()
                .expect("a failed search");
            assert_eq!(error.code, code, "HTTP {status}");
            assert_ne!(error.code, "internal.unexpected", "HTTP {status}");
            assert_eq!(api.count(), 1, "HTTP {status}");
        }
        // An invalid proxy configuration is refused before a request leaves.
        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(Vec::new());
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        state
            .update(|persisted| {
                persisted.config.proxy_mode = "custom".into();
                persisted.config.proxy_scheme = "http".into();
                persisted.config.proxy_host = "http://bad host".into();
                persisted.config.proxy_port = 8080;
                Ok(())
            })
            .unwrap();
        let error = runtime
            .block_on(search_modrinth_for_discover(
                &state, "", "mod", None, None, None, None, None,
            ))
            .err()
            .expect("an invalid proxy");
        assert_eq!(error.code, "proxy.invalidHost");
        assert_eq!(api.count(), 0);

        // CurseForge: a refused key and a missing key keep their launcher-wide
        // codes; neither becomes the generic error.
        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        let api = RangeServer::new(vec![Scripted::status(403)]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = runtime
            .block_on(crate::curseforge::search_curseforge_for_discover(
                &state, String::new(), "mod".into(), None, None, None, None, None,
            ))
            .err()
            .expect("a refused search");
        assert_eq!(error.code, "discover.curseforgeRefused");

        // A CurseForge 407 keeps the launcher's proxy-authentication text.
        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        let api = RangeServer::new(vec![Scripted::status(407)]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = runtime
            .block_on(crate::curseforge::search_curseforge_for_discover(
                &state, String::new(), "mod".into(), None, None, None, None, None,
            ))
            .err()
            .expect("a proxy-authenticated search");
        assert_eq!(error.code, "proxy.authentication");

        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(Vec::new());
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = runtime
            .block_on(crate::curseforge::search_curseforge_for_discover(
                &state, String::new(), "mod".into(), None, None, None, None, None,
            ))
            .err()
            .expect("a missing key");
        assert_eq!(error.code, "auth.serviceKeyMissing");
        assert_eq!(api.count(), 0, "a missing key sends nothing");
    }

    #[test]
    fn discover_version_pages_map_source_failures() {
        let runtime = c8_runtime();
        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(vec![Scripted::status(502)]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = runtime
            .block_on(modrinth_versions_page(
                &state,
                "fixture-project".into(),
                None,
                None,
                "mod".into(),
                Some(0),
            ))
            .err()
            .expect("a failed version page");
        assert_eq!(error.code, "discover.modrinthFailed");

        let (_folder, state) = discover_fixture();
        save_curseforge_key(&state);
        let api = RangeServer::new(vec![Scripted::status(403)]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = runtime
            .block_on(crate::curseforge::curseforge_versions_page(
                &state,
                "98765".into(),
                None,
                None,
                "mod".into(),
                Some(0),
            ))
            .err()
            .expect("a refused version page");
        assert_eq!(error.code, "discover.curseforgeRefused");
    }
}

#[cfg(test)]
mod local_metadata_regression {
    use super::*;
    use std::io::Write;
    fn with_jar(entries: &[(&str, &[u8])], verify: impl FnOnce(&Path, serde_json::Value)) {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("vx-mod-metadata-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(folder.join("mods")).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
        let _cleanup = Cleanup(folder.clone());
        let path = folder.join("mods/fixture.jar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        for (name, contents) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(contents).unwrap();
        }
        zip.finish().unwrap();
        let file = local_resource(path.clone(), ResourceKind::Mod).unwrap().unwrap();
        verify(&path, serde_json::to_value(file).unwrap());
    }

    #[test]
    fn local_mod_metadata_exposes_fabric_name_version_authors_and_safe_icon_reference() {
        with_jar(&[("fabric.mod.json", br#"{"id":"visible","name":"Visible Name","version":"3.1","authors":["Alice",{"name":"Bob"}],"icon":{"16":"assets/16.png","32":"assets/32.png"},"depends":{"minecraft":"*","fixture-api":">=1"}}"#)], |_, value| {
            assert_eq!(value["metadata"]["name"], "Visible Name");
            assert_eq!(value["metadata"]["version"], "3.1");
            assert_eq!(value["metadata"]["authors"], serde_json::json!(["Alice", "Bob"]));
            assert_eq!(value["metadata"]["dependencies"].as_array().unwrap().len(), 1);
            assert_eq!(value["metadata"]["dependencies"][0]["id"], "fixture-api");
            assert_eq!(value["metadata"]["hasIcon"], true);
            assert!(value["metadata"].get("icon").is_none());
        });
    }

    #[cfg(windows)]
    #[test]
    fn c6_metadata_is_retried_after_a_locked_jar_is_released() {
        use std::os::windows::fs::OpenOptionsExt;
        with_jar(&[("fabric.mod.json", br#"{"id":"locked","name":"Locked"}"#)], |path, _| {
            // A fresh copy so the earlier listing has not cached it.
            let copy = path.with_file_name("locked-copy.jar");
            fs::copy(path, &copy).unwrap();
            let stat = fs::symlink_metadata(&copy).unwrap();
            let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&copy).unwrap();
            assert!(crate::mod_metadata::cached_metadata(&copy, &stat).is_none());
            drop(lock);
            let unchanged = fs::symlink_metadata(&copy).unwrap();
            assert_eq!((unchanged.len(), unchanged.modified().unwrap()), (stat.len(), stat.modified().unwrap()));
            assert!(crate::mod_metadata::cached_metadata(&copy, &unchanged).is_some(),
                "a released JAR must be read again");
        });
    }

    #[test]
    fn local_mod_metadata_supports_quilt_and_both_legacy_shapes() {
        with_jar(&[("quilt.mod.json", br#"{"quilt_loader":{"id":"quilt-demo","version":"4","metadata":{"name":"Quilt Demo","contributors":{"Ana":"Owner"}},"depends":["fixture-a",{"id":"fixture-b","versions":["1","2"],"optional":true}]}}"#)], |_, value| {
            assert_eq!(value["metadata"]["loader"], "quilt");
            assert_eq!(value["metadata"]["name"], "Quilt Demo");
            assert_eq!(value["metadata"]["dependencies"][1]["kind"], "optional");
        });
        for json in [r#"[{"modid":"demo","name":"Legacy"}]"#, r#"{"modListVersion":2,"modList":[{"modid":"demo","name":"Legacy"}]}"#] {
            with_jar(&[("mcmod.info", json.as_bytes())], |_, value| {
                assert_eq!(value["metadata"]["loader"], "legacyForge");
                assert_eq!(value["metadata"]["name"], "Legacy");
            });
        }
    }

    #[test]
    fn c6_jar_version_placeholder_reads_only_the_main_manifest_section() {
        let forge = b"[[mods]]\nmodId='demo'\nversion='${file.jarVersion}'\n";
        let manifest = b"Manifest-Version: 1.0\r\nimplementation-version: 4.\r\n 2\r\n\r\nName: inner/\r\nImplementation-Version: 9\r\n";
        with_jar(&[("META-INF/mods.toml", forge), ("META-INF/MANIFEST.MF", manifest)], |_, value| {
            assert_eq!(value["metadata"]["version"], "4.2");
        });
        let entry_only = b"Manifest-Version: 1.0\r\n\r\nName: inner/\r\nImplementation-Version: 9\r\n";
        with_jar(&[("META-INF/mods.toml", forge), ("META-INF/MANIFEST.MF", entry_only)], |_, value| {
            assert_ne!(value["metadata"]["version"], "9", "an entry section's version is not the mod version");
        });
    }

    #[test]
    fn local_mod_metadata_reads_forge_and_neoforge_toml_without_a_dependency() {
        let forge = ["[[mods]]", "modId='demo'", "version='${file.jarVersion}'", "displayName = 'Demo'", "description='''First", "Second'''", "authors=[\"Ana, Jr.\", 'Bob#',] # comment", "[[mods]]", "modId='other'", "[[dependencies.demo]]", "modId='fixture-a'", "mandatory=true", "versionRange='[1,2)'", "[[dependencies.demo]]", "modId='fixture-b'", "mandatory=false"].join("\n");
        let manifest = b"Manifest-Version: 1.0\r\nImplementation-Version: 3.5\r\n";
        with_jar(&[("META-INF/mods.toml", forge.as_bytes()), ("META-INF/MANIFEST.MF", manifest)], |_, value| {
            let meta = &value["metadata"];
            assert_eq!(meta["version"], "3.5");
            assert_eq!(meta["description"], "First\nSecond");
            assert_eq!(meta["authors"], serde_json::json!(["Ana, Jr.", "Bob#"]));
            assert_eq!(meta["additionalMods"], 1);
            assert_eq!(meta["dependencies"][0]["kind"], "required");
            assert_eq!(meta["dependencies"][1]["kind"], "optional");
        });
        let neo = b"[[mods]]\nmodId='demo'\n[[dependencies.demo]]\nmodId='fixture-a'\ntype='required'\n";
        with_jar(&[("META-INF/neoforge.mods.toml", neo)], |_, value| {
            assert_eq!(value["metadata"]["loader"], "neoforge");
            assert_eq!(value["metadata"]["dependencies"][0]["kind"], "required");
        });
    }

    #[test]
    fn local_mod_metadata_keeps_file_rows_when_metadata_is_unusable() {
        let oversized = vec![b' '; 256 * 1024 + 1];
        for bytes in [b"incomplete json".as_slice(), oversized.as_slice()] {
            with_jar(&[("fabric.mod.json", bytes)], |_, value| {
                assert_eq!(value["name"], "fixture.jar");
                assert!(value.get("metadata").is_none());
            });
        }
        with_jar(&[("fabric.mod.json", br#"{"id":"demo","icon":"../x.png"}"#)], |_, value| {
            assert_eq!(value["metadata"]["hasIcon"], false);
        });
    }

    #[test]
    fn local_mod_icon_uses_only_the_selected_game_root_and_a_safe_jar_basename() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aW9sAAAAASUVORK5CYII=";
        let image = STANDARD.decode(png).unwrap();
        with_jar(&[("fabric.mod.json", br#"{"id":"demo","icon":"assets/icon.png"}"#), ("assets/icon.png", &image)], |path, value| {
            let parent = path.parent().unwrap();
            let mut data = Persisted::default();
            data.config.game_directory = parent.parent().unwrap().to_string_lossy().into_owned();
            data.config.version_isolation = false;
            assert!(value["metadata"].get("icon").is_none());
            let read = |name| read_local_mod_icon_blocking(&data, "1.21.1", None, name);
            let expected_png = format!("data:image/png;base64,{png}");
            assert_eq!(read("fixture.jar").unwrap().as_deref(), Some(expected_png.as_str()));
            assert!(read("fixture.zip").unwrap().is_none());
            assert!(read("missing.jar").unwrap().is_none());
            assert!(read("../fixture.jar").is_err());
            assert!(read("C:\\fixture.jar").is_err());
            assert!(read("fixture.jar:stream").is_err());
            assert!(read_local_mod_icon_blocking(&data, "1.21.1", Some("unknown"), "fixture.jar").is_err());
            let disabled = parent.join("fixture.jar.disabled");
            fs::copy(path, &disabled).unwrap();
            assert_eq!(read("fixture.jar.disabled").unwrap().as_deref(), Some(expected_png.as_str()));
            let outside = parent.parent().unwrap().join("outside.jar");
            fs::copy(path, &outside).unwrap();
            let linked = parent.join("linked.jar");
            #[cfg(unix)]
            let made_link = std::os::unix::fs::symlink(&outside, &linked);
            #[cfg(windows)]
            let made_link = std::os::windows::fs::symlink_file(&outside, &linked);
            #[cfg(any(unix, windows))]
            if made_link.is_ok() {
                assert!(read("linked.jar").is_err());
            }
        });
    }

    #[test]
    fn local_mod_icon_keeps_archive_limits_and_requires_a_bounded_png_header() {
        let metadata = br#"{"id":"demo","icon":"icon.png"}"#;
        let oversized_bytes = vec![0; 512 * 1024 + 1];
        let mut oversized_dimension = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        oversized_dimension.extend(1025_u32.to_be_bytes());
        oversized_dimension.extend(1_u32.to_be_bytes());
        for bad in [b"not a PNG".as_slice(), oversized_bytes.as_slice(), oversized_dimension.as_slice()] {
            with_jar(&[("fabric.mod.json", metadata), ("icon.png", bad)], |path, value| {
                assert_eq!(value["metadata"]["modId"], "demo");
                assert!(crate::mod_metadata::read_icon(path).is_none());
            });
        }
        with_jar(&[("fabric.mod.json", metadata), ("icon.png", b"not a PNG"), ("../outside.txt", b"outside")], |path, value| {
            assert_eq!(value["name"], "fixture.jar");
            assert!(value.get("metadata").is_none());
            assert!(crate::mod_metadata::read_icon(path).is_none());
        });
    }

    fn padded(bytes: &[u8], fill: u8, length: usize) -> Vec<u8> {
        let mut value = bytes.to_vec();
        value.resize(length, fill);
        value
    }

    #[test]
    fn c6_metadata_limit_is_isolated_with_valid_json() {
        let limit = 256 * 1024;
        let at_limit = padded(br#"{"id":"demo"}"#, b' ', limit);
        with_jar(&[("fabric.mod.json", &at_limit)], |_, value| {
            assert_eq!(value["metadata"]["modId"], "demo", "valid JSON of exactly 256 KiB is read");
        });
        let over = padded(br#"{"id":"demo"}"#, b' ', limit + 1);
        with_jar(&[("fabric.mod.json", &over)], |_, value| {
            assert_eq!(value["name"], "fixture.jar");
            assert!(value.get("metadata").is_none(), "one byte over the limit is not read");
        });
    }

    #[test]
    fn c6_icon_limit_is_isolated_with_valid_png() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let png = STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aW9sAAAAASUVORK5CYII=")
            .unwrap();
        let metadata = br#"{"id":"demo","icon":"icon.png"}"#;
        let limit = 512 * 1024;
        let at_limit = padded(&png, 0, limit);
        with_jar(&[("fabric.mod.json", metadata), ("icon.png", &at_limit)], |path, _| {
            assert!(crate::mod_metadata::read_icon(path).is_some(), "a valid PNG of exactly 512 KiB is read");
        });
        let over = padded(&png, 0, limit + 1);
        with_jar(&[("fabric.mod.json", metadata), ("icon.png", &over)], |path, value| {
            assert_eq!(value["metadata"]["modId"], "demo");
            assert!(crate::mod_metadata::read_icon(path).is_none(), "one byte over the limit is not read");
        });
    }

    #[test]
    fn c6_corrupt_jar_is_still_listed_without_metadata() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("vx-corrupt-jar-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("broken.jar");
        fs::write(&path, b"this is not a zip archive").unwrap();
        let listed = local_resource(path.clone(), ResourceKind::Mod);
        let _ = fs::remove_dir_all(&folder);
        let value = serde_json::to_value(listed.unwrap().unwrap()).unwrap();
        assert_eq!(value["name"], "broken.jar");
        assert!(value.get("metadata").is_none());
    }

    #[test]
    fn modrinth_search_extracts_unique_known_loaders_from_categories() {
        let categories = vec![
            "optimization".into(),
            "Fabric".into(),
            "neoforge".into(),
            "fabric".into(),
            "utility".into(),
            "Quilt".into(),
        ];
        assert_eq!(
            extract_modrinth_loaders(&categories),
            vec!["fabric", "neoforge", "quilt"]
        );
    }
}
