//! A resource transaction stages a complete directory and preserves its previous contents.
use super::*;
use crate::instances::{checked_absolute, collect_files, rename_owned_directory, FileRecord};
use crate::storage::retry_transient_io;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, BufRead, BufReader, ErrorKind};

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

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    id: String,
    name: String,
    created_at: String,
    status: String,
    directory: String,
    projects: Vec<String>,
    before_exists: bool,
    before: Vec<FileRecord>,
    after: Vec<FileRecord>,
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
    pub update_id: String,
    pub name: String,
    pub created_at: String,
    pub status: String,
    pub projects: Vec<String>,
    pub can_recover: bool,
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
) -> Result<Vec<LocalEntry>, String> {
    let mut entries = local_entries(state, directory, kind).await?;
    identify_entries(state, api, &mut entries).await?;
    Ok(entries)
}

/// The resource files of `directory` with their SHA-512, not yet identified.
async fn local_entries(
    state: &LauncherState,
    directory: &Path,
    kind: ResourceKind,
) -> Result<Vec<LocalEntry>, String> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    checked_absolute(directory)?;
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory).map_err(|_| "无法读取本地资源目录")? {
        state.control.checkpoint().await?;
        let path = entry.map_err(|_| "读取资源文件失败")?.path();
        let Some((resource, _)) = local_resource_without_metadata(path.clone(), kind)? else {
            continue;
        };
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err("无法读取本地资源文件".into()),
        };
        entries.push(LocalEntry {
            file_name: resource.file_name,
            hash: resource_sha512(file)?,
            enabled: resource.enabled,
            version: None,
        });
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
    }
    let mut ordered: Vec<Node> = nodes.into_values().collect();
    ordered.sort_by(|a, b| a.version.project_id.cmp(&b.version.project_id));
    Ok(ordered)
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
pub(crate) async fn install_entries<T, F, Fut>(
    state: &Arc<LauncherState>,
    directory: &Path,
    name: &str,
    source: InstallSource,
    root_destination: String,
    projects: Vec<String>,
    entries: Vec<InstallEntry<T>>,
    kind: ResourceKind,
    progress: Option<&ResourceProgress>,
    reuse: Option<&crate::parts::Reuse>,
    download: F,
) -> Result<ResourceInstall, String>
where
    T: Clone,
    F: Fn(T, PathBuf, PathBuf) -> Fut,
    Fut: Future<Output = Result<StagedFile, String>>,
{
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
        });
    }
    let entries = entries.as_slice();
    let (id, (changed, replaced)) = stage_commit_checked(
        state,
        directory,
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
                    if super::resource_file_name(&entry.destination).1 {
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

fn history_root(directory: &Path) -> Result<PathBuf, String> {
    checked_absolute(directory)?;
    let parent = directory.parent().ok_or("资源目录无效")?;
    let name = directory
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("资源目录标识无效")?;
    safe_join(parent, &format!(".launcher-resource-history/{name}"))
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

fn journal_path(root: &Path, id: &str) -> Result<PathBuf, String> {
    uuid::Uuid::parse_str(id).map_err(|_| "资源事务标识无效")?;
    safe_join(root, &format!("{id}/journal.json"))
}
// Two inventories of 100,000 paths, each up to 64 directories and a leaf.
// validate_id limits each component to 160 bytes and excludes JSON escapes.
const MAX_JOURNAL_BYTES: u64 = 2 * 100_000 * (65 * 161 + 192) + MAX_METADATA_BYTES as u64;

fn save_journal(path: &Path, journal: &Journal) -> Result<(), String> {
    checked_absolute(path)?;
    let parent = path.parent().ok_or("事务日志目录无效")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temp = safe_join(parent, &format!(".journal-{}.tmp", uuid::Uuid::new_v4()))?;
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        let mut writer = std::io::BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, journal).map_err(|e| e.to_string())?;
        let file = writer.into_inner().map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        // Leave room for the longest status before moving the live directory.
        if size + "recoveryRequired".len().saturating_sub(journal.status.len()) as u64 > MAX_JOURNAL_BYTES {
            return Err("资源事务日志过大".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        drop(file);
        fs::rename(&temp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
fn read_journal(path: &Path, directory: &Path) -> Result<Journal, String> {
    checked_absolute(path)?;
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    decode_journal(BufReader::new(file), path, directory).map_err(|error| error.to_string())
}

fn decode_journal(reader: BufReader<fs::File>, path: &Path, directory: &Path) -> io::Result<Journal> {
    let invalid = |message| io::Error::new(ErrorKind::InvalidData, message);
    if reader.get_ref().metadata()?.len() > MAX_JOURNAL_BYTES {
        return Err(invalid("资源事务日志过大".to_owned()));
    }
    let journal: Journal = serde_json::from_reader(reader.take(MAX_JOURNAL_BYTES)).map_err(|error| {
        if error.is_io() {
            error.into()
        } else {
            invalid("资源事务日志无效".to_owned())
        }
    })?;
    // The instance can move. Its history folder binds the transaction, never the recorded path.
    let root = history_root(directory).map_err(invalid)?;
    if path != journal_path(&root, &journal.id).map_err(invalid)? {
        return Err(invalid("资源事务目标目录校验失败".to_owned()));
    }
    Ok(journal)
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
    ) -> Result<(), String> {
        if let Some(destination) = self.preserve_live {
            move_directory(live, &destination)
                .map_err(|error| format!("无法保留中断后的资源目录：{error}"))?;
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
    } else if active.as_ref() == Some(&journal.after) {
        plan.preserve_live = Some(forward);
    } else {
        return Err("资源目录在该操作后发生变化。为保留后来添加或修改的文件，拒绝自动回滚；旧目录仍完整保存在历史记录的 before 中。".into());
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
    recover_one_using(live, id, rename_to_vacant, save_journal)
}

fn recover_one_using(
    live: &Path,
    id: &str,
    move_directory: impl FnMut(&Path, &Path) -> Result<(), String>,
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
    plan.execute(live, move_directory)
        .map_err(recovery_incomplete)?;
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

pub(crate) fn require_launch_ready(game: &Path) -> Result<(), String> {
    super::require_no_deletions(game)?;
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
    super::require_no_deletions(directory.parent().ok_or("资源目录无效")?)?;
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
    let locals = scan(state, &api, directory, kind).await?;
    let source = ModrinthSource {
        state,
        api: &api,
        minecraft,
        loader,
        locals: &locals,
    };
    install_from_scan(state, directory, source, name, selected, kind, enabled, progress).await
}

#[allow(clippy::too_many_arguments)]
async fn install_from_scan(
    state: &Arc<LauncherState>,
    directory: &Path,
    source: ModrinthSource<'_>,
    name: &str,
    selected: Version,
    kind: ResourceKind,
    enabled: bool,
    progress: Option<&ResourceProgress>,
) -> Result<ResourceInstall, String> {
    let root_project = selected.project_id.clone();
    let nodes = resolve_dependency_plan(
        state, &source, selected, enabled, source.minecraft, source.loader, kind,
    ).await?;
    let plan = actions(nodes, source.locals)?;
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
        });
    }
    // Parts live beside the game folder, not in next/: they outlive a failed stage.
    let parts = super::resource_parts(state, directory).map(crate::parts::Reuse::new);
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
    install_entries(
        state,
        directory,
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
    .await
}

/// Stages a copy of `directory`, lets `apply` change the copy (moving every
/// file it replaces into the folder it is given second), then journals and
/// commits it in two no-replace renames. Returns the transaction id and what
/// `apply` returned. Until the journal exists nothing can find or recover the
/// copy, so a failure or cancel before then removes it.
/// Renames a verified download inside the stage; the stage's list of
/// verified downloads follows it.
fn rename_staged(from: &Path, to: &Path, reuse: Option<&crate::parts::Reuse>) -> Result<(), String> {
    crate::instances::publish_archive_file(from, to).map_err(|e| e.to_string())?;
    if let Some(reuse) = reuse {
        reuse.moved(from, to);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn stage_commit_checked<T, F, Fut>(
    state: &Arc<LauncherState>,
    directory: &Path,
    name: &str,
    projects: Vec<String>,
    progress: Option<&ResourceProgress>,
    reuse: Option<&crate::parts::Reuse>,
    matches_plan: impl FnOnce(&[FileRecord], &[FileRecord], &Path) -> bool,
    apply: F,
) -> Result<(String, T), String>
where
    F: FnOnce(PathBuf, PathBuf) -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    // An older committed batch may still be waiting for a scanner to
    // release a staged file. Never include its transient stage in either hash.
    super::recover_game_deletions(state, directory.parent().ok_or("资源目录无效")?)?;
    let root = history_root(directory)?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    sweep_unjournaled(&root, std::time::Duration::from_secs(24 * 60 * 60));
    let id = uuid::Uuid::new_v4().to_string();
    let transaction = safe_join(&root, &id)?;
    let mut owned = crate::instances::StagingDirectory::create(transaction.clone())?;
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
            crate::instances::sync_checkpoint(&arc)?;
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
        before,
        after,
    };
    let path = journal_path(&root, &id)?;
    save_journal(&path, &journal).inspect_err(|_| restore())?;
    owned.preserve();
    if let Some(progress) = progress {
        progress.stage(state, "resource-commit", "提交已校验资源及必需前置");
    }
    commit_using(directory, &transaction, &path, &mut journal, rename_owned_directory)?;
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
    let mut locals = local_entries(state, directory, kind).await?;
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

pub(super) async fn update_one(
    state: &Arc<LauncherState>,
    directory: &Path,
    minecraft: &str,
    loader: Option<&str>,
    kind: ResourceKind,
    file_name: &str,
    new_id: &str,
) -> Result<ResourceInstall, String> {
    validate_id(file_name)?;
    identifier(new_id)?;
    require_no_pending(directory)?;
    let api = client(state, false)?;
    let locals = scan(state, &api, directory, kind).await?;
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
        directory,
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
    read_history(directory, false)
}

fn read_history(directory: &Path, strict: bool) -> Result<Vec<ResourceHistory>, String> {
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
            Some(Recovery::Rollback) if has_copy(folder, "rolled-forward") => true,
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
            can_recover,
            update_id: journal.id,
            name: journal.name,
            created_at: journal.created_at,
            status: journal.status,
            projects: journal.projects,
        }))
    };
    let mut output = Vec::new();
    for entry in entries {
        let folder = entry.map_err(|error| error.to_string())?.path();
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
    let path = journal_path(&history_root(directory)?, id)?;
    let transaction = path.parent().ok_or("事务目录无效")?;
    let mut journal = read_journal(&path, directory)?;
    if matches!(
        recovery_kind(&journal, transaction)?,
        Some(Recovery::Rollback)
    ) {
        return recover_one(directory, id).map_err(|error| error.detail.unwrap_or(error.code));
    }
    if journal.status != "committed" {
        return Err("此资源事务已经回滚或未成功提交".into());
    }
    require_no_pending(directory)?;
    let plan = plan_rollback(directory, transaction, &journal)?;
    journal.status = "rollingBack".into();
    save_journal(&path, &journal)?;
    plan.execute(directory, rename_to_vacant)?;
    journal.status = "rolledBack".into();
    save_journal(&path, &journal)?;
    Ok(result(journal))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/resource-transaction-tests")
            .join(uuid::Uuid::new_v4().to_string())
    }
    fn cleanup(path: &Path) {
        let parent =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/resource-transaction-tests");
        assert!(
            path.is_absolute()
                && path.starts_with(parent)
                && path.file_name().unwrap().to_string_lossy().len() == 36
        );
        fs::remove_dir_all(path).unwrap();
    }
    fn setup() -> (PathBuf, PathBuf, PathBuf, PathBuf, Journal) {
        let root = root();
        let directory = root.join("mods");
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("unknown-user.jar"), b"private user jar").unwrap();
        fs::write(directory.join("old.jar"), b"old").unwrap();
        let history = history_root(&directory).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let transaction = history.join(&id);
        let next = transaction.join("next");
        fs::create_dir_all(&next).unwrap();
        fs::write(next.join("unknown-user.jar"), b"private user jar").unwrap();
        fs::write(next.join("new.jar"), b"new").unwrap();
        let journal = Journal {
            id: id.clone(),
            name: "Update".into(),
            created_at: chrono::Utc::now().to_rfc3339(),
            status: "staged".into(),
            directory: directory.to_string_lossy().into_owned(),
            projects: vec!["project".into()],
            before_exists: true,
            before: inventory(&directory).unwrap(),
            after: inventory(&next).unwrap(),
        };
        let path = journal_path(&history, &id).unwrap();
        (root, directory, transaction, path, journal)
    }

    #[test]
    fn damaged_history_keeps_recovery_visible_and_writes_guarded() {
        let (root, directory, _, path, journal) = setup();
        save_journal(&path, &journal).unwrap();
        let mut bad = journal.clone();
        bad.id = uuid::Uuid::new_v4().to_string();
        bad.status = "unknown".into();
        let damaged = journal_path(&history_root(&directory).unwrap(), &bad.id).unwrap();
        fs::create_dir_all(damaged.parent().unwrap()).unwrap();
        for bytes in [b"{".to_vec(), serde_json::to_vec(&bad).unwrap()] {
            fs::write(&damaged, bytes).unwrap();
            let rows = history(&directory).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].update_id, journal.id);
            assert!(rows[0].can_recover);
        }
        recover_one(&directory, &journal.id).unwrap();
        let error = expected(require_no_pending(&directory).unwrap_err());
        assert_eq!(error.code, "resource.historyUnreadable");
        assert_eq!(error.params["path"], damaged.parent().unwrap().to_string_lossy().as_ref());
        fs::remove_file(&damaged).unwrap();
        require_no_pending(&directory).unwrap();
        cleanup(&root);
    }

    #[test]
    fn scan_skips_a_file_removed_after_enumeration() {
        let root = root();
        let directory = root.join("mods");
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("vanished.jar");
        fs::write(&path, b"temporary").unwrap();
        let api = crate::storage::test_client();
        let state = LauncherState::test_fixture(root.join("data"), Persisted::default(), api.clone());
        tauri::async_runtime::block_on(async {
            let task = state.control.begin("resource-check", "test", "test").unwrap();
            state.control.set_paused(&task, true);
            let mut pending = std::pin::pin!(scan(&state, &api, &directory, ResourceKind::Mod));
            assert!(futures_util::poll!(&mut pending).is_pending());
            fs::remove_file(&path).unwrap();
            state.control.set_paused(&task, false);
            let entries = pending.await;
            state.control.finish(&task, None);
            assert!(entries.unwrap().is_empty());
        });
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn changed_removal_aborts_before_installing_the_replacement() {
        let root = root();
        let directory = root.join("mods");
        fs::create_dir_all(&directory).unwrap();
        let old = directory.join("old.jar");
        fs::write(&old, b"old").unwrap();
        let local = LocalEntry {
            file_name: "old.jar".into(), enabled: true, hash: file_sha512(&old).unwrap(),
            version: Some(chain_version("project", None)),
        };
        let node = Node { version: chain_version("project", None), enabled: true };
        let action = actions(vec![node], &[local]).unwrap().pop().unwrap();
        fs::write(&old, b"new").unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            root.join("data"), Persisted::default(), crate::storage::test_client(),
        ));
        let entry = InstallEntry {
            source: (), verify: |_, path| Ok(path.is_file()), destination: action.destination.clone(),
            keep: action.keep, remove: action.remove,
        };
        let result = tauri::async_runtime::block_on(install_entries(
            &state, &directory, "Fixture", InstallSource::Modrinth, action.destination,
            vec![], vec![entry], ResourceKind::Mod, None, None,
            |_, next, _| async move {
                let path = next.join("project.jar");
                fs::write(&path, b"replacement").unwrap();
                Ok(StagedFile { path, written: true })
            },
        ));
        let retained = fs::read(&old);
        let history = history(&directory).unwrap();
        drop(state);
        cleanup(&root);
        let error = result.err().expect("a different file was displaced");
        assert_eq!(expected(error).code, "resource.planChanged");
        assert_eq!(retained.unwrap(), b"new");
        assert!(history.is_empty());
    }

    #[test]
    fn u1264_downgrade_replaces_a_newer_file_and_the_committed_journal_can_rollback() {
        let (root, directory, transaction, journal_path, mut journal) = setup();
        let next = transaction.join("next");
        fs::rename(directory.join("old.jar"), directory.join("current.jar")).unwrap();
        fs::write(directory.join("current.jar"), b"latest bytes").unwrap();
        fs::remove_file(next.join("new.jar")).unwrap();
        fs::copy(directory.join("current.jar"), next.join("current.jar")).unwrap();

        let version = |id, filename, stamp: &str| -> Version {
            serde_json::from_value(serde_json::json!({
                "id": id, "project_id": "project", "game_versions": ["1.21.1"],
                "loaders": ["fabric"], "version_type": "release", "date_published": stamp,
                "files": [{
                    "filename": filename, "url": "https://cdn.modrinth.com/test",
                    "primary": true, "size": 1, "hashes": {"sha512": stamp}
                }]
            })).unwrap()
        };
        let locals = [LocalEntry {
            file_name: "current.jar".into(), hash: "2026-02-01T00:00:00Z".into(), enabled: true,
            version: Some(version("latest", "current.jar", "2026-02-01T00:00:00Z")),
        }];
        let pinned = super::super::validate_pinned_version(
            version("historical", "historic.jar", "2026-01-01T00:00:00Z"),
            "historical", "project", ResourceKind::Mod, "1.21.1", Some("fabric"),
        ).unwrap();
        let plan = actions(vec![Node { version: pinned, enabled: true }], &locals).unwrap();
        let selected = &plan[0];
        assert_eq!(selected.remove, [("current.jar".into(), locals[0].hash.clone())]);
        assert_eq!(selected.destination, "historic.jar");
        assert!(selected.keep.is_none());

        // Provider files are synthetic, but this is the actual on-disk journal
        // and the production commit/rollback pair used by installation.
        for (removed, _) in &selected.remove {
            fs::remove_file(next.join(removed)).unwrap();
        }
        fs::write(next.join(&selected.destination), b"historical bytes").unwrap();
        journal.before = inventory(&directory).unwrap();
        journal.after = inventory(&next).unwrap();
        commit_using(&directory, &transaction, &journal_path, &mut journal, |from, to| fs::rename(from, to)).unwrap();
        assert_eq!(read_journal(&journal_path, &directory).unwrap().status, "committed");
        assert!(!directory.join("current.jar").exists());
        assert_eq!(fs::read(directory.join("historic.jar")).unwrap(), b"historical bytes");
        rollback(&directory, &journal.id).unwrap();
        assert!(!directory.join("historic.jar").exists());
        assert_eq!(fs::read(directory.join("current.jar")).unwrap(), b"latest bytes");
        assert_eq!(fs::read(directory.join("unknown-user.jar")).unwrap(), b"private user jar");
        cleanup(&root);
    }

    #[test]
    fn c1_staging_is_removed_when_install_fails_before_the_journal() {
        let root = root();
        let directory = root.join("mods");
        fs::create_dir_all(&directory).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            root.join("data"),
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        ));
        // An empty directory needs no Modrinth lookup. The download then fails
        // offline at the CDN check, after the transaction folder was created.
        let selected: Version = serde_json::from_value(serde_json::json!({
            "id": "version", "project_id": "project", "game_versions": ["1.21.1"],
            "loaders": ["fabric"], "version_type": "release",
            "files": [{
                "filename": "fixture.jar", "url": "https://example.invalid/fixture.jar",
                "primary": true, "size": 1, "hashes": {"sha512": "a".repeat(128)}
            }]
        }))
        .unwrap();
        let error = tauri::async_runtime::block_on(install(
            &state, &directory, "1.21.1", Some("fabric"), "Fixture", selected,
            ResourceKind::Mod, true, None,
        ))
        .err()
        .expect("the offline download fails");
        let history = history_root(&directory).unwrap();
        let leftovers: Vec<_> = fs::read_dir(&history)
            .map(|entries| entries.flatten().map(|entry| entry.file_name()).collect())
            .unwrap_or_default();
        let live: Vec<_> = fs::read_dir(&directory).unwrap().flatten().map(|e| e.file_name()).collect();
        drop(state);
        cleanup(&root);
        assert!(error.contains("Modrinth"), "{error}");
        assert!(leftovers.is_empty(), "no journal-less copy is left: {leftovers:?}");
        assert!(
            live.iter().all(|name| name.to_string_lossy().starts_with('.')),
            "the live directory is unchanged: {live:?}"
        );
    }

    #[test]
    fn c1_sweep_removes_only_old_unjournaled_uuid_folders() {
        let (root, directory, transaction, path, journal) = setup();
        save_journal(&path, &journal).unwrap();
        let history = history_root(&directory).unwrap();
        let orphan = history.join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(orphan.join("next")).unwrap();
        fs::write(orphan.join("next/copy.jar"), b"leaked copy").unwrap();
        let retained = ["before", "rolled-forward", "interrupted", "unknown"].map(|name| {
            let dir = history.join(uuid::Uuid::new_v4().to_string());
            fs::create_dir_all(dir.join("next")).unwrap();
            fs::create_dir(dir.join(name)).unwrap();
            let file = dir.join(name).join("original.jar");
            fs::write(&file, b"original").unwrap();
            file
        });
        let other = history.join("not-a-transaction");
        fs::create_dir_all(&other).unwrap();
        let simple = history.join(uuid::Uuid::new_v4().simple().to_string());
        fs::create_dir_all(&simple).unwrap();

        sweep_unjournaled(&history, std::time::Duration::from_secs(24 * 60 * 60));
        assert!(orphan.is_dir(), "a young folder may belong to another launcher");
        sweep_unjournaled(&history, std::time::Duration::ZERO);
        for file in retained {
            assert_eq!(fs::read(file).unwrap(), b"original");
        }
        let kept = [transaction.is_dir(), other.is_dir(), simple.is_dir(), orphan.exists()];
        cleanup(&root);
        assert_eq!(kept, [true, true, true, false]);
    }

    #[test]
    fn unlistable_history_blocks_launch() {
        let root = root();
        fs::create_dir_all(root.join(".launcher-resource-history")).unwrap();
        fs::write(root.join(".launcher-resource-history/mods"), b"unlistable").unwrap();
        let result = require_launch_ready(&root);
        cleanup(&root);
        assert_eq!(result.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
    }

    #[test]
    fn c9_a_renamed_download_stays_listed_for_its_part() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/resource-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let next = root.join("next");
        fs::create_dir_all(&next).unwrap();
        let bytes = b"a verified download".to_vec();
        let key = crate::parts::PartKey::new(
            crate::parts::Algo::Sha1,
            &format!("{:x}", <sha1::Sha1 as sha1::Digest>::digest(&bytes)),
            bytes.len() as u64,
        )
        .unwrap();
        let store = crate::parts::PartStore::new(root.join("parts"));
        let reuse = crate::parts::Reuse::new(store.clone());
        let installed = next.join("mod.jar");
        let target = next.join("mod.jar.disabled");
        fs::write(&installed, &bytes).unwrap();
        reuse.add(&key, bytes.len() as u64, &installed);
        rename_staged(&installed, &target, Some(&reuse)).unwrap();
        assert_eq!(fs::read(&target).unwrap(), bytes);
        // A stage thrown away after the rename still hands the file back.
        reuse.restore();
        assert!(!target.exists());
        assert!(store.open(&key, bytes.len() as u64).unwrap().unwrap().complete());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn c1_staging_is_kept_once_the_journal_is_saved() {
        let source = crate::storage::executable_source(include_str!("resource_transactions.rs"));
        let strip = |text: &str| text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let (_, install) = source.split_once("async fn install_from_scan(").unwrap();
        let (install, _) = install.split_once("\n}").unwrap();
        assert!(
            strip(install).contains("install_entries(state,directory,name,InstallSource::Modrinth,root_destination,projects,entries,kind,progress,reuse,download,)"),
            "the Modrinth install forwards progress and reuse through install_entries"
        );
        let (_, entries) = source.split_once("pub(crate) async fn install_entries<").unwrap();
        let (entries, _) = entries.split_once("\n}").unwrap();
        assert!(
            strip(entries).contains("stage_commit_checked(state,directory,name,projects,progress,reuse,"),
            "the shared install forwards progress and reuse to stage_commit"
        );
        let (_, body) = source.split_once("async fn stage_commit_checked<").unwrap();
        let (body, _) = body.split_once("\n}").unwrap();
        let swept = body.find("sweep_unjournaled(&root,").unwrap();
        let created = body.find("StagingDirectory::create(transaction.clone())").unwrap();
        let planned = body.find("!matches_plan(&before, &after, &next)").unwrap();
        let checked = body.find("!stage_kept_every_file(&before, &after, &inventory(&removed)?)").unwrap();
        assert!(created < planned && planned < checked);
        let saved = body.find("save_journal(&path, &journal).inspect_err(|_| restore())?;").unwrap();
        // Verified downloads go back to their parts if the stage is thrown away.
        assert!(body.find("staged.inspect_err(|_| restore())?").unwrap() < saved);
        let preserved = body.find("owned.preserve();").unwrap();
        let commit = body.find("commit_using(").unwrap();
        assert!(swept < created && created < checked && checked < saved);
        assert!(saved < preserved && preserved < commit);
    }

    #[test]
    fn c1_a_stage_that_lost_a_copied_file_is_not_committed() {
        let record = |name: &str, bytes: &[u8]| FileRecord {
            relative: name.into(),
            size: bytes.len() as u64,
            sha256: format!("{:x}", sha2::Sha256::digest(bytes)),
        };
        let before = [record("a.jar", b"a"), record("b.jar", b"b")];
        // b.jar was parked under another name; the new download is extra.
        let next = [record("a.jar", b"a"), record("new.jar", b"new")];
        let parked = [record("uuid-b.jar", b"b")];
        assert!(stage_kept_every_file(&before, &next, &parked));
        assert!(!stage_kept_every_file(&before, &next, &[]), "b.jar vanished");
        assert!(!stage_kept_every_file(&before, &[], &[]), "the whole copy vanished");
        assert!(stage_kept_every_file(&[], &[], &[]), "an empty directory has nothing to keep");
    }

    #[test]
    fn audit_b_stage_keeps_duplicate_content_at_different_paths_as_two_files() {
        let record = |name: &str, bytes: &[u8]| FileRecord {
            relative: name.into(),
            size: bytes.len() as u64,
            sha256: format!("{:x}", sha2::Sha256::digest(bytes)),
        };
        let before = [record("a.jar", b"same"), record("b.jar", b"same")];
        let one_kept = [record("a.jar", b"same")];
        assert!(
            !stage_kept_every_file(&before, &one_kept, &[]),
            "two paths with identical content are two files"
        );
        let both_kept = [record("a.jar", b"same"), record("b.jar", b"same")];
        assert!(stage_kept_every_file(&before, &both_kept, &[]));
    }

    #[test]
    fn modrinth_replacement_only_removes_the_selected_enabled_state() {
        let locals = [true, false].map(|enabled| LocalEntry {
            file_name: if enabled { "old.jar" } else { "old.jar.disabled" }.into(),
            hash: "old".into(),
            enabled,
            version: Some(chain_version("project", None)),
        });
        for old in &locals {
            let node = Node { version: chain_version("project", None), enabled: old.enabled };
            let plan = actions(vec![node], &locals).unwrap();
            assert_eq!(plan[0].remove, [(old.file_name.clone(), old.hash.clone())]);
        }
    }

    #[test]
    fn modrinth_disabled_download_cannot_borrow_a_dependency_name() {
        let dependency = Node { version: chain_version("dependency", None), enabled: true };
        let mut disabled = Node { version: chain_version("root", None), enabled: false };
        disabled.version.files[0].filename = "Dependency.jar".into();
        for plan in [
            vec![dependency.clone(), disabled.clone()],
            vec![disabled, dependency],
        ] {
            assert!(actions(plan, &[]).is_err());
        }
    }

    #[test]
    fn modrinth_disabled_update_checks_conflicts_with_the_preserved_enabled_copy() {
        let root = root();
        let state = LauncherState::test_fixture(
            root.join("data"), Persisted::default(), crate::storage::test_client(),
        );
        let mut dependency = chain_version("dep", Some("root"));
        dependency.dependencies[0].dependency_type = "incompatible".into();
        let locals = [chain_version("root", None), dependency].map(|version| LocalEntry {
            file_name: version.files[0].filename.clone(),
            hash: version.files[0].hashes.sha512.clone(),
            enabled: true,
            version: Some(version),
        });
        let api = crate::storage::test_client();
        let source = ModrinthSource { state: &state, api: &api, minecraft: "1.21.1", loader: Some("fabric"), locals: &locals };
        let plan = tauri::async_runtime::block_on(resolve_dependency_plan(
            &state, &source, chain_version("root", Some("dep")), false,
            "1.21.1", Some("fabric"), ResourceKind::Mod,
        ));
        drop(state);
        cleanup(&root);
        assert!(plan.err().unwrap().starts_with(crate::errors::RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX));
    }

    #[test]
    fn follow_c34_modrinth_refuses_unplanned_duplicates_in_the_remaining_stage() {
        use std::io::Write;
        for known in [false, true] {
            let holder = crate::instances::StagingDirectory::create(root()).unwrap();
            let directory = holder.path().join("mods");
            fs::create_dir_all(&directory).unwrap();
            let path = directory.join("bundle.jar");
            let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
            zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(b"[[mods]]\nmodId='alpha'\n[[mods]]\nmodId='beta'\n").unwrap();
            drop(zip.finish().unwrap());
            let local = LocalEntry {
                file_name: "bundle.jar".into(), hash: file_sha512(&path).unwrap(), enabled: true,
                version: known.then(|| chain_version("bundle", None)),
            };
            let node = Node { version: chain_version("beta", None), enabled: true };
            let plan = actions(vec![node], &[local]).unwrap().pop().unwrap();
            assert!(plan.remove.is_empty() && plan.keep.is_none());
            let state = Arc::new(LauncherState::test_fixture(
                holder.path().join("data"), Persisted::default(), crate::storage::test_client(),
            ));
            let entries = vec![InstallEntry {
                source: (), destination: plan.destination, verify: |_, path| Ok(path.is_file()),
                keep: plan.keep, remove: plan.remove,
            }];
            let result = tauri::async_runtime::block_on(install_entries(
                &state, &directory, "Fixture", InstallSource::Modrinth, "beta.jar".into(),
                vec![], entries, ResourceKind::Mod, None, None,
                |_, next, _| async move {
                    let path = next.join("beta.jar");
                    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
                    zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
                    zip.write_all(br#"{"id":"beta"}"#).unwrap();
                    drop(zip.finish().unwrap());
                    Ok(StagedFile { path, written: true })
                },
            ));
            let error = result.err().expect("a second enabled beta must be refused");
            assert!(error.contains("bundle.jar") && error.contains("beta"));
            assert!(path.is_file() && !directory.join("beta.jar").exists());
        }
    }

    #[test]
    fn c34_modrinth_reuse_cannot_drop_an_id_from_the_parked_jar() {
        check_modrinth_bundle("bundle.jar", "single.jar");
        check_modrinth_bundle("bundle.jar.disabled", "single.jar.disabled");
    }

    fn check_modrinth_bundle(bundle: &str, single: &str) {
        use std::io::Write;
        let holder = crate::instances::StagingDirectory::create(root()).unwrap();
        let directory = holder.path().join("mods");
        fs::create_dir(&directory).unwrap();
        for (name, declarations) in [
            (bundle, "[[mods]]\nmodId='first'\n[[mods]]\nmodId='shared'\n"),
            (single, "[[mods]]\nmodId='shared'\n"),
        ] {
            let mut zip = zip::ZipWriter::new(fs::File::create(directory.join(name)).unwrap());
            zip.start_file("META-INF/mods.toml", zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(declarations.as_bytes()).unwrap();
            drop(zip.finish().unwrap());
        }
        let state = Arc::new(LauncherState::test_fixture(
            holder.path().join("data"), Persisted::default(), crate::storage::test_client(),
        ));
        let entries = vec![InstallEntry {
            source: (), destination: single.into(), verify: |_, path| Ok(path.is_file()),
            keep: Some(single.into()), remove: vec![(bundle.into(), file_sha512(&directory.join(bundle)).unwrap())],
        }];
        let result = tauri::async_runtime::block_on(install_entries(
            &state, &directory, "Fixture", InstallSource::Modrinth, single.into(),
            vec![], entries, ResourceKind::Mod, None, None,
            |_, _, _| async { panic!("already installed") },
        ));
        let error = crate::errors::expected(result.err().unwrap());
        assert_eq!(error.code, "resource.bundleReplacementMissing");
        assert_eq!(error.params["file"], bundle);
        assert_eq!(error.params["ids"], "first");
        assert!(directory.join(bundle).is_file());
    }

    #[test]
    fn modrinth_stage_requires_every_destination_and_retained_file_in_place() {
        for displaced in ["manual.jar", "dependency.jar", "kept.jar"] {
            let root = root();
            let directory = root.join("mods");
            fs::create_dir_all(&directory).unwrap();
            fs::write(directory.join("manual.jar"), b"manual").unwrap();
            fs::write(directory.join("kept.jar"), b"kept").unwrap();
            let state = Arc::new(LauncherState::test_fixture(
                root.join("data"), Persisted::default(), crate::storage::test_client(),
            ));
            let entries = ["dependency.jar", "kept.jar", "root.jar"].into_iter()
                .map(|file| InstallEntry {
                    source: file, destination: file.into(), verify: |_, path| Ok(path.is_file()),
                    keep: (file == "kept.jar").then(|| file.into()), remove: vec![],
                }).collect();
            let result = tauri::async_runtime::block_on(install_entries(
                &state, &directory, "Fixture", InstallSource::Modrinth, "root.jar".into(),
                vec![], entries, ResourceKind::Mod, None, None,
                |file, next, removed| async move {
                    if file == "root.jar" {
                        fs::rename(next.join(displaced), removed.join(displaced)).unwrap();
                    }
                    let path = next.join(file);
                    fs::write(&path, file).unwrap();
                    Ok(StagedFile { path, written: true })
                },
            ));
            let unchanged = directory.join("manual.jar").exists() && directory.join("kept.jar").exists()
                && !directory.join("root.jar").exists();
            drop(state);
            cleanup(&root);
            assert!(result.is_err() && unchanged, "{displaced}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn launch_retries_locked_journals_and_refuses_unchecked_parked_resources() {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, live, transaction, path, mut journal) = setup();
        journal.status = "committing".into();
        save_journal(&path, &journal).unwrap();
        let lock = || fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        let held = lock();
        require_launch_ready(&root).unwrap();
        fs::rename(&live, transaction.join("before")).unwrap();
        let blocked = require_launch_ready(&root);
        drop(held);

        journal.status = "committed".into();
        save_journal(&path, &journal).unwrap();
        let held = lock();
        let unlock = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            drop(held);
        });
        let released = require_launch_ready(&root);
        unlock.join().unwrap();
        cleanup(&root);
        assert_eq!(blocked.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
        released.unwrap();
    }

    #[test]
    fn launch_checks_for_parked_resources_before_preparation() {
        for folder in ["mods", "resourcepacks", "shaderpacks"] {
            let (root, live, transaction, _, mut journal) = setup();
            let mut data = Persisted::default();
            data.config.game_directory = root.to_string_lossy().into_owned();
            data.config.version_isolation = false;
            let state = LauncherState::test_fixture(root.join("data"), data, crate::storage::test_client());
            let prepare = || {
                let task = state.control.reserve_launch("fixture", None).unwrap();
                tauri::async_runtime::block_on(crate::minecraft::with_launch_preparation(
                    &state, &task, "fixture", None, |_| async { Ok(()) },
                ))
            };
            let directory = root.join(folder);
            let history = history_root(&directory).unwrap();
            if directory != live {
                fs::rename(&live, &directory).unwrap();
                fs::rename(transaction.parent().unwrap(), &history).unwrap();
            }
            let transaction = history.join(&journal.id);
            let path = transaction.join("journal.json");
            journal.directory = directory.to_string_lossy().into_owned();
            journal.status = "committing".into();
            save_journal(&path, &journal).unwrap();
            prepare().unwrap();
            fs::rename(&directory, transaction.join("before")).unwrap();
            let blocked = prepare();
            let original = inventory(&transaction.join("before")).unwrap();
            fs::write(&path, b"{").unwrap();
            prepare().unwrap();
            let mut foreign = journal.clone();
            foreign.id = uuid::Uuid::new_v4().to_string();
            save_journal(&path, &foreign).unwrap();
            prepare().unwrap();
            journal.status = "committed".into();
            save_journal(&path, &journal).unwrap();
            prepare().unwrap();
            fs::rename(transaction.join("next"), transaction.join("rolled-forward")).unwrap();
            let rollback = prepare();
            drop(state);
            cleanup(&root);
            assert_eq!(blocked.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED, "{folder}");
            assert_eq!(original, journal.before);
            assert_eq!(rollback.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED, "{folder}");
        }
    }

    #[test]
    fn moved_history_recovers_locally_and_ignores_orphan_journals() {
        let (old, live, transaction, path, mut journal) = setup();
        journal.status = "committing".into();
        save_journal(&path, &journal).unwrap();
        fs::rename(&live, transaction.join("before")).unwrap();
        let moved = root();
        fs::rename(&old, &moved).unwrap();
        let directory = moved.join("mods");
        let pending = require_no_pending(&directory);
        let recovered = recover_one(&directory, &journal.id);
        let restored = inventory(&directory).unwrap();
        let orphan = moved.join(path.strip_prefix(&old).unwrap());
        fs::remove_dir_all(orphan.parent().unwrap().join("next")).unwrap();
        save_journal(&orphan, &journal).unwrap();
        let available = require_no_pending(&directory);
        let rows = history(&directory);
        cleanup(&moved);
        assert_eq!(pending.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
        assert_eq!(recovered.unwrap().status, "recovered");
        assert_eq!(restored, journal.before);
        available.unwrap();
        assert!(!rows.unwrap()[0].can_recover);
    }

    #[test]
    fn orphaned_initial_rollback_does_not_claim_unrelated_live_files() {
        let (root, live, transaction, path, mut journal) = setup();
        journal.before_exists = false;
        journal.before.clear();
        journal.status = "rollingBack".into();
        fs::remove_dir_all(transaction.join("next")).unwrap();
        save_journal(&path, &journal).unwrap();
        let pending = require_no_pending(&live);
        let explicit = recover_one(&live, &journal.id);
        let unchanged = live.join("old.jar").is_file();
        cleanup(&root);
        pending.unwrap();
        assert!(explicit.is_err() && unchanged);
    }

    #[test]
    fn copied_completed_history_does_not_block_new_changes() {
        let (old, live, transaction, path, mut journal) = setup();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        let copy = root();
        let directory = copy.join("mods");
        let copied_path = copy.join(path.strip_prefix(&old).unwrap());
        fs::create_dir_all(copied_path.parent().unwrap()).unwrap();
        fs::copy(&path, &copied_path).unwrap();
        let available = require_no_pending(&directory);
        let rows = history(&directory);
        cleanup(&copy);
        cleanup(&old);
        available.unwrap();
        let row = &rows.unwrap()[0];
        assert_eq!(row.status, "committed");
        assert!(!row.can_recover);
    }

    #[test]
    fn journal_reopens_two_full_size_inventories() {
        let (root, live, _, path, mut journal) = setup();
        journal.before = (0..100_000).map(|i| FileRecord {
            relative: format!("resource-{i:05}.jar"),
            size: 1,
            sha256: "0".repeat(64),
        }).collect();
        journal.after = journal.before.clone();
        save_journal(&path, &journal).unwrap();
        assert!(fs::metadata(&path).unwrap().len() > MAX_METADATA_BYTES as u64);
        let reopened = read_journal(&path, &live);
        cleanup(&root);
        let reopened = reopened.unwrap();
        assert_eq!(reopened.before, journal.before);
        assert_eq!(reopened.after, journal.after);
    }

    #[test]
    fn parked_originals_block_planning_while_next_is_unavailable() {
        let (root, live, transaction, path, mut journal) = setup();
        journal.status = "parking".into();
        save_journal(&path, &journal).unwrap();
        fs::rename(&live, transaction.join("before")).unwrap();
        // Make the next lookup fail while the original is still parked.
        let next = transaction.join("next");
        let unavailable = transaction.join("unavailable");
        fs::rename(&next, &unavailable).unwrap();
        let check = require_no_pending(&live);
        fs::rename(unavailable, next).unwrap();
        recover_one(&live, &journal.id).unwrap();
        assert!(live.join("old.jar").is_file());
        cleanup(&root);
        assert_eq!(check.unwrap_err(), crate::errors::RESOURCE_RECOVERY_REQUIRED);
    }

    #[test]
    fn follow_c12_exit_while_verifying_parked_changes_is_recoverable() {
        let (root, live, transaction, path, mut journal) = setup();
        let exited = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
                fs::write(from.join("user.jar"), b"external").unwrap();
                rename_to_vacant(from, to)?;
                panic!("exit after parking");
            }, fs_rename)
        }));
        assert!(exited.is_err());
        fs::create_dir(&live).unwrap();
        assert!(recover_one(&live, &journal.id).is_err());
        fs::remove_dir(&live).unwrap();
        let recovered = recover_one(&live, &journal.id);
        let added = fs::read(live.join("user.jar"));
        cleanup(&root);
        assert_eq!(recovered.unwrap().status, "recovered");
        assert_eq!(added.unwrap(), b"external");
    }

    #[cfg(windows)]
    #[test]
    fn follow_c12_unreadable_parked_tree_can_be_restored_after_unlock() {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, live, transaction, path, mut journal) = setup();
        let mut held = None;
        let error = commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
            fs::write(from.join("user.jar"), b"external").unwrap();
            rename_to_vacant(from, to)?;
            fs::create_dir(from).unwrap();
            held = Some(fs::OpenOptions::new().read(true).share_mode(0).open(to.join("user.jar")).unwrap());
            Ok(())
        }, fs_rename);
        assert!(error.is_err());
        drop(held);
        fs::remove_dir(&live).unwrap();
        let recovered = recover_one(&live, &journal.id);
        let added = fs::read(live.join("user.jar"));
        cleanup(&root);
        assert_eq!(recovered.unwrap().status, "recovered");
        assert_eq!(added.unwrap(), b"external");
    }

    #[test]
    fn c12_a_file_added_after_the_check_stops_the_commit_and_stays_live() {
        let (root, live, transaction, path, mut journal) = setup();
        // Another launcher adds a file after the final check, just before the live tree moves.
        let error = commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
            fs::write(from.join("user.jar"), b"another launcher").unwrap();
            rename_to_vacant(from, to)
        }, fs_rename);
        let added = fs::read(live.join("user.jar"));
        let old = live.join("old.jar").is_file();
        let published = live.join("new.jar").exists();
        let parked = transaction.join("before").exists();
        let saved = read_journal(&path, &live).map(|saved| saved.status);
        cleanup(&root);
        assert!(error.is_err(), "the commit stops");
        assert_eq!(added.unwrap(), b"another launcher");
        assert!(old && !published && !parked, "the live tree is put back unchanged");
        assert_eq!(journal.status, "failed");
        assert_eq!(saved.unwrap(), "failed");
    }

    #[test]
    fn c12_a_changed_tree_that_cannot_be_put_back_stays_recoverable() {
        let (root, live, transaction, path, mut journal) = setup();
        let error = commit_parking_using(&live, &transaction, &path, &mut journal, |from, to| {
            fs::write(from.join("user.jar"), b"another launcher").unwrap();
            rename_to_vacant(from, to)?;
            // Something takes the live name before the tree can go back.
            fs::create_dir(from).unwrap();
            Ok(())
        }, fs_rename);
        let published = live.join("new.jar").exists();
        fs::remove_dir(&live).unwrap();
        let recovered = recover_one(&live, &journal.id);
        let added = fs::read(live.join("user.jar"));
        let old = live.join("old.jar").is_file();
        cleanup(&root);
        assert!(error.is_err() && !published);
        assert_eq!(journal.status, "recoveryRequired");
        assert_eq!(recovered.unwrap().status, "recovered");
        assert_eq!(added.unwrap(), b"another launcher");
        assert!(old);
    }

    #[test]
    fn real_directory_commit_and_rollback_preserve_unknown_jars() {
        let (root, directory, transaction, path, mut journal) = setup();
        commit_using(&directory, &transaction, &path, &mut journal, |a, b| {
            fs::rename(a, b)
        })
        .unwrap();
        assert!(directory.join("new.jar").is_file());
        assert!(!directory.join("old.jar").exists());
        assert_eq!(
            fs::read(directory.join("unknown-user.jar")).unwrap(),
            b"private user jar"
        );
        rollback(&directory, &journal.id).unwrap();
        assert!(directory.join("old.jar").is_file());
        assert!(!directory.join("new.jar").exists());
        assert_eq!(
            fs::read(directory.join("unknown-user.jar")).unwrap(),
            b"private user jar"
        );
        cleanup(&root);
    }
    #[test]
    fn h05_aborted_preflight_closes_the_journal_and_leaves_writers_unblocked() {
        for (case, expected) in [
            ("live-changed", "原资源目录发生变化"),
            ("stage-changed", "暂存目录校验失败"),
            ("before-exists", "事务备份目录已存在"),
        ] {
            let (root, live, transaction, path, mut journal) = setup();
            save_journal(&path, &journal).unwrap();
            assert!(require_no_pending(&live).is_err(), "a crashed staged transaction is recoverable");
            match case {
                "live-changed" => fs::write(live.join("user-edit.jar"), b"user change").unwrap(),
                "stage-changed" => fs::remove_file(transaction.join("next/new.jar")).unwrap(),
                "before-exists" => fs::create_dir(transaction.join("before")).unwrap(),
                _ => unreachable!(),
            }
            let original_files = inventory(&live).unwrap();
            let err = commit_using(&live, &transaction, &path, &mut journal, |_, _| {
                panic!("preflight failure must not reach publication")
            }).unwrap_err();
            let after = inventory(&live).unwrap();
            let persisted = read_journal(&path, &live).unwrap();
            let pending = require_no_pending(&live);
            cleanup(&root);
            assert!(err.contains(expected), "{case}: {err}");
            assert_eq!(after, original_files, "{case}");
            assert_eq!(persisted.status, "failed", "{case}");
            assert!(pending.is_ok(), "{case}: {pending:?}");
        }
    }

    #[test]
    fn publishing_failure_restores_the_complete_original_directory() {
        let (root, directory, transaction, path, mut journal) = setup();
        assert!(
            commit_using(&directory, &transaction, &path, &mut journal, |_, _| Err(
                std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated publish failure"
                )
            ))
            .is_err()
        );
        assert!(directory.join("old.jar").is_file());
        assert!(!directory.join("new.jar").exists());
        assert_eq!(
            fs::read(directory.join("unknown-user.jar")).unwrap(),
            b"private user jar"
        );
        cleanup(&root);
    }
    #[test]
    fn rollback_never_discards_files_added_after_an_update() {
        let (root, directory, transaction, path, mut journal) = setup();
        commit_using(&directory, &transaction, &path, &mut journal, |a, b| {
            fs::rename(a, b)
        })
        .unwrap();
        fs::write(directory.join("another-user.jar"), b"later user data").unwrap();
        assert!(rollback(&directory, &journal.id).is_err());
        assert_eq!(
            fs::read(directory.join("another-user.jar")).unwrap(),
            b"later user data"
        );
        cleanup(&root);
    }
    #[cfg(windows)]
    #[test]
    fn occupied_directory_leaves_rollback_retryable() {
        use std::os::windows::fs::OpenOptionsExt;
        let (root, directory, transaction, path, mut journal) = setup();
        commit_using(&directory, &transaction, &path, &mut journal, |a, b| {
            fs::rename(a, b)
        })
        .unwrap();
        let occupied = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x3)
            .open(directory.join("unknown-user.jar"))
            .unwrap();
        assert!(rollback(&directory, &journal.id).is_err());
        drop(occupied);
        assert!(directory.join("new.jar").is_file());
        rollback(&directory, &journal.id).unwrap();
        assert!(directory.join("old.jar").is_file());
        cleanup(&root);
    }
    #[test]
    fn interrupted_commit_recovers_at_each_persisted_boundary() {
        for (marker, point) in [
            ("staged", 0),
            ("committing", 0),
            ("committing", 1),
            ("committing", 2),
            ("committing", 3),
            ("committing", 4),
            ("recoveryRequired", 1),
            ("recoveryRequired", 5),
        ] {
            let (root, live, transaction, path, mut journal) = setup();
            if point >= 1 {
                fs::rename(&live, transaction.join("before")).unwrap();
            }
            if (2..=5).contains(&point) {
                fs::rename(transaction.join("next"), &live).unwrap();
            }
            if (3..=5).contains(&point) {
                let saved_after = if point == 5 {
                    "uncommitted"
                } else {
                    "interrupted"
                };
                fs::rename(&live, transaction.join(saved_after)).unwrap();
            }
            if point == 4 {
                fs::rename(transaction.join("before"), &live).unwrap();
            }
            journal.status = marker.into();
            save_journal(&path, &journal).unwrap();
            recover(&live).unwrap_or_else(|error| panic!("{marker}/{point}: {error}"));
            assert_eq!(
                inventory(&live).unwrap(),
                journal.before,
                "{marker}/{point}"
            );
            assert_eq!(
                read_journal(&path, &live).unwrap().status,
                "recovered",
                "{marker}/{point}"
            );
            let preserved = match point {
                0 | 1 => transaction.join("next"),
                2..=4 => transaction.join("interrupted"),
                _ => transaction.join("uncommitted"),
            };
            assert_eq!(
                inventory(&preserved).unwrap(),
                journal.after,
                "{marker}/{point}"
            );
            recover(&live).unwrap();
            assert_eq!(inventory(&live).unwrap(), journal.before);
            assert_eq!(inventory(&preserved).unwrap(), journal.after);
            cleanup(&root);
        }
    }

    #[test]
    fn interrupted_rollback_completes_without_losing_either_copy() {
        for (point, marker) in [
            (0, "rollingBack"),
            (1, "rollingBack"),
            (2, "rollingBack"),
            (1, "committed"), // Legacy: the attempt to return rolled-forward also failed.
        ] {
            let (root, live, transaction, path, mut journal) = setup();
            commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
            if point >= 1 {
                fs::rename(&live, transaction.join("rolled-forward")).unwrap();
            }
            if point >= 2 {
                fs::rename(transaction.join("before"), &live).unwrap();
            }
            journal.status = marker.into();
            save_journal(&path, &journal).unwrap();
            for _ in 0..2 {
                recover(&live).unwrap_or_else(|error| panic!("rollback {marker}/{point}: {error}"));
                assert_eq!(read_journal(&path, &live).unwrap().status, "rolledBack");
                assert_eq!(inventory(&live).unwrap(), journal.before);
                assert_eq!(
                    inventory(&transaction.join("rolled-forward")).unwrap(),
                    journal.after
                );
            }
            cleanup(&root);
        }
    }

    #[test]
    fn empty_before_is_not_treated_as_a_missing_backup() {
        let (root, live, transaction, path, mut journal) = setup();
        fs::remove_file(live.join("old.jar")).unwrap();
        fs::remove_file(live.join("unknown-user.jar")).unwrap();
        journal.before.clear();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        fs::remove_dir(transaction.join("before")).unwrap();
        journal.status = "rollingBack".into();
        save_journal(&path, &journal).unwrap();

        assert!(recover_one(&live, &journal.id).is_err());
        assert!(!history(&live).unwrap()[0].can_recover);
        require_no_pending(&live).unwrap();
        assert_eq!(inventory(&live).unwrap(), journal.after);
        assert!(!transaction.join("rolled-forward").exists());
        cleanup(&root);
    }

    #[test]
    fn interrupted_initial_install_preserves_absence_but_initial_rollback_creates_empty_live() {
        for (marker, point) in [
            ("committing", 0),
            ("committing", 1),
            ("rollingBack", 1),
            ("rollingBack", 2),
        ] {
            let (root, live, transaction, path, mut journal) = setup();
            fs::remove_file(live.join("old.jar")).unwrap();
            fs::remove_file(live.join("unknown-user.jar")).unwrap();
            fs::remove_dir(&live).unwrap();
            journal.before_exists = false;
            journal.before.clear();
            journal.status = marker.into();
            if point >= 1 {
                fs::rename(transaction.join("next"), &live).unwrap();
            }
            if marker == "rollingBack" {
                fs::rename(&live, transaction.join("rolled-forward")).unwrap();
                if point == 2 {
                    fs::create_dir(&live).unwrap();
                }
            }
            save_journal(&path, &journal).unwrap();
            let rollback = marker == "rollingBack";
            for _ in 0..2 {
                recover(&live).unwrap();
                assert_eq!(live.is_dir(), rollback);
                assert_eq!(
                    read_journal(&path, &live).unwrap().status,
                    if rollback { "rolledBack" } else { "recovered" }
                );
                let preserved = if rollback {
                    "rolled-forward"
                } else if point == 0 {
                    "next"
                } else {
                    "interrupted"
                };
                assert_eq!(
                    inventory(&transaction.join(preserved)).unwrap(),
                    journal.after
                );
            }
            cleanup(&root);
        }
    }

    #[test]
    fn recovery_checks_backup_before_moving_live_and_queries_never_restore() {
        let (root, live, transaction, path, mut journal) = setup();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        journal.status = "committing".into();
        save_journal(&path, &journal).unwrap();
        let rows = history(&live).unwrap();
        assert_eq!(rows[0].status, "committing");
        assert_eq!(inventory(&live).unwrap(), journal.after);
        assert_eq!(
            inventory(&transaction.join("before")).unwrap(),
            journal.before
        );

        fs::write(transaction.join("before/old.jar"), b"changed").unwrap();
        assert!(recover(&live).is_err());
        assert_eq!(inventory(&live).unwrap(), journal.after);
        assert_eq!(
            fs::read(transaction.join("before/old.jar")).unwrap(),
            b"changed"
        );
        assert!(!transaction.join("interrupted").exists());
        assert_eq!(read_journal(&path, &live).unwrap().status, "committing");
        cleanup(&root);
    }

    #[test]
    fn recovery_never_replaces_current_files_when_snapshots_disagree() {
        for point in [
            "occupied-interrupted",
            "changed-live",
            "corrupt-forward",
            "bad-state",
        ] {
            let (root, live, transaction, path, mut journal) = setup();
            commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
            journal.status = match point {
                "corrupt-forward" => "rollingBack",
                "bad-state" => "unrecognized",
                _ => "committing",
            }
            .into();
            match point {
                "occupied-interrupted" => {
                    fs::create_dir(transaction.join("interrupted")).unwrap();
                    fs::write(transaction.join("interrupted/other.jar"), b"unrelated").unwrap();
                }
                "changed-live" => fs::write(live.join("later.jar"), b"independent").unwrap(),
                "corrupt-forward" => {
                    fs::create_dir(transaction.join("rolled-forward")).unwrap();
                    fs::write(transaction.join("rolled-forward/new.jar"), b"corrupt").unwrap();
                }
                _ => {}
            }
            save_journal(&path, &journal).unwrap();
            let active = inventory(&live).unwrap();
            let backups = inventory(&transaction.join("before")).unwrap();
            assert!(recover(&live).is_err(), "{point}");
            assert_eq!(inventory(&live).unwrap(), active, "{point}");
            assert_eq!(
                inventory(&transaction.join("before")).unwrap(),
                backups,
                "{point}"
            );
            assert_eq!(
                read_journal(&path, &live).unwrap().status,
                journal.status,
                "{point}"
            );
            cleanup(&root);
        }
    }

    #[test]
    fn direct_writers_guard_recovery_before_creating_or_downloading_resources() {
        let local = include_str!("content.rs")
            .split_once("pub async fn import_local_resources(")
            .unwrap()
            .1
            .split_once("#[cfg(test)]")
            .unwrap()
            .0;
        let curseforge = include_str!("curseforge.rs")
            .split_once("pub(crate) async fn install_curseforge(")
            .unwrap()
            .1
            .split_once("#[cfg(test)]")
            .unwrap()
            .0;
        for (command, body, acquire, target, side_effect) in [
            (
                "local",
                local,
                "let _guard = state.operation.lock().await;",
                "let directory = safe_join(&root, folder)?",
                "plan_local_imports(&root, &paths, &resource_type)?",
            ),
            (
                "CurseForge",
                curseforge,
                "with_reserved_resource_task",
                "crate::resources::resource_target(state",
                "let key = service_key(state)?",
            ),
        ] {
            let body = &crate::storage::executable_source(body);
            let guarded = body.find("require_no_pending(").expect(command);
            assert!(
                body.find(acquire).unwrap() < guarded,
                "{command}"
            );
            assert!(body.find(target).unwrap() < guarded, "{command}");
            assert!(guarded < body.find(side_effect).unwrap(), "{command}");
        }
    }

    #[test]
    fn interrupted_io_after_displacing_live_is_retryable_and_not_reported_as_conflict() {
        for commit_marker_failure in [false, true] {
            let (root, live, transaction, path, mut journal) = setup();
            commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
            journal.status = "committing".into();
            save_journal(&path, &journal).unwrap();

            let error = recover_one_using(
                &live,
                &journal.id,
                |from, to| {
                    if !commit_marker_failure && to == live {
                        return Err("injected interruption before second rename".into());
                    }
                    rename_to_vacant(from, to)
                },
                |_, _| Err("injected interruption before terminal journal marker".into()),
            )
            .err()
            .unwrap();
            assert_eq!(error.code, "resource.recoveryIncomplete");
            assert_eq!(read_journal(&path, &live).unwrap().status, "committing");
            let original_location = if commit_marker_failure {
                live.clone()
            } else {
                assert!(!live.exists());
                transaction.join("before")
            };
            assert_eq!(inventory(&original_location).unwrap(), journal.before);
            let preserved = transaction.join("interrupted");
            assert_eq!(inventory(&preserved).unwrap(), journal.after);

            for _ in 0..2 {
                assert_eq!(recover_one(&live, &journal.id).unwrap().status, "recovered");
                assert_eq!(inventory(&live).unwrap(), journal.before);
                assert_eq!(inventory(&preserved).unwrap(), journal.after);
            }
            cleanup(&root);
        }
    }

    #[test]
    fn explicit_recovery_of_an_ordinary_committed_row_is_not_a_false_success() {
        let (root, live, transaction, path, mut journal) = setup();
        commit_using(&live, &transaction, &path, &mut journal, fs_rename).unwrap();
        let error = recover_one(&live, &journal.id).err().unwrap();
        assert_eq!(error.code, "resource.recoveryNotNeeded");
        assert_eq!(inventory(&live).unwrap(), journal.after);
        assert_eq!(
            inventory(&transaction.join("before")).unwrap(),
            journal.before
        );
        cleanup(&root);
    }

    fn fs_rename(from: &Path, to: &Path) -> std::io::Result<()> {
        fs::rename(from, to)
    }

    fn chain_version(id: &str, dependency: Option<&str>) -> Version {
        let mut value = serde_json::json!({
            "id": format!("{id}-version"),
            "project_id": id,
            "game_versions": ["1.21.1"],
            "loaders": ["fabric"],
            "version_type": "release",
            "files": [{
                "filename": format!("{id}.jar"),
                "url": "https://cdn.modrinth.com/fixture",
                "primary": true,
                "size": 1,
                "hashes": {"sha512": "a".repeat(128)},
            }],
        });
        if let Some(dependency) = dependency {
            value["dependencies"] = serde_json::json!([{
                "dependency_type": "required",
                "project_id": dependency,
            }]);
        }
        serde_json::from_value(value).unwrap()
    }

    struct ChainSource {
        requests: std::sync::atomic::AtomicUsize,
    }

    impl DependencySource for ChainSource {
        async fn resolve_required(&self, project: &str) -> Result<RequiredResolution, String> {
            self.requests.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let index: usize = project
                .strip_prefix('p')
                .and_then(|value| value.parse().ok())
                .ok_or("bad chain project")?;
            Ok(RequiredResolution::Versions(vec![chain_version(
                &format!("p{index}"),
                Some(&format!("p{}", index + 1)),
            )]))
        }

        async fn pinned_version(&self, _: Option<&str>, _: &str) -> Result<Version, String> {
            Err("unused".into())
        }

        fn installed(&self, _: &str) -> Vec<Version> {
            Vec::new()
        }
    }

    #[test]
    fn a_required_dependency_chain_deeper_than_the_limit_is_rejected() {
        let root = root();
        fs::create_dir_all(&root).unwrap();
        let state = LauncherState::test_fixture(
            root.join("data"),
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        );
        let source = ChainSource {
            requests: std::sync::atomic::AtomicUsize::new(0),
        };
        let error = match tauri::async_runtime::block_on(resolve_dependency_plan(
            &state,
            &source,
            chain_version("p0", Some("p1")),
            true,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
        )) {
            Ok(_) => panic!("a 17-level chain must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("16 层"), "{error}");
        assert_eq!(
            source.requests.load(std::sync::atomic::Ordering::SeqCst),
            MAX_DEPENDENCY_DEPTH,
            "depth 17 must be rejected before fetching"
        );
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn circular_required_dependencies_are_rejected() {
        let graph = HashMap::from([
            ("a".into(), vec!["b".into()]),
            ("b".into(), vec!["a".into()]),
        ]);
        assert!(check_cycle(&graph).is_err());
    }

    struct FanoutSource {
        requests: std::sync::atomic::AtomicUsize,
        second_wave_for: Option<String>,
        second_wave_count: usize,
    }

    impl DependencySource for FanoutSource {
        async fn resolve_required(&self, project: &str) -> Result<RequiredResolution, String> {
            self.requests
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut deps = Vec::new();
            if self.second_wave_for.as_deref() == Some(project) {
                for index in 0..self.second_wave_count {
                    deps.push(serde_json::json!({
                        "dependency_type": "required",
                        "project_id": format!("b{index}"),
                    }));
                }
            }
            let version: Version = serde_json::from_value(serde_json::json!({
                "id": format!("{project}-v1"),
                "project_id": project,
                "game_versions": ["1.21.1"],
                "loaders": ["fabric"],
                "version_type": "release",
                "dependencies": deps,
                "files": [{
                    "filename": format!("{project}.jar"),
                    "url": "https://cdn.modrinth.com/fixture",
                    "primary": true,
                    "size": 1,
                    "hashes": {"sha512": "a".repeat(128)},
                }],
            }))
            .unwrap();
            Ok(RequiredResolution::Versions(vec![version]))
        }

        async fn pinned_version(&self, _: Option<&str>, _: &str) -> Result<Version, String> {
            Err("unused".into())
        }

        fn installed(&self, _: &str) -> Vec<Version> {
            Vec::new()
        }
    }

    #[test]
    fn project_cap_is_enforced_before_fetching_including_queued_nodes() {
        let root = root();
        fs::create_dir_all(&root).unwrap();
        let state = LauncherState::test_fixture(
            root.join("data"),
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        );
        // 1) A single root with 80 required dependencies stops before fetching any of them.
        let wide_deps: Vec<_> = (0..80)
            .map(|index| serde_json::json!({"dependency_type": "required", "project_id": format!("d{index}")}))
            .collect();
        let wide_root: Version = serde_json::from_value(serde_json::json!({
            "id": "root-v1", "project_id": "root", "game_versions": ["1.21.1"],
            "loaders": ["fabric"], "version_type": "release", "dependencies": wide_deps,
            "files": [{"filename": "root.jar", "url": "https://cdn.modrinth.com/fixture", "primary": true, "size": 1, "hashes": {"sha512": "a".repeat(128)}}],
        }))
        .unwrap();
        let source = FanoutSource {
            requests: std::sync::atomic::AtomicUsize::new(0),
            second_wave_for: None,
            second_wave_count: 0,
        };
        let error = match tauri::async_runtime::block_on(resolve_dependency_plan(
            &state,
            &source,
            wide_root,
            true,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
        )) {
            Ok(_) => panic!("80 required dependencies must be rejected"),
            Err(error) => error,
        };
        assert_eq!(crate::errors::expected(error).code, "resource.dependencyLimit");
        assert_eq!(
            source.requests.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "cap must stop before issuing any dependency fetch"
        );

        // 2) Root queues 40 projects; the first queued node declares 30 more (41 + 30 > 64).
        // Counting queued nodes stops before fetching any of the 30 extra projects.
        let first_wave: Vec<_> = (0..40)
            .map(|index| serde_json::json!({"dependency_type": "required", "project_id": format!("a{index}")}))
            .collect();
        let queued_root: Version = serde_json::from_value(serde_json::json!({
            "id": "root-v1", "project_id": "root", "game_versions": ["1.21.1"],
            "loaders": ["fabric"], "version_type": "release", "dependencies": first_wave,
            "files": [{"filename": "root.jar", "url": "https://cdn.modrinth.com/fixture", "primary": true, "size": 1, "hashes": {"sha512": "a".repeat(128)}}],
        }))
        .unwrap();
        let queued_source = FanoutSource {
            requests: std::sync::atomic::AtomicUsize::new(0),
            second_wave_for: Some("a0".into()),
            second_wave_count: 30,
        };
        let error = match tauri::async_runtime::block_on(resolve_dependency_plan(
            &state,
            &queued_source,
            queued_root,
            true,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
        )) {
            Ok(_) => panic!("41 queued + 30 new must exceed the 64-project cap"),
            Err(error) => error,
        };
        assert_eq!(crate::errors::expected(error).code, "resource.dependencyLimit");
        assert_eq!(
            queued_source
                .requests
                .load(std::sync::atomic::Ordering::SeqCst),
            40,
            "none of the 30 second-wave dependencies may be fetched once queued nodes already leave too few slots"
        );
        drop(state);
        cleanup(&root);
    }

    #[test]
    fn modrinth_incompatible_pinned_version_with_mismatched_project_behaves_as_before() {
        struct MismatchedPinnedSource {
            installed_project_b: Option<Version>,
        }
        impl DependencySource for MismatchedPinnedSource {
            async fn resolve_required(&self, _: &str) -> Result<RequiredResolution, String> {
                Err("unused".into())
            }
            async fn pinned_version(
                &self,
                project: Option<&str>,
                version: &str,
            ) -> Result<Version, String> {
                let real: Version = serde_json::from_value(serde_json::json!({
                    "id": version,
                    "project_id": "project-b",
                    "game_versions": ["1.21.1"],
                    "loaders": ["fabric"],
                    "version_type": "release",
                    "files": [{
                        "filename": "project-b.jar",
                        "url": "https://cdn.modrinth.com/fixture",
                        "primary": true,
                        "size": 1,
                        "hashes": {"sha512": "b".repeat(128)},
                    }],
                }))
                .unwrap();
                // Mirror ModrinthSource::pinned_version's consistency check.
                if project.is_some_and(|expected| expected != real.project_id) {
                    return Err("固定前置版本与项目标识不一致".into());
                }
                Ok(real)
            }
            fn installed(&self, project: &str) -> Vec<Version> {
                self.installed_project_b
                    .iter()
                    .filter(|version| version.project_id == project)
                    .cloned()
                    .collect()
            }
        }
        let root = root();
        fs::create_dir_all(&root).unwrap();
        let state = LauncherState::test_fixture(
            root.join("data"),
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        );
        let selected: Version = serde_json::from_value(serde_json::json!({
            "id": "root-v1",
            "project_id": "root",
            "game_versions": ["1.21.1"],
            "loaders": ["fabric"],
            "version_type": "release",
            "dependencies": [{
                "dependency_type": "incompatible",
                "project_id": "project-a",
                "version_id": "pinned-b-v1",
            }],
            "files": [{
                "filename": "root.jar",
                "url": "https://cdn.modrinth.com/fixture",
                "primary": true,
                "size": 1,
                "hashes": {"sha512": "a".repeat(128)},
            }],
        }))
        .unwrap();

        // When pinned-b-v1 is NOT installed, the inconsistent project_id on an
        // incompatible relation must not fail the install.
        let ok = tauri::async_runtime::block_on(resolve_dependency_plan(
            &state,
            &MismatchedPinnedSource {
                installed_project_b: None,
            },
            selected.clone(),
            true,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
        ));
        assert!(ok.is_ok(), "unexpected error: {:?}", ok.err());

        // When pinned-b-v1 IS installed (under its real project-b), it still refuses.
        let installed_b: Version = serde_json::from_value(serde_json::json!({
            "id": "pinned-b-v1",
            "project_id": "project-b",
            "game_versions": ["1.21.1"],
            "loaders": ["fabric"],
            "version_type": "release",
            "files": [{
                "filename": "project-b.jar",
                "url": "https://cdn.modrinth.com/fixture",
                "primary": true,
                "size": 1,
                "hashes": {"sha512": "b".repeat(128)},
            }],
        }))
        .unwrap();
        let err = match tauri::async_runtime::block_on(resolve_dependency_plan(
            &state,
            &MismatchedPinnedSource {
                installed_project_b: Some(installed_b),
            },
            selected,
            true,
            "1.21.1",
            Some("fabric"),
            ResourceKind::Mod,
        )) {
            Ok(_) => panic!("installed incompatible pinned version must refuse"),
            Err(error) => error,
        };
        assert_eq!(crate::errors::expected(err).code, "resource.dependencyIncompatible");
        drop(state);
        cleanup(&root);
    }
}
