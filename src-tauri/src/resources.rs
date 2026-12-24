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
mod tests;

#[cfg(test)]
mod c9_wiring;

#[cfg(test)]
mod c8_wiring;

#[cfg(test)]
mod local_metadata_regression;
