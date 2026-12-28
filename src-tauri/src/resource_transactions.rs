//! A resource transaction stages a complete directory and preserves its previous contents.

use crate::{
    downloads::CANCELLED,
    errors::{AppError, AppResult},
    file_inventory::{FileRecord, REMOVED_UPDATE, collect_files},
    modrinth_api::{Version, api_json, client, compatible, modrinth_api, primary_file, project_versions, published_later, send_modrinth},
    resource_catalog::{ResourceInstall, ResourceProgress, local_resource_without_metadata},
    resource_downloads::{download_verified_progress, file_sha512, resource_sha512_checked, same_name_error},
    resource_history::{Journal, decode_journal, history_root, hold, journal_path, read_journal, save_journal},
    resource_request::{ResourceKind, identifier},
    resource_tasks::task_metadata, state::LauncherState,
    storage::{checked_absolute, linked, rename_owned_directory, retry_transient_io, safe_join, validate_id},
    version_context::MAX_METADATA_BYTES,
};
use futures_util::StreamExt;
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs, future::Future,
    io::{BufRead, BufReader, ErrorKind},
    path::{Path, PathBuf},
    sync::Arc,
};

mod batch_stage;
pub(crate) use batch_stage::{InstallTarget, WorkingFolder};

#[derive(Clone)]
struct LocalEntry {
    file_name: String,
    hash: String,
    enabled: bool,
    version: Option<Version>,
}

#[derive(Clone)]
pub(crate) struct Node {
    pub(crate) version: Version,
    pub(crate) enabled: bool,
}

/// How an unpinned required dependency project is resolved by a [`DependencySource`].
pub(crate) enum RequiredResolution {
    /// Already satisfied outside the target folder (for example, a CurseForge
    /// cross-category dependency that is enabled in its own class folder).
    SatisfiedExternal,
    /// Candidate versions for the target folder, newest first.
    Versions(Vec<Version>),
}

/// Source-specific dependency lookups. The traversal, the depth/size limit,
/// the cycle check and the incompatible-project check below are shared by the
/// Modrinth and CurseForge install paths; only these lookups differ.
#[allow(async_fn_in_trait)]
pub(crate) trait DependencySource {
    /// Resolves an unpinned required dependency project: either already
    /// satisfied outside this transaction's target folder, or newest compatible
    /// versions of `project`, newest first, so [`latest`] can prefer a release
    /// and then the newest remaining file.
    async fn resolve_required(&self, project: &str) -> Result<RequiredResolution, String>;
    /// A dependency that pins an exact version.
    async fn pinned_version(&self, project: Option<&str>, version: &str) -> Result<Version, String>;
    /// Every enabled local version of `project`; the planner decides whether
    /// one is compatible or conflicts.
    fn installed(&self, project: &str) -> Vec<Version>;
    /// Every enabled local version of `project` wherever it belongs, such as a
    /// mod an incompatible shader names; by default only `installed`.
    async fn installed_anywhere(&self, project: &str) -> Result<Vec<Version>, String> {
        Ok(self.installed(project))
    }
    /// A human-readable project label for error messages (such as incompatible
    /// or cyclic dependencies).
    async fn project_label(&self, project: &str) -> String {
        project.to_owned()
    }
}

struct ModrinthSource<'a> {
    state: &'a LauncherState,
    api: &'a reqwest::Client,
    minecraft: &'a str,
    loader: Option<&'a str>,
    locals: &'a [LocalEntry],
}

impl DependencySource for ModrinthSource<'_> {
    async fn resolve_required(&self, project: &str) -> Result<RequiredResolution, String> {
        task_metadata(self.state, project_versions(self.api, project, self.minecraft, self.loader))
            .await
            .map(RequiredResolution::Versions)
    }

    async fn pinned_version(&self, project: Option<&str>, version: &str) -> Result<Version, String> {
        identifier(version)?;
        let value: Version = task_metadata(self.state, api_json(self.api, &format!("version/{version}"), &[])).await?;
        if project.is_some_and(|project| project != value.project_id) {
            return Err("固定前置版本与项目标识不一致".into());
        }
        Ok(value)
    }

    fn installed(&self, project: &str) -> Vec<Version> {
        self.locals
            .iter()
            .filter(|entry| entry.enabled)
            .filter_map(|entry| entry.version.as_ref())
            .filter(|version| version.project_id == project)
            .cloned()
            .collect()
    }

    async fn project_label(&self, project: &str) -> String {
        self.locals
            .iter()
            .find(|entry| {
                entry.enabled
                    && entry
                        .version
                        .as_ref()
                        .is_some_and(|version| version.project_id == project)
            })
            .map(|entry| entry.file_name.clone())
            .unwrap_or_else(|| project.to_owned())
    }
}

struct Action {
    node: Node,
    destination: String,
    keep: Option<String>,
    remove: Vec<(String, String)>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUpdate {
    pub file_name: String,
    pub name: String,
    pub current_version: String,
    pub new_version: String,
    pub project_id: String,
    pub new_version_id: String,
    pub enabled: bool,
    /// "modrinth" or "curseforge".
    pub source: String,
    /// The CurseForge file id of the new version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_file_id: Option<u64>,
    /// The author forbids third-party downloads: the user downloads it by hand.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub manual_only: bool,
    /// The CurseForge project page for a manual download.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_url: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceHistory {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<crate::resource_history::batch::Item>,
    pub update_id: String,
    pub name: String,
    pub created_at: String,
    pub status: String,
    pub projects: Vec<String>,
    pub can_recover: bool,
    /// What this update still takes on the drive.
    pub size_bytes: u64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RollbackResult {
    pub update_id: String,
    pub restored_files: usize,
    pub status: String,
}

async fn identify(
    state: &LauncherState,
    api: &reqwest::Client,
    hashes: &[String],
    output: &mut HashMap<String, Version>,
) -> Result<(), String> {
    for batch in hashes.chunks(100) {
        let request = api
            .post(format!("{}/version_files", modrinth_api()))
            .json(&serde_json::json!({"hashes": batch, "algorithm":"sha512"}));
        let response = send_modrinth(request, "无法通过 Modrinth 校验本地资源身份").await?;
        if !response.status().is_success() {
            return Err(format!(
                "Modrinth 资源识别失败（HTTP {}）",
                response.status().as_u16()
            ));
        }
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| "Modrinth 资源身份数据读取失败")?;
            if bytes.len().saturating_add(chunk.len()) > MAX_METADATA_BYTES {
                return Err("Modrinth 资源身份数据过大".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        let versions: HashMap<String, Version> =
            serde_json::from_slice(&bytes).map_err(|_| "Modrinth 资源身份数据格式无效")?;
        output.extend(versions);
        state.control.checkpoint().await?;
    }
    Ok(())
}

async fn scan(
    state: &LauncherState,
    api: &reqwest::Client,
    directory: &Path,
    kind: ResourceKind,
    hashes: Option<&mut HashMap<String, String>>,
) -> Result<Vec<LocalEntry>, String> {
    let mut entries = local_entries(state, directory, kind, hashes).await?;
    identify_entries(state, api, &mut entries).await?;
    Ok(entries)
}

/// The resource files of `directory` with their SHA-512, not yet identified.
async fn local_entries(
    state: &LauncherState,
    directory: &Path,
    kind: ResourceKind,
    hashes: Option<&mut HashMap<String, String>>,
) -> Result<Vec<LocalEntry>, String> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    checked_absolute(directory)?;
    let directory = directory.to_owned();
    let check = state.control.blocking_checkpoint();
    let cache = hashes.as_deref().cloned().unwrap_or_default();
    let entries = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(directory).map_err(|_| "无法读取本地资源目录")? {
            check()?;
            let path = entry.map_err(|_| "读取资源文件失败")?.path();
            let Some((resource, _)) = local_resource_without_metadata(path.clone(), kind)? else {
                continue;
            };
            let hash = if let Some(hash) = cache.get(&resource.file_name) {
                hash.clone()
            } else {
                let file = match fs::File::open(&path) {
                    Ok(file) => file,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(_) => return Err("无法读取本地资源文件".into()),
                };
                crate::test_points::at(&path, "resource-identity");
                resource_sha512_checked(file, &check)?
            };
            entries.push(LocalEntry { file_name: resource.file_name, hash, enabled: resource.enabled, version: None });
        }
        Ok(entries)
    }).await.map_err(|error| error.to_string())??;
    if let Some(hashes) = hashes {
        hashes.extend(entries.iter().map(|entry| (entry.file_name.clone(), entry.hash.clone())));
    }
    Ok(entries)
}

async fn identify_entries(state: &LauncherState, api: &reqwest::Client, entries: &mut [LocalEntry]) -> Result<(), String> {
    // Even if a later batch fails, all copies of an already identified
    // hash must stay out of the CurseForge scan.
    let mut values = HashMap::new();
    let hashes = entries.iter().map(|entry| entry.hash.clone()).collect::<Vec<_>>();
    let result = task_metadata(state, identify(state, api, &hashes, &mut values)).await;
    for entry in entries {
        entry.version = values.get(&entry.hash).cloned();
    }
    result
}

fn latest(versions: Vec<Version>) -> Option<Version> {
    versions
        .iter()
        .find(|v| v.version_type == "release")
        .cloned()
        .or_else(|| versions.into_iter().next())
}

/// A chain longer than this is treated as a malformed dependency graph. Real
/// mods nest a handful of levels at most; the cycle check below catches loops.
const MAX_DEPENDENCY_DEPTH: usize = 16;

fn check_cycle(graph: &HashMap<String, Vec<String>>) -> Result<(), String> {
    fn visit(
        node: &str,
        graph: &HashMap<String, Vec<String>>,
        visiting: &mut HashSet<String>,
        done: &mut HashSet<String>,
    ) -> Result<(), String> {
        if done.contains(node) {
            return Ok(());
        }
        if !visiting.insert(node.into()) {
            return Err(node.into());
        }
        if let Some(edges) = graph.get(node) {
            for edge in edges {
                visit(edge, graph, visiting, done)?;
            }
        }
        visiting.remove(node);
        done.insert(node.into());
        Ok(())
    }
    let mut visiting = HashSet::new();
    let mut done = HashSet::new();
    for node in graph.keys() {
        visit(node, graph, &mut visiting, &mut done)?;
    }
    Ok(())
}

pub(crate) async fn resolve_dependency_plan(
    state: &LauncherState,
    source: &impl DependencySource,
    selected: Version,
    enabled: bool,
    minecraft: &str,
    loader: Option<&str>,
    kind: ResourceKind,
) -> Result<Vec<Node>, String> {
    Ok(resolve_with_constraints(state, source, selected, enabled, minecraft, loader, kind).await?.0)
}

async fn resolve_with_constraints(
    state: &LauncherState,
    source: &impl DependencySource,
    selected: Version,
    enabled: bool,
    minecraft: &str,
    loader: Option<&str>,
    kind: ResourceKind,
) -> Result<(Vec<Node>, crate::resource_catalog::BatchPlan), String> {
    identifier(&selected.project_id)?;
    let root = selected.project_id.clone();
    let mut nodes = HashMap::from([(
        root.clone(),
        Node {
            version: selected.clone(),
            enabled,
        },
    )]);
    let mut seen_projects = HashSet::from([root.clone()]);
    let mut external_satisfied = HashSet::new();
    let mut queue = VecDeque::from([(selected, 0_usize)]);
    let mut graph = HashMap::<String, Vec<String>>::new();
    let mut incompatible = Vec::new();
    let project_cap_error = || {
        format!(
            "{}超过 64 个项目，已停止以避免异常依赖图",
            crate::errors::RESOURCE_DEPENDENCY_LIMIT_PREFIX
        )
    };
    let depth_cap_error = || {
        format!(
            "{}超过 {MAX_DEPENDENCY_DEPTH} 层，已停止以避免异常依赖图",
            crate::errors::RESOURCE_DEPENDENCY_LIMIT_PREFIX
        )
    };
    while let Some((version, depth)) = queue.pop_front() {
        state.control.checkpoint().await?;
        if seen_projects.len() > 64 {
            return Err(project_cap_error());
        }
        if depth > MAX_DEPENDENCY_DEPTH {
            return Err(depth_cap_error());
        }
        if !compatible(&version, minecraft, loader) {
            let label = source.project_label(&version.project_id).await;
            return Err(format!(
                "{}{label}\t依赖版本 {} 与所选游戏或加载器不兼容",
                crate::errors::RESOURCE_DEPENDENCY_UNAVAILABLE_PREFIX,
                version.id
            ));
        }
        if ["server_only", "dedicated_server_only"].contains(&version.environment.as_str()) {
            return Err("依赖图包含仅服务端资源，不能安装到客户端".into());
        }
        let file = primary_file(&version)?;
        if !kind.accepts(&file.filename) {
            return Err("依赖文件类型不匹配，未修改任何资源".into());
        }
        // Check both the 64-project cap (including already-queued nodes) and
        // the depth limit BEFORE fetching any new required dependency.
        let mut declared_unseen = HashSet::new();
        for dependency in &version.dependencies {
            if dependency.dependency_type != "required" {
                continue;
            }
            if let Some(project) = dependency.project_id.as_deref() {
                if !seen_projects.contains(project) {
                    if depth >= MAX_DEPENDENCY_DEPTH {
                        return Err(depth_cap_error());
                    }
                    declared_unseen.insert(project);
                }
            } else if depth >= MAX_DEPENDENCY_DEPTH {
                return Err(depth_cap_error());
            }
        }
        if seen_projects.len().saturating_add(declared_unseen.len()) > 64 {
            return Err(project_cap_error());
        }
        for dependency in &version.dependencies {
            match dependency.dependency_type.as_str() {
                "embedded" | "optional" => continue,
                "incompatible" => {
                    incompatible.push(dependency.clone());
                    continue;
                }
                "required" => {}
                _ => return Err("依赖图出现不支持的依赖关系类型".into()),
            }
            let desired = if let Some(id) = dependency.version_id.as_deref() {
                let already_known = dependency
                    .project_id
                    .as_deref()
                    .is_some_and(|project| seen_projects.contains(project));
                if !already_known {
                    if seen_projects.len() >= 64 {
                        return Err(project_cap_error());
                    }
                    if depth >= MAX_DEPENDENCY_DEPTH {
                        return Err(depth_cap_error());
                    }
                }
                source
                    .pinned_version(dependency.project_id.as_deref(), id)
                    .await?
            } else if let Some(project) = dependency.project_id.as_deref() {
                identifier(project)?;
                if let Some(existing) = nodes.get(project) {
                    existing.version.clone()
                } else if external_satisfied.contains(project) {
                    continue;
                } else {
                    if seen_projects.len() >= 64 {
                        return Err(project_cap_error());
                    }
                    if depth >= MAX_DEPENDENCY_DEPTH {
                        return Err(depth_cap_error());
                    }
                    if let Some(existing) = source
                        .installed(project)
                        .into_iter()
                        .find(|version| compatible(version, minecraft, loader))
                    {
                        existing
                    } else {
                        match source.resolve_required(project).await? {
                            RequiredResolution::SatisfiedExternal => {
                                seen_projects.insert(project.to_owned());
                                external_satisfied.insert(project.to_owned());
                                continue;
                            }
                            RequiredResolution::Versions(versions) => match latest(versions) {
                                Some(version) => version,
                                None => {
                                    let label = source.project_label(project).await;
                                    return Err(format!(
                                        "{}{label}\t必需前置 {label} 没有兼容版本",
                                        crate::errors::RESOURCE_DEPENDENCY_UNAVAILABLE_PREFIX
                                    ));
                                }
                            },
                        }
                    }
                }
            } else {
                return Err("必需前置没有可核验的项目标识".into());
            };
            identifier(&desired.project_id)?;
            graph
                .entry(version.project_id.clone())
                .or_default()
                .push(desired.project_id.clone());
            if let Some(existing) = nodes.get(&desired.project_id) {
                if existing.version.id != desired.id {
                    return Err(format!(
                        "{}项目 {} 被要求使用两个不同版本，未修改任何资源",
                        crate::errors::RESOURCE_DEPENDENCY_CONFLICT_PREFIX,
                        desired.project_id
                    ));
                }
            } else {
                if !seen_projects.contains(&desired.project_id) && seen_projects.len() >= 64 {
                    return Err(project_cap_error());
                }
                if depth >= MAX_DEPENDENCY_DEPTH {
                    return Err(depth_cap_error());
                }
                seen_projects.insert(desired.project_id.clone());
                nodes.insert(
                    desired.project_id.clone(),
                    Node {
                        version: desired.clone(),
                        enabled: true,
                    },
                );
                queue.push_back((desired, depth + 1));
            }
        }
    }
    if let Err(cycle_node) = check_cycle(&graph) {
        let label = source.project_label(&cycle_node).await;
        return Err(format!(
            "{}{label}",
            crate::errors::RESOURCE_DEPENDENCY_CYCLE_PREFIX
        ));
    }
    let mut plan = crate::resource_catalog::BatchPlan::default();
    for dependency in incompatible {
        state.control.checkpoint().await?;
        let (project, pinned) = if let Some(id) = dependency.version_id {
            // Preserve historical Modrinth behavior: resolve the pinned version's
            // actual project even if dependency.project_id differs.
            let version = source.pinned_version(None, &id).await?;
            (version.project_id, Some(id))
        } else if let Some(project) = dependency.project_id {
            (project, None)
        } else {
            return Err("不兼容依赖没有可核验标识，无法安全继续".into());
        };
        let conflicts = |version: &Version| {
            version.project_id == project && pinned.as_ref().is_none_or(|id| id == &version.id)
        };
        if nodes
            .values()
            .any(|node| node.enabled && conflicts(&node.version))
            || source
                .installed_anywhere(&project)
                .await?
                .into_iter()
                .any(|version| {
                    !nodes.get(&version.project_id).is_some_and(|node| node.enabled) && conflicts(&version)
                })
        {
            let label = source.project_label(&project).await;
            return Err(format!(
                "{}{label}",
                crate::errors::RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX
            ));
        }
        plan.excludes.push((project, pinned));
    }
    let mut ordered: Vec<Node> = nodes.into_values().collect();
    ordered.sort_by(|a, b| a.version.project_id.cmp(&b.version.project_id));
    Ok((ordered, plan))
}

/// CurseForge identifies duplicates in the stage. Modrinth lists them in the plan.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InstallSource {
    Modrinth,
    Curseforge,
}

/// One file of a staged resource transaction. `source` is whatever the
/// source-specific downloader needs to fetch the file.
pub(crate) struct InstallEntry<T> {
    pub(crate) source: T,
    pub(crate) verify: fn(&T, &Path) -> Result<bool, String>,
    pub(crate) destination: String,
    pub(crate) keep: Option<String>,
    // Filename and SHA-512 at the time the project was identified.
    pub(crate) remove: Vec<(String, String)>,
}

/// Result of downloading or reusing one staged entry file.
pub(crate) struct StagedFile {
    pub(crate) path: PathBuf,
    /// True when the file was downloaded and written into the stage; false
    /// when an identical verified file already existed in the stage.
    pub(crate) written: bool,
}

/// Installs every entry in one staged, journaled transaction, so any failure
/// rolls back the main file and all dependencies together.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn install_entries<'a, T, F, Fut>(
    state: &Arc<LauncherState>,
    target: impl Into<InstallTarget<'a>>,
    name: &str,
    source: InstallSource,
    root_destination: String,
    projects: Vec<String>,
    entries: Vec<InstallEntry<T>>,
    kind: ResourceKind,
    progress: Option<&ResourceProgress>,
    reuse: Option<&crate::part_store::Reuse>,
    download: F,
) -> Result<ResourceInstall, String>
where
    T: Clone,
    F: Fn(T, PathBuf, PathBuf) -> Fut,
    Fut: Future<Output = Result<StagedFile, String>>,
{
    let target = target.into();
    let directory = target.path;
    let dependency_count = entries.len().saturating_sub(1);
    if entries
        .iter()
        .all(|entry| entry.keep.is_some() && entry.remove.is_empty())
    {
        return Ok(ResourceInstall {
            name: name.into(),
            file_name: root_destination.clone(),
            path: directory.join(&root_destination).to_string_lossy().into_owned(),
            warning: Some("资源及其必需前置已是选定版本。".into()),
            update_id: None,
            dependency_count,
            changed_count: 0,
            already_installed: true,
            kept_files: Vec::new(),
            batch_plan: Default::default(),
            verified_updates: Vec::new(),
        });
    }
    let entries = entries.as_slice();
    let target = target.with_destinations(entries.iter().filter(|entry| entry.keep.is_none()).map(|entry| entry.destination.clone()));
    let (id, (changed, replaced)) = stage_commit_checked(
        state,
        target,
        name,
        projects,
        progress,
        reuse,
        |before, after, next| {
            let files: HashMap<_, _> = after.iter().map(|file| (file.relative.as_str(), file)).collect();
            for entry in entries {
                // A reused CurseForge file can have different casing or Unicode
                // normalization on disk. Let the filesystem resolve its name.
                if (source == InstallSource::Modrinth || entry.keep.is_some())
                    && !files.contains_key(entry.destination.as_str())
                {
                    return false;
                }
                let Ok(path) = safe_join(next, &entry.destination) else { return false };
                if !path.is_file() || !(entry.verify)(&entry.source, &path).unwrap_or(false) {
                    return false;
                }
            }
            if source == InstallSource::Curseforge {
                return true;
            }
            let removed: HashSet<_> = entries.iter().flat_map(|entry| &entry.remove).map(|(file, _)| file).collect();
            before.iter().all(|old| {
                removed.contains(&old.relative) || files.get(old.relative.as_str()) == Some(&old)
            })
        },
        |next, removed| async move {
            let mut changed = 0;
            for entry in entries {
                state.control.checkpoint().await?;
                for (file, hash) in &entry.remove {
                    let from = safe_join(&next, file)?;
                    let to = safe_join(&removed, file)?;
                    if !from.is_file() || file_sha512(&from)? != *hash {
                        return Err(crate::errors::RESOURCE_PLAN_CHANGED.into());
                    }
                    fs::rename(from, to).map_err(|e| e.to_string())?;
                }
                if entry.keep.is_some() {
                    continue;
                }
                let target = safe_join(&next, &entry.destination)?;
                if source == InstallSource::Modrinth && target.try_exists().map_err(|e| e.to_string())? {
                    return Err(same_name_error(&entry.destination));
                }
                let installed = download(entry.source.clone(), next.clone(), removed.clone()).await?;
                let same_name = installed.path == target;
                if !same_name {
                    rename_staged(&installed.path, &target, reuse)?;
                }
                if installed.written || !same_name {
                    changed += 1;
                }
            }
            if kind == ResourceKind::Mod && source == InstallSource::Modrinth {
                for entry in entries {
                    let target = safe_join(&next, &entry.destination)?;
                    if crate::resource_request::resource_file_name(&entry.destination).1 {
                        crate::mod_metadata::refuse_duplicate_mod(&target, &next, &target)?;
                    }
                    for (name, _) in &entry.remove {
                        crate::mod_metadata::check_parked_bundle(
                            &safe_join(&removed, name)?, name, &target,
                        )?;
                    }
                }
            }
            // The staged-replaced folder holds files this install moved aside.
            let mut replaced = fs::read_dir(&removed)
                .map_err(|e| e.to_string())?
                .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
                .collect::<std::io::Result<Vec<_>>>()
                .map_err(|e| e.to_string())?;
            replaced.sort();
            Ok((changed, replaced))
        },
    )
    .await?;
    let mut notices = Vec::new();
    if dependency_count > 0 {
        notices.push(format!(
            "已校验 {dependency_count} 个必需前置，本次新增或更新 {changed} 个资源"
        ));
    }
    if !replaced.is_empty() {
        notices.push(format!(
            "已替换 {}，可在更新历史中回滚",
            replaced.join("、")
        ));
    }
    if kind == ResourceKind::Shader {
        notices.push("光影仍需在游戏中配合 Iris、OptiFine 或兼容加载器启用".into());
    }
    Ok(ResourceInstall {
        name: name.into(),
        file_name: root_destination.clone(),
        path: directory.join(&root_destination).to_string_lossy().into_owned(),
        warning: (!notices.is_empty()).then(|| notices.join("；")),
        update_id: Some(id),
        dependency_count,
        changed_count: changed,
        already_installed: false,
        kept_files: entries.iter().filter_map(|entry| entry.keep.as_ref())
            .map(|name| format!("{}/{name}", kind.folder())).collect(),
        batch_plan: Default::default(),
        verified_updates: Vec::new(),
    })
}

fn actions(nodes: Vec<Node>, locals: &[LocalEntry]) -> Result<Vec<Action>, String> {
    let mut output = Vec::new();
    let mut targets = HashSet::new();
    for node in nodes {
        let file = primary_file(&node.version)?;
        let keep = locals
            .iter()
            .find(|entry| {
                entry.enabled == node.enabled
                    && entry.hash.eq_ignore_ascii_case(&file.hashes.sha512)
                    && entry
                        .version
                        .as_ref()
                        .is_some_and(|v| v.project_id == node.version.project_id)
            })
            .map(|e| e.file_name.clone());
        let destination = keep.clone().unwrap_or_else(|| {
            format!(
                "{}{}",
                file.filename,
                if node.enabled { "" } else { ".disabled" }
            )
        });
        validate_id(&destination)?;
        if !targets.insert(destination.to_lowercase())
            || (!node.enabled && keep.is_none() && !targets.insert(file.filename.to_lowercase()))
        {
            return Err("两个依赖项目需要同名文件，无法安全安装".into());
        }
        let mut remove = Vec::new();
        for entry in locals {
            if entry.enabled == node.enabled
                && entry.version.as_ref().is_some_and(|v| v.project_id == node.version.project_id)
            {
                if keep.as_deref() != Some(entry.file_name.as_str()) {
                    remove.push((entry.file_name.clone(), entry.hash.clone()));
                }
            } else if keep.is_none() && (entry.file_name.eq_ignore_ascii_case(&destination)
                || entry.file_name.eq_ignore_ascii_case(&file.filename))
            {
                return Err(same_name_error(&entry.file_name));
            }
        }
        output.push(Action {
            node,
            destination,
            keep,
            remove,
        });
    }
    Ok(output)
}

/// Earlier versions could leave a transaction folder behind when an install
/// failed before its journal was written. A missing journal alone does not
/// distinguish those copies from a parked original. Inspect only ordinary
/// UUID directories older than `min_age`, since another launcher sharing
/// this game root may be staging a younger one right now.
fn sweep_unjournaled(root: &Path, min_age: std::time::Duration) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !uuid::Uuid::parse_str(name).is_ok_and(|id| id.hyphenated().to_string() == name) {
            continue;
        }
        let path = entry.path();
        let Ok(stat) = fs::symlink_metadata(&path) else { continue };
        let old = stat
            .modified()
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age >= min_age);
        if !stat.is_dir() || linked(&stat) || !old {
            continue;
        }
        match fs::symlink_metadata(path.join("journal.json")) {
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                eprintln!("[voxelight/resources] kept {}: {error}", path.display());
                continue;
            }
        }
        let staging_only = fs::read_dir(&path).is_ok_and(|mut children| children.all(|child| {
            child.is_ok_and(|child| {
                matches!(child.file_name().to_str(), Some("next" | "staged-replaced"))
                    && fs::symlink_metadata(child.path()).is_ok_and(|m| m.is_dir() && !linked(&m))
            })
        }));
        if !staging_only {
            eprintln!("[voxelight/resources] kept unrecognized transaction {}", path.display());
            continue;
        }
        // Never recursively remove the transaction root. A late park must survive.
        for name in ["next", "staged-replaced"] {
            let _ = fs::remove_dir_all(path.join(name));
        }
        let _ = fs::remove_dir(&path);
    }
}

fn stage_kept_every_file(before: &[FileRecord], next: &[FileRecord], parked: &[FileRecord]) -> bool {
    let mut kept: HashMap<(u64, &str), usize> = HashMap::new();
    for record in next.iter().chain(parked) {
        *kept.entry((record.size, record.sha256.as_str())).or_default() += 1;
    }
    for record in before {
        match kept.get_mut(&(record.size, record.sha256.as_str())) {
            Some(count) if *count > 0 => *count -= 1,
            _ => return false,
        }
    }
    true
}

fn inventory(directory: &Path) -> Result<Vec<FileRecord>, String> {
    if directory.exists() {
        collect_files(directory)
    } else {
        Ok(Vec::new())
    }
}

/// Commit cannot be cancelled between the two directory renames.
fn commit_using(
    directory: &Path,
    transaction: &Path,
    path: &Path,
    journal: &mut Journal,
    publish: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    commit_parking_using(directory, transaction, path, journal, rename_to_vacant, publish)
}

fn commit_parking_using(
    directory: &Path,
    transaction: &Path,
    path: &Path,
    journal: &mut Journal,
    park: impl FnOnce(&Path, &Path) -> Result<(), String>,
    publish: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let preflight = (|| -> Result<_, String> {
        checked_absolute(directory)?;
        checked_absolute(transaction)?;
        let next = safe_join(transaction, "next")?;
        let before = safe_join(transaction, "before")?;
        let expected_before = journal.before_exists.then_some(&journal.before);
        if snapshot(directory)?.as_ref() != expected_before {
            return Err("下载期间原资源目录发生变化，已停止提交".into());
        }
        if snapshot(&next)?.as_ref() != Some(&journal.after) {
            return Err("暂存目录校验失败，原资源未改变".into());
        }
        if present(&before)? {
            return Err("事务备份目录已存在，原资源未改变".into());
        }
        journal.status = if journal.before_exists { "parking" } else { "committing" }.into();
        save_journal(path, journal)?;
        Ok((next, before))
    })();
    let (next, before) = match preflight {
        Ok(paths) => paths,
        Err(error) => {
            // No live files have moved yet. End a known aborted attempt;
            // keep staged recoverable when interrupted or if logging fails.
            journal.status = "failed".into();
            let _ = save_journal(path, journal);
            return Err(error);
        }
    };
    if journal.before_exists {
        if let Err(error) = park(directory, &before) {
            journal.status = "failed".into();
            let _ = save_journal(path, journal);
            return Err(format!(
                "资源目录被占用或无重命名权限，原目录未改变：{error}。请关闭游戏后重试。"
            ));
        }
        // A concurrent edit during staging moved with the live tree. Never
        // publish over it, and keep the actual inventory for a later recovery.
        let parked = snapshot(&before);
        if !matches!(&parked, Ok(Some(files)) if files == &journal.before) {
            if rename_to_vacant(&before, directory).is_ok() {
                journal.status = "failed".into();
                let _ = save_journal(path, journal);
                return Err("下载期间原资源目录发生变化，已停止提交".into());
            }
            if let Ok(Some(files)) = parked {
                journal.before = files;
                journal.status = "recoveryRequired".into();
                save_journal(path, journal)?;
            }
            // An unreadable tree stays in the durable pre-publication phase.
            return Err("提交资源失败，需从事务 before 目录恢复，所有副本已保留".into());
        }
    }
    if let Err(error) = (|| {
        if present(directory)? {
            return Err("发布期间出现新的资源目录，已保留原有文件".into());
        }
        if journal.before_exists {
            journal.status = "committing".into();
            save_journal(path, journal)?;
        }
        publish(&next, directory).map_err(|error| error.to_string())
    })() {
        let rollback = if journal.before_exists {
            rename_to_vacant(&before, directory)
        } else {
            Ok(())
        };
        journal.status = if rollback.is_ok() {
            "failed"
        } else {
            "recoveryRequired"
        }
        .into();
        let _ = save_journal(path, journal);
        return Err(format!(
            "提交资源失败，{}：{error}",
            if rollback.is_ok() {
                "原目录已恢复"
            } else {
                "需从事务 before 目录恢复，所有副本已保留"
            }
        ));
    }
    journal.status = "committed".into();
    if let Err(error) = save_journal(path, journal) {
        let failed = safe_join(transaction, "uncommitted")?;
        let move_new = rename_to_vacant(directory, &failed);
        let restored = move_new.is_ok()
            && (!journal.before_exists || rename_to_vacant(&before, directory).is_ok());
        return Err(format!(
            "资源事务日志写入失败，{}：{error}",
            if restored {
                "已回滚原目录"
            } else {
                "副本已保留，需手动恢复"
            }
        ));
    }
    Ok(())
}

#[derive(Copy, Clone)]
enum Recovery {
    Commit,
    Rollback,
}

fn snapshot(directory: &Path) -> Result<Option<Vec<FileRecord>>, String> {
    checked_absolute(directory)?;
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_dir() || linked(&metadata) {
        return Err("事务副本不是普通目录，已保留所有文件".into());
    }
    collect_files(directory).map(Some)
}

fn present(path: &Path) -> Result<bool, String> {
    checked_absolute(path)?;
    path.try_exists().map_err(|error| error.to_string())
}

fn recovery_kind(journal: &Journal, transaction: &Path) -> Result<Option<Recovery>, String> {
    match journal.status.as_str() {
        "staged" | "parking" | "committing" | "recoveryRequired" => Ok(Some(Recovery::Commit)),
        "rollingBack" => Ok(Some(Recovery::Rollback)),
        // A pre-existing launcher could save "committed" even when it failed to put
        // rolled-forward back. Its nonterminal filesystem marker survives that write.
        "committed" if present(&safe_join(transaction, "rolled-forward")?)? => {
            Ok(Some(Recovery::Rollback))
        }
        "committed" | "failed" | "recovered" | "rolledBack" => Ok(None),
        _ => Err("未知的资源事务状态，已保留所有目录".into()),
    }
}

struct RecoveryPlan {
    preserve_live: Option<PathBuf>,
    restore_before: Option<PathBuf>,
    create_empty: bool,
}

impl RecoveryPlan {
    fn new() -> Self {
        Self {
            preserve_live: None,
            restore_before: None,
            create_empty: false,
        }
    }

    fn execute(
        self,
        live: &Path,
        mut move_directory: impl FnMut(&Path, &Path) -> Result<(), String>,
        journal: &mut Journal,
        mut save: impl FnMut(&Journal) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(destination) = self.preserve_live {
            move_directory(live, &destination)
                .map_err(|error| format!("无法保留中断后的资源目录：{error}"))?;
            // A writer can finish after the live inventory but before the move.
            // Never let history cleanup claim those files as our own.
            let parked = snapshot(&destination);
            if !matches!(&parked, Ok(Some(files)) if files == &journal.after) {
                let mut retry_marker = false;
                if journal.status == "rollingBack" {
                    if let Ok(Some(files)) = &parked {
                        // Keep the original after inventory intact. The fingerprint
                        // only authorizes returning this tree, never discarding it.
                        journal.returning_inventory = Some(inventory_digest(files)?);
                        retry_marker = save(journal).is_err();
                    }
                }
                // Still try to return the files if the marker write failed.
                // A successful return can persist the committed state directly.
                if move_directory(&destination, live).is_err() {
                    if retry_marker { let _ = save(journal); }
                    return Err(crate::errors::RESOURCE_RECOVERY_INCOMPLETE.into());
                }
                if journal.status == "rollingBack" {
                    journal.returning_inventory = None;
                    journal.status = "committed".into();
                    save(journal).map_err(|_| crate::errors::RESOURCE_RECOVERY_INCOMPLETE)?;
                }
                return Err(crate::errors::RESOURCE_RECOVERY_CONFLICT.into());
            }
        }
        if let Some(source) = self.restore_before {
            move_directory(&source, live)
                .map_err(|error| format!("无法恢复中断前资源目录：{error}"))?;
        }
        if self.create_empty {
            fs::create_dir(live).map_err(|error| format!("无法恢复空资源目录：{error}"))?;
        }
        Ok(())
    }
}

fn rename_to_vacant(from: &Path, to: &Path) -> Result<(), String> {
    if present(to)? {
        return Err("目标目录已存在，未覆盖任何文件".into());
    }
    rename_owned_directory(from, to).map_err(|error| error.to_string())
}

fn plan_commit_recovery(
    live: &Path,
    transaction: &Path,
    journal: &mut Journal,
) -> Result<RecoveryPlan, String> {
    let mut plan = RecoveryPlan::new();
    let before = safe_join(transaction, "before")?;
    let next = safe_join(transaction, "next")?;
    let interrupted = safe_join(transaction, "interrupted")?;
    let uncommitted = safe_join(transaction, "uncommitted")?;
    let forward = safe_join(transaction, "rolled-forward")?;
    if present(&forward)? {
        return Err("提交和回滚副本同时存在，已保留所有文件".into());
    }
    if journal.status == "staged" {
        // A staged journal is persisted before any change to live. Abandon the
        // staging without treating an unrelated later edit as part of this update.
        if [&before, &interrupted, &uncommitted]
            .into_iter()
            .try_fold(false, |found, path| {
                present(path).map(|exists| found || exists)
            })?
        {
            return Err("待提交事务的副本状态异常，已保留所有文件".into());
        }
        return Ok(plan);
    }

    let original = snapshot(&before)?;
    let active = snapshot(live)?;
    let saved = snapshot(&interrupted)?;
    let legacy_saved = snapshot(&uncommitted)?;
    if saved.is_some() && legacy_saved.is_some()
        || saved
            .iter()
            .chain(legacy_saved.iter())
            .any(|copy| copy != &journal.after)
    {
        return Err("中断事务的新资源副本校验失败，已保留所有文件".into());
    }

    if journal.status == "parking" {
        // The new tree cannot have been published in this phase. An edit
        // after preflight belongs to the original, wherever the rename left it.
        if journal.before_exists && present(&next)? && saved.is_none() && legacy_saved.is_none() {
            match (original, active) {
                (Some(files), None) => {
                    journal.before = files;
                    plan.restore_before = Some(before);
                    return Ok(plan);
                }
                (None, Some(files)) => {
                    journal.before = files;
                    return Ok(plan);
                }
                _ => {}
            }
        }
        return Err("当前资源目录与中断提交的记录不相符，已保留所有文件".into());
    }

    if journal.before_exists {
        // Before the first rename or after the original was already put back.
        if original.is_none() && active.as_ref() == Some(&journal.before) {
            return Ok(plan);
        }
        if original.as_ref() != Some(&journal.before) {
            return Err("中断事务的原始备份校验失败，停止恢复".into());
        }
        plan.restore_before = Some(before);
    } else if original.is_some() || !journal.before.is_empty() {
        return Err("中断事务的原目录存在状态不符合记录，已保留所有文件".into());
    }

    if let Some(active) = active {
        if active != journal.after || present(&next)? || saved.is_some() || legacy_saved.is_some() {
            return Err("当前资源目录与中断提交的记录不相符，已保留所有文件".into());
        }
        // Only displace verified new files after verifying the old backup above.
        plan.preserve_live = Some(interrupted);
    }
    Ok(plan)
}

fn inventory_digest(files: &[FileRecord]) -> Result<String, String> {
    let bytes = serde_json::to_vec(files).map_err(|error| error.to_string())?;
    Ok(crate::storage::sha256_bytes(&bytes))
}

fn plan_rollback(
    live: &Path,
    transaction: &Path,
    journal: &Journal,
) -> Result<RecoveryPlan, String> {
    let mut plan = RecoveryPlan::new();
    let before = safe_join(transaction, "before")?;
    let forward = safe_join(transaction, "rolled-forward")?;
    let active = snapshot(live)?;
    let original = snapshot(&before)?;
    let displaced = snapshot(&forward)?;
    if let Some(displaced) = displaced {
        if displaced != journal.after {
            return Err("回滚前的资源副本校验失败，已保留所有目录".into());
        }
        if original.is_none()
            && (journal.before_exists && active.as_ref() == Some(&journal.before)
                || !journal.before_exists
                    && journal.before.is_empty()
                    && active.as_ref().is_some_and(Vec::is_empty))
        {
            // The last data move succeeded, but the terminal journal write did not.
            return Ok(plan);
        }
        if active.is_some() {
            return Err("当前资源目录在回滚期间发生变化，已保留所有文件".into());
        }
        // Instance ZIPs omit empty directories. Only rebuild an empty original
        // after verifying the parked update and both vacant paths above.
        if journal.before_exists && journal.before.is_empty() && original.is_none() {
            plan.create_empty = true;
            return Ok(plan);
        }
    } else if active.as_ref() == Some(&journal.after) {
        plan.preserve_live = Some(forward);
    } else {
        return Err("资源目录在该操作后发生变化。为保留后来添加或修改的文件，拒绝自动回滚；被替换的文件仍保存在历史记录的 before 中。".into());
    }

    if journal.before_exists {
        if original.as_ref() != Some(&journal.before) {
            return Err("原始资源备份校验失败，未改变当前目录".into());
        }
        plan.restore_before = Some(before);
    } else if original.is_none() && journal.before.is_empty() {
        plan.create_empty = true;
    } else {
        return Err("回滚原目录存在状态不符合记录，已保留所有文件".into());
    }
    Ok(plan)
}

fn result(journal: Journal) -> RollbackResult {
    RollbackResult {
        update_id: journal.id,
        restored_files: journal.before.len(),
        status: journal.status,
    }
}

fn recovery_conflict(error: impl Into<String>) -> AppError {
    AppError::new(crate::errors::RESOURCE_RECOVERY_CONFLICT).with_detail(error)
}

fn recovery_incomplete(error: impl Into<String>) -> AppError {
    AppError::new(crate::errors::RESOURCE_RECOVERY_INCOMPLETE).with_detail(error)
}

pub(super) fn recover_one(live: &Path, id: &str) -> AppResult<RollbackResult> {
    let _held = hold(&history_root(live).map_err(recovery_conflict)?).map_err(recovery_conflict)?;
    recover_one_using(live, id, rename_to_vacant, save_journal)
}

fn recover_one_using(
    live: &Path,
    id: &str,
    mut move_directory: impl FnMut(&Path, &Path) -> Result<(), String>,
    mut save: impl FnMut(&Path, &Journal) -> Result<(), String>,
) -> AppResult<RollbackResult> {
    let path = journal_path(&history_root(live).map_err(recovery_conflict)?, id)
        .map_err(recovery_conflict)?;
    let transaction = path
        .parent()
        .ok_or_else(|| recovery_conflict("事务目录无效"))?;
    let mut journal = read_journal(&path, live).map_err(recovery_conflict)?;
    let Some(kind) = recovery_kind(&journal, transaction).map_err(recovery_conflict)? else {
        // Retrying a completed recovery is idempotent, but an ordinary commit
        // or failure should never be reported to the user as recovered.
        return if ["recovered", "rolledBack"].contains(&journal.status.as_str()) {
            Ok(result(journal))
        } else {
            Err(AppError::new(crate::errors::RESOURCE_RECOVERY_NOT_NEEDED))
        };
    };
    if journal.status == "rollingBack" {
        if let Some(expected) = &journal.returning_inventory {
            let forward = safe_join(transaction, "rolled-forward").map_err(recovery_conflict)?;
            let parked = snapshot(&forward).map_err(recovery_conflict)?;
            let active = snapshot(live).map_err(recovery_conflict)?;
            match (parked, active) {
                (Some(files), None) if inventory_digest(&files).as_ref() == Ok(expected) => {
                    move_directory(&forward, live).map_err(recovery_incomplete)?;
                }
                // The return succeeded before an interrupted journal write.
                (None, Some(files)) if inventory_digest(&files).as_ref() == Ok(expected) => {}
                _ => return Err(AppError::new(crate::errors::RESOURCE_RECOVERY_CONFLICT)),
            }
            journal.returning_inventory = None;
            journal.status = "committed".into();
            save(&path, &journal).map_err(recovery_incomplete)?;
            return Ok(RollbackResult { update_id: journal.id, restored_files: 0, status: journal.status });
        }
    }
    let plan = match kind {
        Recovery::Commit => plan_commit_recovery(live, transaction, &mut journal),
        Recovery::Rollback => plan_rollback(live, transaction, &journal),
    }
    .map_err(recovery_conflict)?;
    if matches!(kind, Recovery::Rollback) && journal.status == "committed" {
        // Convert the legacy marker before a recovery move could change its topology.
        journal.status = "rollingBack".into();
        save(&path, &journal).map_err(recovery_incomplete)?;
    }
    plan.execute(live, move_directory, &mut journal, |row| save(&path, row))
        .map_err(|error| if error == crate::errors::RESOURCE_RECOVERY_CONFLICT {
            recovery_conflict(error)
        } else {
            recovery_incomplete(error)
        })?;
    journal.status = match kind {
        Recovery::Commit => "recovered",
        Recovery::Rollback => "rolledBack",
    }
    .into();
    save(&path, &journal).map_err(recovery_incomplete)?;
    Ok(result(journal))
}

fn has_copy(transaction: &Path, name: &str) -> bool {
    fs::symlink_metadata(transaction.join(name)).is_ok_and(|meta| meta.is_dir() && !linked(&meta))
}

fn parked_transaction(directory: &Path, transaction: &Path) -> bool {
    let inspect = |name: &str| match retry_transient_io(|| fs::symlink_metadata(transaction.join(name))) {
        Ok(meta) if meta.is_dir() && !linked(&meta) => Some(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Some(false),
        _ => None,
    };
    let (Some(forward), Some(before)) = (inspect("rolled-forward"), inspect("before")) else {
        return true;
    };
    if !forward && !before {
        return false;
    }
    let path = transaction.join("journal.json");
    if checked_absolute(&path).is_err() {
        return true;
    }
    retry_transient_io(|| {
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || linked(&meta) {
            return Ok(true);
        }
        // Finished rows have the status before both inventories.
        let mut reader = BufReader::new(fs::File::open(&path)?);
        for line in reader.fill_buf()?.split(|&b| b == b'\n') {
            match line {
                b"  \"status\": \"committed\"," if !forward => return Ok(false),
                b"  \"status\": \"failed\"," | b"  \"status\": \"rolledBack\"," | b"  \"status\": \"recovered\"," => return Ok(false),
                _ => {}
            }
        }
        let journal = decode_journal(reader, &path, directory)?;
        Ok(match journal.status.as_str() {
            "parking" | "committing" | "recoveryRequired" => journal.before_exists && before,
            "rollingBack" | "committed" => forward,
            _ => false,
        })
    })
    // An unreadable file may describe parked resources. Ignore missing or damaged records.
    .unwrap_or_else(|error| !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::InvalidData))
}

pub(crate) const LOCAL_IMPORT_RECORD: &str = ".launcher-local-import.json";

pub(crate) fn require_no_local_import(game: &Path) -> Result<(), String> {
    match retry_transient_io(|| fs::symlink_metadata(game.join(LOCAL_IMPORT_RECORD))) {
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Ok(()),
        _ => Err(crate::errors::LOCAL_IMPORT_PENDING.into()),
    }
}

pub(crate) fn require_launch_ready(game: &Path) -> Result<(), String> {
    require_no_local_import(game)?;
    crate::resource_history::batch::require_idle(game)?;
    legacy_launch_ready(game)
}

// Keep this check compatible with the last launcher without batch support.
pub(crate) fn legacy_launch_ready(game: &Path) -> Result<(), String> {
    crate::resource_deletion::require_no_deletions(game)?;
    for kind in [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader] {
        let directory = game.join(kind.folder());
        let pending = crate::errors::RESOURCE_RECOVERY_REQUIRED;
        let root = history_root(&directory).map_err(|_| pending)?;
        let entries = match retry_transient_io(|| fs::read_dir(&root)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(pending.into()),
        };
        for entry in entries {
            let entry = entry.map_err(|_| pending)?;
            if uuid::Uuid::parse_str(&entry.file_name().to_string_lossy()).is_err() {
                continue;
            }
            let meta = retry_transient_io(|| entry.metadata()).map_err(|_| pending)?;
            if linked(&meta) || meta.is_dir() && parked_transaction(&directory, &entry.path()) {
                return Err(pending.into());
            }
        }
    }
    Ok(())
}

pub(crate) fn require_no_pending(directory: &Path) -> Result<(), String> {
    let game = directory.parent().ok_or("资源目录无效")?;
    require_no_local_import(game)?;
    crate::resource_history::batch::require_idle(game)?;
    crate::resource_deletion::require_no_deletions(game)?;
    if read_history(directory, true)?.iter().any(|entry| entry.can_recover) {
        return Err(crate::errors::RESOURCE_RECOVERY_REQUIRED.into());
    }
    Ok(())
}

#[cfg(test)]
fn recover(directory: &Path) -> Result<(), String> {
    for row in read_history(directory, true)? {
        if row.can_recover {
            recover_one(directory, &row.update_id)
                .map_err(|error| error.detail.unwrap_or(error.code))?;
        }
    }
    Ok(())
}

pub(super) async fn preflight(
    state: &LauncherState,
    api: &reqwest::Client,
    selected: Version,
    minecraft: &str,
    loader: Option<&str>,
    kind: ResourceKind,
) -> Result<(), String> {
    let source = ModrinthSource {
        state,
        api,
        minecraft,
        loader,
        locals: &[],
    };
    resolve_dependency_plan(state, &source, selected, true, minecraft, loader, kind).await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn install(
    state: &Arc<LauncherState>,
    directory: &Path,
    minecraft: &str,
    loader: Option<&str>,
    name: &str,
    selected: Version,
    kind: ResourceKind,
    enabled: bool,
    progress: Option<&ResourceProgress>,
) -> Result<ResourceInstall, String> {
    if let Some(progress) = progress {
        progress.stage(state, "resource-plan", "检查资源及必需前置");
    }
    require_no_pending(directory)?;
    let api = client(state, false)?;
    let locals = scan(state, &api, directory, kind, None).await?;
    let source = ModrinthSource {
        state,
        api: &api,
        minecraft,
        loader,
        locals: &locals,
    };
    install_from_scan(state, directory.into(), source, name, selected, kind, enabled, progress).await
}

#[allow(clippy::too_many_arguments)]
async fn install_from_scan(
    state: &Arc<LauncherState>,
    target: InstallTarget<'_>,
    source: ModrinthSource<'_>,
    name: &str,
    selected: Version,
    kind: ResourceKind,
    enabled: bool,
    progress: Option<&ResourceProgress>,
) -> Result<ResourceInstall, String> {
    let directory = target.path;
    let root_project = selected.project_id.clone();
    let (nodes, mut batch_plan) = resolve_with_constraints(
        state, &source, selected, enabled, source.minecraft, source.loader, kind,
    ).await?;
    // A transitive exact pin overrides any looser requirement for the same version.
    let exact: HashSet<_> = nodes.iter().flat_map(|node| &node.version.dependencies)
        .filter(|dependency| dependency.dependency_type == "required")
        .filter_map(|dependency| dependency.version_id.clone()).collect();
    let plan = actions(nodes, source.locals)?;
    for action in plan.iter().filter(|action| action.node.enabled) {
        let version = &action.node.version;
        if let Some(name) = &action.keep {
            if version.project_id != root_project && !exact.contains(&version.id) {
                batch_plan.flexible.push((version.project_id.clone(), format!("{}/{name}", kind.folder())));
            }
        }
        batch_plan.enabled.push((version.project_id.clone(), version.id.clone()));
        if action.keep.is_none() {
            batch_plan.replacements.push((version.project_id.clone(), version.id.clone(),
                format!("{}/{}", kind.folder(), action.destination)));
        }
        for (name, _) in &action.remove {
            if let Some(old) = source.locals.iter().find(|entry| &entry.file_name == name).and_then(|entry| entry.version.as_ref()) {
                batch_plan.removed.push((old.project_id.clone(), old.id.clone(), format!("{}/{name}", kind.folder())));
                batch_plan.restore_excludes.extend(old.dependencies.iter()
                    .filter(|dependency| dependency.dependency_type == "incompatible")
                    .map(|dependency| (dependency.project_id.clone(), dependency.version_id.clone())));
                batch_plan.restore_pins.extend(old.dependencies.iter()
                    .filter(|dependency| dependency.dependency_type == "required")
                    .filter_map(|dependency| dependency.version_id.clone()));
            }
        }
    }
    if let Some(progress) = progress {
        let sizes = plan.iter().map(|action| {
            primary_file(&action.node.version).map(|file| (file.size, action.keep.is_some()))
        }).collect::<Result<Vec<_>, _>>()?;
        progress.begin_plan(state, sizes.into_iter())?;
    }
    let root_destination = plan
        .iter()
        .find(|action| action.node.version.project_id == root_project)
        .map(|action| action.destination.clone())
        .ok_or("缺少根资源计划")?;
    let projects = plan
        .iter()
        .map(|action| action.node.version.project_id.clone())
        .collect();
    let entries: Vec<_> = plan
        .into_iter()
        .map(|action| InstallEntry {
            source: action.node.version,
            verify: |version, path| {
                let file = primary_file(version)?;
                Ok(fs::metadata(path).map_err(|e| e.to_string())?.len() == file.size
                    && file_sha512(path)?.eq_ignore_ascii_case(&file.hashes.sha512))
            },
            destination: action.destination,
            keep: action.keep,
            remove: action.remove,
        })
        .collect();
    if entries
        .iter()
        .all(|entry| entry.keep.is_some() && entry.remove.is_empty())
    {
        return Ok(ResourceInstall {
            name: name.into(),
            file_name: root_destination.clone(),
            path: directory.join(&root_destination).to_string_lossy().into_owned(),
            warning: Some("资源及其必需前置已是选定版本。".into()),
            update_id: None,
            dependency_count: entries.len().saturating_sub(1),
            changed_count: 0,
            already_installed: true,
            kept_files: Vec::new(),
            batch_plan: Default::default(),
            verified_updates: Vec::new(),
        });
    }
    // Parts live beside the game folder, not in next/: they outlive a failed stage.
    let parts = crate::resource_downloads::resource_parts(state, directory).map(crate::part_store::Reuse::new);
    let reuse = parts.as_ref();
    let install_state = state.clone();
    let download = move |version: Version, next: PathBuf, _: PathBuf| {
        let state = install_state.clone();
        async move {
            let file = primary_file(&version)?;
            let raw = safe_join(&next, &file.filename)?;
            if raw.try_exists().map_err(|e| e.to_string())? {
                return Err(same_name_error(&file.filename));
            }
            let path = download_verified_progress(
                &state,
                file,
                &next,
                reuse,
                kind,
                client(&state, true)?,
                progress,
            )
            .await?;
            Ok(StagedFile {
                path,
                written: true,
            })
        }
    };
    // Each removal belongs to the same identified project and enabled
    // state as its replacement. Only return this proof after verification.
    let verified = entries.iter().flat_map(|entry| {
        entry.remove.iter().map(|(name, _)| {
            let version = &entry.source;
            let label = if version.name.is_empty() { &version.project_id } else { &version.name };
            (name.clone(), version.id.clone(), label.clone())
        })
    }).collect();
    let mut install = install_entries(
        state,
        target,
        name,
        InstallSource::Modrinth,
        root_destination,
        projects,
        entries,
        kind,
        progress,
        reuse,
        download,
    )
    .await?;
    install.batch_plan = batch_plan;
    install.verified_updates = verified;
    Ok(install)
}

/// Stages a copy of `directory`, lets `apply` change the copy (moving every
/// file it replaces into the folder it is given second), then journals and
/// commits it in two no-replace renames. Returns the transaction id and what
/// `apply` returned. Until the journal exists nothing can find or recover the
/// copy, so a failure or cancel before then removes it.
/// Renames a verified download inside the stage; the stage's list of
/// verified downloads follows it.
fn rename_staged(from: &Path, to: &Path, reuse: Option<&crate::part_store::Reuse>) -> Result<(), String> {
    crate::storage::publish_archive_file(from, to).map_err(|e| e.to_string())?;
    if let Some(reuse) = reuse {
        reuse.moved(from, to);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn stage_commit_checked<'a, T, F, Fut>(
    state: &Arc<LauncherState>,
    target: impl Into<InstallTarget<'a>>,
    name: &str,
    projects: Vec<String>,
    progress: Option<&ResourceProgress>,
    reuse: Option<&crate::part_store::Reuse>,
    matches_plan: impl FnOnce(&[FileRecord], &[FileRecord], &Path) -> bool,
    apply: F,
) -> Result<(String, T), String>
where
    F: FnOnce(PathBuf, PathBuf) -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let InstallTarget { path: directory, working, destinations } = target.into();
    if let Some(working) = working {
        return working.apply(state, directory, destinations, projects, matches_plan, apply).await
            .inspect_err(|_| if let Some(reuse) = reuse { reuse.restore() });
    }
    // An older committed batch may still be waiting for a scanner to
    // release a staged file. Never include its transient stage in either hash.
    crate::resource_deletion::recover_game_deletions(state, directory.parent().ok_or("资源目录无效")?)?;
    let root = history_root(directory)?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    sweep_unjournaled(&root, std::time::Duration::from_secs(24 * 60 * 60));
    let id = uuid::Uuid::new_v4().to_string();
    let transaction = safe_join(&root, &id)?;
    let mut owned = crate::staging::StagingDirectory::create(transaction.clone())?;
    let next = safe_join(&transaction, "next")?;
    let before_exists = directory.exists();
    let before = inventory(directory)?;
    let copied = before.clone();
    let source = directory.to_owned();
    let destination = next.clone();
    let arc = state.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        fs::create_dir_all(&destination).map_err(|e| e.to_string())?;
        for record in &copied {
            crate::file_inventory::sync_checkpoint(&arc)?;
            let from = safe_join(&source, &record.relative)?;
            let to = safe_join(&destination, &record.relative)?;
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::copy(from, to).map_err(|e| e.to_string())?;
        }
        if inventory(&destination)? != copied {
            return Err("资源暂存副本校验失败".into());
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())??;
    let removed = safe_join(&transaction, "staged-replaced")?;
    fs::create_dir_all(&removed).map_err(|e| e.to_string())?;
    let staged = async {
        let output = apply(next.clone(), removed.clone()).await?;
        state.control.checkpoint().await?;
        let after = inventory(&next)?;
        // Apply only moves copied files into staged-replaced/, never deletes them.
        // A stage missing any of them was changed from outside (for example swept
        // by another launcher during a long pause) and must not be committed.
        if !matches_plan(&before, &after, &next)
            || !stage_kept_every_file(&before, &after, &inventory(&removed)?)
        {
            return Err("资源暂存副本在安装期间被外部改动，原目录未改变".to_string());
        }
        state.control.checkpoint().await?;
        Ok((output, after))
    }
    .await;
    // Until the journal is saved the stage is thrown away on failure; verified
    // downloads in it go back to their parts first.
    let restore = || if let Some(reuse) = reuse { reuse.restore() };
    let (output, after) = staged.inspect_err(|_| restore())?;
    let mut journal = Journal {
        id: id.clone(),
        name: name.into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        status: "staged".into(),
        directory: directory.to_string_lossy().into_owned(),
        projects,
        before_exists,
        returning_inventory: None,
        before,
        after,
    };
    let path = journal_path(&root, &id)?;
    let held = hold(&root).and_then(|held| save_journal(&path, &journal).map(|()| held));
    let held = held.inspect_err(|_| restore())?;
    owned.preserve();
    if let Some(progress) = progress {
        progress.stage(state, "resource-commit", "提交已校验资源及必需前置");
    }
    let committed = commit_using(directory, &transaction, &path, &mut journal, rename_owned_directory);
    let changed = directory.to_owned();
    let _ = tokio::task::spawn_blocking(move || crate::resource_history::tidy(&changed)).await;
    drop(held);
    committed?;
    Ok((id, output))
}

/// The Modrinth update rows of `directory`, every file Modrinth identified,
/// and why Modrinth could not be checked in full.
pub(super) async fn updates(
    state: &LauncherState,
    directory: &Path,
    minecraft: &str,
    loader: Option<&str>,
    kind: ResourceKind,
) -> Result<(Vec<ResourceUpdate>, HashSet<String>, Option<String>), String> {
    require_no_pending(directory)?;
    let api = client(state, false)?;
    let mut locals = local_entries(state, directory, kind, None).await?;
    let mut results = Vec::new();
    // Every file Modrinth identified, updatable or not: CurseForge skips them.
    let identification = identify_entries(state, &api, &mut locals).await;
    let identified = locals.iter().filter(|entry| entry.version.is_some()).map(|entry| entry.file_name.clone()).collect();
    if let Err(error) = identification {
        return modrinth_failed(error, results, identified);
    }
    let mut cache = HashMap::<String, Option<Version>>::new();
    for entry in locals {
        state.control.checkpoint().await?;
        let Some(current) = entry.version else {
            continue;
        };
        if !cache.contains_key(&current.project_id) {
            let versions = match task_metadata(state, project_versions(&api, &current.project_id, minecraft, loader)).await {
                Ok(versions) => versions,
                Err(error) => return modrinth_failed(error, results, identified),
            };
            let candidate = versions.into_iter()
                .filter(|version| version.project_id == current.project_id)
                .filter_map(|version| {
                    let published = chrono::DateTime::parse_from_rfc3339(&version.date_published).ok()?;
                    Some((version, published))
                })
                .max_by_key(|(version, date)| (version.version_type == "release", *date))
                .map(|(version, _)| version);
            cache.insert(current.project_id.clone(), candidate);
        }
        let Some(new) = cache.get(&current.project_id).and_then(Option::as_ref) else {
            continue;
        };
        if new.id == current.id || !published_later(&new.date_published, &current.date_published) {
            continue;
        }
        match primary_file(new) {
            Ok(file) if file.hashes.sha512.eq_ignore_ascii_case(&entry.hash) => continue,
            Ok(_) => {}
            Err(error) => return modrinth_failed(error, results, identified),
        }
        results.push(ResourceUpdate {
            file_name: entry.file_name,
            name: if new.name.is_empty() {
                current.project_id.clone()
            } else {
                new.name.clone()
            },
            current_version: if current.version_number.is_empty() {
                current.id
            } else {
                current.version_number
            },
            new_version: if new.version_number.is_empty() {
                new.id.clone()
            } else {
                new.version_number.clone()
            },
            project_id: current.project_id,
            new_version_id: new.id.clone(),
            enabled: entry.enabled,
            source: "modrinth".into(),
            new_file_id: None,
            manual_only: false,
            project_url: None,
        });
    }
    Ok((results, identified, None))
}

/// A Modrinth failure keeps the rows found so far and leaves every file it
/// did not identify to CurseForge; a cancel or a proxy failure still ends the
/// whole check.
fn modrinth_failed(
    error: String,
    results: Vec<ResourceUpdate>,
    identified: HashSet<String>,
) -> Result<(Vec<ResourceUpdate>, HashSet<String>, Option<String>), String> {
    if error == CANCELLED || error.starts_with("proxy.") {
        return Err(error);
    }
    Ok((results, identified, Some(error)))
}

pub(super) async fn update_one<'a>(
    state: &Arc<LauncherState>,
    target: impl Into<InstallTarget<'a>>,
    minecraft: &str,
    loader: Option<&str>,
    kind: ResourceKind,
    file_name: &str,
    new_id: &str,
) -> Result<ResourceInstall, String> {
    validate_id(file_name)?;
    identifier(new_id)?;
    let mut target = target.into();
    let directory = target.path;
    require_no_pending(directory)?;
    let api = client(state, false)?;
    let hashes = target.working.as_deref_mut().map(|working| &mut working.hashes);
    let locals = scan(state, &api, directory, kind, hashes).await?;
    let current = locals
        .iter()
        .find(|entry| entry.file_name == file_name)
        .ok_or("待更新资源不存在")?;
    let current_version = current
        .version
        .as_ref()
        .ok_or("无法识别此文件的 Modrinth 身份，未知资源不会被自动替换")?;
    let new: Version = task_metadata(state, api_json(&api, &format!("version/{new_id}"), &[])).await?;
    if new.id != new_id || new.project_id != current_version.project_id || !compatible(&new, minecraft, loader) {
        return Err("更新版本与当前项目、Minecraft 或加载器不一致".into());
    }
    if new.id == current_version.id || !published_later(&new.date_published, &current_version.date_published)
        || primary_file(&new)?.hashes.sha512.eq_ignore_ascii_case(&current.hash)
    {
        return Err(crate::errors::RESOURCE_NOT_NEWER.into());
    }
    let name = if new.name.is_empty() {
        new.project_id.clone()
    } else {
        new.name.clone()
    };
    install_from_scan(
        state,
        target,
        ModrinthSource { state, api: &api, minecraft, loader, locals: &locals },
        &name,
        new,
        kind,
        current.enabled,
        None,
    )
    .await
}

pub(super) fn history(directory: &Path) -> Result<Vec<ResourceHistory>, String> {
    let root = history_root(directory)?;
    let mut rows = read_history(directory, false)?;
    for row in &mut rows {
        row.size_bytes = crate::resource_history::folder_size(&root.join(&row.update_id));
    }
    // The workspace merges the three kinds. Return each instance-wide
    // transaction once, even when its files span several kinds.
    if directory.ends_with("mods") {
        let game = directory.parent().ok_or("Invalid game folder")?;
        for row in crate::resource_history::batch::list(game)? {
            let (batch, transaction) = match row {
                Ok(row) => row,
                Err(id) => {
                    rows.push(ResourceHistory {
                        update_id: format!("{}{}", crate::resource_history::batch::PREFIX, id),
                        name: format!("{}/batches/{id}", crate::file_inventory::RESOURCE_HISTORY),
                        status: "unreadable".into(), created_at: String::new(),
                        can_recover: false, projects: Vec::new(), size_bytes: 0, items: Vec::new(),
                    });
                    continue;
                }
            };
            let cleanup = batch.cleanup_pending(game);
            rows.push(ResourceHistory {
                update_id: format!("{}{}", crate::resource_history::batch::PREFIX, batch.id),
                name: batch.items[0].name.clone(),
                created_at: batch.created_at,
                can_recover: cleanup || matches!(batch.status.as_str(), "committing" | "rollingBack"),
                status: batch.status,
                projects: batch.items.iter().flat_map(|item| item.projects.iter().cloned()).collect(),
                size_bytes: crate::resource_history::folder_size(&transaction),
                items: batch.items,
            });
        }
        rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    }
    Ok(rows)
}

pub(super) fn read_history(directory: &Path, strict: bool) -> Result<Vec<ResourceHistory>, String> {
    let root = history_root(directory)?;
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let read_entry = |folder: &Path| -> Result<Option<ResourceHistory>, String> {
        checked_absolute(folder)?;
        let path = folder.join("journal.json");
        if !path.try_exists().map_err(|error| error.to_string())? {
            return Ok(None);
        }
        let journal = read_journal(&path, directory)?;
        let can_recover = match recovery_kind(&journal, folder)? {
            None => false,
            Some(Recovery::Rollback) if journal.returning_inventory.is_some() || has_copy(folder, "rolled-forward") => true,
            // Parked originals can reappear even if next cannot be inspected right now.
            Some(_) if has_copy(folder, "before") => true,
            Some(Recovery::Commit) if matches!(journal.status.as_str(), "staged" | "parking") => has_copy(folder, "next"),
            // A first install can publish next without ever creating a backup.
            Some(_) if !journal.before_exists && directory.is_dir() => {
                snapshot(directory)?.as_ref() == Some(&journal.after)
            }
            Some(Recovery::Commit) => {
                ["next", "interrupted", "uncommitted"].iter().any(|name| has_copy(folder, name))
                    && snapshot(directory)?.as_ref() == journal.before_exists.then_some(&journal.before)
            }
            Some(Recovery::Rollback) => false,
        };
        Ok(Some(ResourceHistory {
            items: Vec::new(),
            can_recover,
            update_id: journal.id,
            name: journal.name,
            created_at: journal.created_at,
            status: journal.status,
            projects: journal.projects,
            size_bytes: 0,
        }))
    };
    let mut output = Vec::new();
    for entry in entries {
        let folder = entry.map_err(|error| error.to_string())?.path();
        if folder.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(REMOVED_UPDATE)) {
            continue;
        }
        match read_entry(&folder) {
            Ok(Some(row)) => output.push(row),
            Ok(None) => {}
            Err(error) => {
                eprintln!("[voxelight/resources] cannot read {}: {error}", folder.display());
                if strict {
                    return Err(format!("{}{}", crate::errors::RESOURCE_HISTORY_UNREADABLE_PREFIX, folder.display()));
                }
            }
        }
    }
    output.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(output)
}

pub(super) fn rollback(directory: &Path, id: &str) -> Result<RollbackResult, String> {
    let root = history_root(directory)?;
    let path = journal_path(&root, id)?;
    let transaction = path.parent().ok_or("事务目录无效")?;
    let _held = hold(&root)?;
    let mut journal = read_journal(&path, directory)?;
    if matches!(
        recovery_kind(&journal, transaction)?,
        Some(Recovery::Rollback)
    ) {
        return recover_one_using(directory, id, rename_to_vacant, save_journal).map_err(|error| error.code);
    }
    if journal.status != "committed" {
        return Err("此资源事务已经回滚或未成功提交".into());
    }
    require_no_pending(directory)?;
    let refilled = if snapshot(directory)?.as_ref() == Some(&journal.after) {
        crate::resource_history::refill(directory, transaction, &journal)
    } else {
        Ok(())
    };
    let plan = match refilled.and_then(|()| plan_rollback(directory, transaction, &journal)) {
        Ok(plan) => plan,
        Err(error) => {
            let _ = crate::resource_history::trim(transaction, &journal);
            return Err(error);
        }
    };
    journal.status = "rollingBack".into();
    save_journal(&path, &journal).map_err(|_| crate::errors::RESOURCE_RECOVERY_INCOMPLETE)?;
    plan.execute(directory, rename_to_vacant, &mut journal, |row| save_journal(&path, row))?;
    journal.status = "rolledBack".into();
    save_journal(&path, &journal).map_err(|_| crate::errors::RESOURCE_RECOVERY_INCOMPLETE)?;
    if let Err(error) = crate::resource_history::trim(transaction, &journal) {
        eprintln!("[voxelight/resources] cannot reduce {}: {error}", transaction.display());
    }
    Ok(result(journal))
}

/// No resource transaction of the instance waits for recovery: an
/// interrupted one can leave a content folder parked beside its journal (so
/// missing), which a plan would read as the user's deletions.
pub(crate) fn require_no_resource_transaction(directory: &Path) -> Result<(), String> {
    for folder in ["mods", "resourcepacks", "shaderpacks"] {
        crate::resource_transactions::require_no_pending(&safe_join(directory, folder)?)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "resource_transactions/tests.rs"]
mod tests;
