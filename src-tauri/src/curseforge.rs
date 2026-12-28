//! CurseForge integration uses only the user's own encrypted service key.
//! API contract: https://docs.curseforge.com/rest-api/

use crate::{
    curseforge_api::{CfFile, Dependency, MAX_FILE, Project, Response, api, api_client, class_id, client_file, compatible, distribution_error, download_url, expected_hashes, file_dependencies, file_hashes, file_hashes_checked, files_page, in_task, is_restricted_file, kind_for_class, loader_tags, manual_reason, matches, newer, newest_release, project_page, service_key, version_label},
    curseforge_identity::{LocalFile, candidate_names, identify, local_files},
    errors::{AppResult, DiscoverSource, curseforge::{CF_RATE_LIMITED, DEPENDENCY_INSTALL_FIRST, DEPENDENCY_MANUAL_DOWNLOAD, NOT_FOUND}, discover_failure},
    mod_metadata::refuse_duplicate_mod,
    modrinth_api::{Dependency as PlanDependency, FileHashes, ResourceFile, Version},
    resource_catalog::ResourceInstall,
    resource_request::{ResourceKind, project_id},
    resource_targets::{ManualDownload, ResourceTargetPlan, TargetCandidate, VersionLite},
    resource_transactions::{self, DependencySource, InstallEntry, InstallSource, RequiredResolution, StagedFile},
    state::LauncherState,
    storage::{safe_join, validate_id},
};
use futures_util::StreamExt;
use sha1::{Digest, Sha1};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::AsyncWriteExt;

pub(crate) type ResourceUpdate = crate::resource_transactions::ResourceUpdate;

fn dependency_manual_error(project: &Project, file: &CfFile, kind: ResourceKind) -> String {
    let page = project_page(project);
    let folder = kind.folder();
    format!(
        "{DEPENDENCY_MANUAL_DOWNLOAD}「{}」文件 {}（{}）禁止第三方分发或未提供可用下载地址。请从 {} 手动下载并放入实例的 {} 目录。\t{}",
        project.name,
        file.file_name,
        file.id,
        page,
        folder,
        serde_json::json!({
            "name": project.name,
            "file": file.file_name,
            "url": page,
            "folder": folder,
        })
    )
}

fn dependency_install_first_error(project: &Project, dep_kind: Option<ResourceKind>) -> String {
    let folder = dep_kind.map(ResourceKind::folder).unwrap_or("");
    format!(
        "{DEPENDENCY_INSTALL_FIRST}「{}」属于其他资源分类，请先在实例中安装此依赖，再重试；当前资源尚未写入。\t{}",
        project.name,
        serde_json::json!({
            "name": project.name,
            "folder": folder,
        })
    )
}

fn dependency_unavailable_error(name: &str, reason: &str) -> String {
    format!(
        "{}{name}\t{reason}",
        crate::errors::RESOURCE_DEPENDENCY_UNAVAILABLE_PREFIX
    )
}
fn dependency_request_error(id: u64, error: String) -> String {
    if error == NOT_FOUND {
        dependency_unavailable_error(&id.to_string(), NOT_FOUND)
    } else {
        error
    }
}

fn prefer_dependency(best: &mut Option<CfFile>, file: CfFile) {
    let rank = |file: &CfFile| match file.release_type {
        1 => 2,
        2 => 1,
        _ => 0,
    };
    if best.as_ref().is_none_or(|old| rank(&file) > rank(old)
        || (rank(&file) == rank(old) && newer(&file, old)))
    {
        *best = Some(file);
    }
}

fn available_dependency(project: &Project, kind: ResourceKind, file: Option<CfFile>) -> Result<CfFile, String> {
    let unavailable = |reason: &str| dependency_unavailable_error(&project.name, reason);
    let file = file.ok_or_else(|| unavailable("必需前置没有适用于当前游戏版本和加载器的文件"))?;
    validate_id(&file.file_name).map_err(|reason| unavailable(&reason))?;
    if !kind.accepts(&file.file_name) {
        return Err(unavailable("必需前置文件类型与资源分类不匹配"));
    }
    if file.file_length == 0 || file.file_length > MAX_FILE {
        return Err(unavailable("必需前置文件大小无效或超过 1 GiB"));
    }
    if is_restricted_file(project, &file) {
        return Err(dependency_manual_error(project, &file, kind));
    }
    expected_hashes(&file).map_err(|reason| unavailable(&reason))?;
    Ok(file)
}

/// A CurseForge file in the shape the shared dependency planner and resource
/// transaction expect. Downloading still uses the original `CfFile` (SHA-1,
/// MD5, file id and the exact download URL).
fn plan_version(file: &CfFile) -> Version {
    Version {
        id: file.id.to_string(),
        project_id: file.mod_id.to_string(),
        version_type: match file.release_type {
            1 => "release",
            2 => "beta",
            3 => "alpha",
            _ => "unknown",
        }
        .into(),
        name: version_label(file),
        version_number: file.file_name.clone(),
        date_published: file.file_date.clone(),
        game_versions: file.game_versions.clone(),
        loaders: loader_tags(file),
        dependencies: file
            .dependencies
            .iter()
            .map(|dependency| PlanDependency {
                dependency_type: match dependency.relation_type {
                    3 => "required",
                    5 => "incompatible",
                    2 => "optional",
                    // Embedded library, tool and include are not installable
                    // dependencies; unknown relation types are treated the same
                    // way so they never block a normal install.
                    _ => "embedded",
                }
                .into(),
                project_id: Some(dependency.mod_id.to_string()),
                version_id: None,
                file_name: None,
            })
            .collect(),
        environment: String::new(),
        files: vec![ResourceFile {
            filename: file.file_name.clone(),
            url: file.download_url.clone().unwrap_or_default(),
            primary: true,
            size: file.file_length,
            hashes: FileHashes {
                sha512: String::new(),
            },
        }],
    }
}

/// CurseForge dependency lookup for the shared planner. Project and file
/// answers are cached for the duration of one install, so every project is
/// requested at most once. `installed` holds the enabled local files the
/// fingerprint service identified in the target folder (project id → sorted
/// `(file name, file)` entries). `other_installed` lazily caches scans of
/// sibling class folders (e.g. `mods/` when installing a resource pack or
/// shader) for check-only cross-category dependencies and incompatible
/// projects of another class.
struct CurseforgeDependencySource<'a> {
    state: &'a LauncherState,
    client: &'a reqwest::Client,
    key: &'a str,
    minecraft: &'a str,
    loader: Option<&'a str>,
    detected_loader: Option<&'a str>,
    game_dir: Option<&'a Path>,
    kind: ResourceKind,
    resource_type: &'a str,
    installed: HashMap<u64, Vec<(String, CfFile)>>,
    other_installed: Mutex<HashMap<u64, HashMap<u64, Vec<(String, CfFile)>>>>,
    projects: Mutex<HashMap<u64, Project>>,
    files: Mutex<HashMap<u64, CfFile>>,
}

impl CurseforgeDependencySource<'_> {
    fn remember(&self, project: Project, file: CfFile) {
        if let Ok(mut projects) = self.projects.lock() {
            projects.insert(project.id, project);
        }
        if let Ok(mut files) = self.files.lock() {
            files.insert(file.id, file);
        }
    }

    fn file(&self, id: &str) -> Option<CfFile> {
        let id = id.parse::<u64>().ok()?;
        if let Some(file) = self.files.lock().ok()?.get(&id).cloned() {
            return Some(file);
        }
        self.installed
            .values()
            .flatten()
            .find(|(_, file)| file.id == id)
            .map(|(_, file)| file.clone())
    }

    async fn project(&self, id: u64) -> Result<Project, String> {
        if let Some(project) = self.projects.lock().ok().and_then(|projects| projects.get(&id).cloned()) {
            return Ok(project);
        }
        self.state.control.checkpoint().await?;
        let answer: Response<Project> = in_task(
            self.state,
            api(self.client, self.key, &format!("mods/{id}"), &[]),
        )
        .await
        .map_err(|error| dependency_request_error(id, error))?;
        if answer.data.id != id || answer.data.game_id != 432 {
            let label = if answer.data.name.trim().is_empty() {
                id.to_string()
            } else {
                answer.data.name
            };
            return Err(dependency_unavailable_error(
                &label,
                "CurseForge 必需前置的项目身份或游戏不一致",
            ));
        }
        if let Ok(mut projects) = self.projects.lock() {
            projects.insert(id, answer.data.clone());
        }
        Ok(answer.data)
    }

    /// Cross-category and unknown-class (`class_id: None`) dependencies are
    /// check-only: never install them into a folder whose kind does not match.
    /// Check the folder matching the dependency's class under `game_dir`,
    /// counting enabled files only.
    async fn check_cross_category(&self, project: &Project) -> Result<(), String> {
        let dep_class = project.class_id.unwrap_or(0);
        let Some(dep_kind) = kind_for_class(dep_class) else {
            return Err(dependency_install_first_error(project, None));
        };
        let Some(game_dir) = self.game_dir else {
            return Err(dependency_install_first_error(project, Some(dep_kind)));
        };
        let dep_loader = (dep_kind == ResourceKind::Mod)
            .then_some(self.detected_loader)
            .flatten();
        if dep_kind == ResourceKind::Mod && dep_loader.is_none() {
            return Err(dependency_install_first_error(project, Some(dep_kind)));
        }
        let found = self.installed_in_class(game_dir, dep_class, dep_kind).await?;
        let present = found.get(&project.id).is_some_and(|files| {
            files
                .iter()
                .any(|(_, file)| compatible(file, self.minecraft, dep_loader))
        });
        if present {
            Ok(())
        } else {
            Err(dependency_install_first_error(project, Some(dep_kind)))
        }
    }

    /// The enabled files identified in the folder of `class` under
    /// `game_dir`, scanned at most once per install.
    async fn installed_in_class(
        &self,
        game_dir: &Path,
        class: u64,
        kind: ResourceKind,
    ) -> Result<HashMap<u64, Vec<(String, CfFile)>>, String> {
        let cached = self
            .other_installed
            .lock()
            .ok()
            .and_then(|map| map.get(&class).cloned());
        if let Some(found) = cached {
            return Ok(found);
        }
        let directory = safe_join(game_dir, kind.folder())?;
        let scanned = if directory.exists() {
            installed_dependencies(self.state, self.client, self.key, &directory, kind, None)
                .await?
        } else {
            HashMap::new()
        };
        if let Ok(mut map) = self.other_installed.lock() {
            map.insert(class, scanned.clone());
        }
        Ok(scanned)
    }

    /// The local file name of an enabled copy of `id`, in the target folder
    /// first, then in another class folder already scanned.
    fn local_name(&self, id: u64) -> Option<String> {
        let first = |found: &HashMap<u64, Vec<(String, CfFile)>>| {
            found
                .get(&id)
                .and_then(|files| files.first())
                .map(|(name, _)| name.clone())
        };
        first(&self.installed).or_else(|| {
            self.other_installed
                .lock()
                .ok()
                .and_then(|map| map.values().find_map(first))
        })
    }

    /// Newest compatible release first, then the newest beta, and only then
    /// another release type (an alpha or a file whose type is unset).
    async fn selected_file(&self, project: &Project) -> Result<CfFile, String> {
        let loader = (self.kind == ResourceKind::Mod)
            .then_some(self.loader)
            .flatten();
        let mut best = None;
        for page in 0..10 {
            self.state.control.checkpoint().await?;
            let (files, _) = in_task(
                self.state,
                files_page(self.client, self.key, project.id, self.minecraft, loader, page * 50),
            )
            .await
            .map_err(|error| dependency_request_error(project.id, error))?;
            let short = files.len() < 50;
            for file in files {
                if !compatible(&file, self.minecraft, loader) {
                    continue;
                }
                prefer_dependency(&mut best, file);
            }
            // Pages are newest first: the first release found is the newest.
            if best.as_ref().is_some_and(|file| file.release_type == 1) || short {
                break;
            }
        }
        let file = available_dependency(project, self.kind, best)?;
        if let Ok(mut files) = self.files.lock() {
            files.insert(file.id, file.clone());
        }
        Ok(file)
    }
}

impl DependencySource for CurseforgeDependencySource<'_> {
    async fn resolve_required(&self, project: &str) -> Result<RequiredResolution, String> {
        let id = project_id(project)?;
        let project = self.project(id).await?;
        let expected_class = class_id(self.resource_type)?;
        if project.class_id != Some(expected_class) {
            self.check_cross_category(&project).await?;
            return Ok(RequiredResolution::SatisfiedExternal);
        }
        let file = self.selected_file(&project).await?;
        Ok(RequiredResolution::Versions(vec![plan_version(&file)]))
    }

    async fn pinned_version(
        &self,
        _project: Option<&str>,
        _version: &str,
    ) -> Result<Version, String> {
        // CurseForge dependencies name a project, never a pinned file.
        Err("CurseForge 必需前置不支持固定文件版本".into())
    }

    fn installed(&self, project: &str) -> Vec<Version> {
        let Ok(id) = project_id(project) else {
            return Vec::new();
        };
        self.installed
            .get(&id)
            .map(|files| files.iter().map(|(_, file)| plan_version(file)).collect())
            .unwrap_or_default()
    }

    /// A fingerprint match remains a conflict even when the project page
    /// disappears or loses its class. Scan each sibling folder only once,
    /// regardless of how many incompatible projects the file declares.
    async fn installed_anywhere(&self, project: &str) -> Result<Vec<Version>, String> {
        let here = self.installed(project);
        let Some(game_dir) = self.game_dir.filter(|_| here.is_empty()) else {
            return Ok(here);
        };
        let id = project_id(project)?;
        let versions = |files: &[(String, CfFile)]| files.iter().map(|(_, file)| plan_version(file)).collect();
        let pending = {
            let cache = self.other_installed.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(files) = cache.values().find_map(|found| found.get(&id)) {
                return Ok(versions(files));
            }
            let target = class_id(self.resource_type)?;
            [6, 12, 6552].into_iter()
                .filter(|class| *class != target && !cache.contains_key(class))
                .collect::<Vec<_>>()
        };
        for class in pending {
            let Some(kind) = kind_for_class(class) else { continue };
            let found = self.installed_in_class(game_dir, class, kind).await?;
            if let Some(files) = found.get(&id) {
                return Ok(versions(files));
            }
        }
        Ok(here)
    }

    async fn project_label(&self, project: &str) -> String {
        let Ok(id) = project_id(project) else {
            return project.to_owned();
        };
        let local_name = self.local_name(id);
        let project_name = if let Some(cached) = self
            .projects
            .lock()
            .ok()
            .and_then(|projects| projects.get(&id).map(|project| project.name.clone()))
        {
            Some(cached)
        } else {
            self.project(id).await.ok().map(|project| project.name)
        };
        match (project_name, local_name) {
            (Some(name), Some(file)) => format!("{name} ({file})"),
            (Some(name), None) => name,
            (None, Some(file)) => file,
            (None, None) => project.to_owned(),
        }
    }
}

/// Groups identified local files by project id in deterministic order:
/// preferring `preferred` `(mod_id, file_id)` first, then sorted by filename
/// and file id.
fn group_installed(
    identified: HashMap<String, (u64, CfFile)>,
    preferred: Option<(u64, u64)>,
) -> HashMap<u64, Vec<(String, CfFile)>> {
    let mut entries: Vec<(String, CfFile)> = identified
        .into_iter()
        .map(|(name, (_, file))| (name, file))
        .collect();
    entries.sort_by(|(left_name, left_file), (right_name, right_file)| {
        let left_pref = preferred == Some((left_file.mod_id, left_file.id));
        let right_pref = preferred == Some((right_file.mod_id, right_file.id));
        right_pref
            .cmp(&left_pref)
            .then_with(|| left_name.cmp(right_name))
            .then_with(|| left_file.id.cmp(&right_file.id))
    });
    let mut found: HashMap<u64, Vec<(String, CfFile)>> = HashMap::new();
    for (name, file) in entries {
        found.entry(file.mod_id).or_default().push((name, file));
    }
    found
}

/// The enabled local files CurseForge identifies, keyed by project id, in
/// deterministic order: preferring `preferred` `(mod_id, file_id)` first, then
/// sorted by filename and file id. Disabled `.disabled` files are excluded.
async fn installed_dependencies(
    state: &LauncherState,
    client: &reqwest::Client,
    key: &str,
    directory: &Path,
    kind: ResourceKind,
    preferred: Option<(u64, u64)>,
) -> Result<HashMap<u64, Vec<(String, CfFile)>>, String> {
    let mut names = candidate_names(directory, kind, &HashSet::new());
    names.retain(|(_, enabled)| *enabled);
    if names.is_empty() {
        return Ok(HashMap::new());
    }
    let locals = local_files(state, directory, names).await?;
    if locals.is_empty() {
        return Ok(HashMap::new());
    }
    let identified = in_task(state, identify(client, key, &locals)).await?;
    Ok(group_installed(identified, preferred))
}

// Consult previous successes in the private copy first. An unselected
// directory is read directly, and only for dependencies that need it.
fn dependency_directory(game: &Path, live_game: Option<&Path>, kind: ResourceKind) -> Result<PathBuf, String> {
    let staged = safe_join(game, kind.folder())?;
    if let Some(live) = live_game {
        if !staged.try_exists().map_err(|error| error.to_string())? {
            return safe_join(live, kind.folder());
        }
    }
    Ok(staged)
}

async fn enabled_hashes(
    state: &LauncherState, directory: PathBuf, kind: ResourceKind,
) -> Result<HashMap<String, String>, String> {
    let checkpoint = state.control.blocking_checkpoint();
    tokio::task::spawn_blocking(move || {
        let mut known = HashMap::new();
        checkpoint()?;
        if !directory.try_exists().map_err(|error| error.to_string())? {
            return Ok(known);
        }
        for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
            checkpoint()?;
            let path = entry.map_err(|error| error.to_string())?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()).filter(|name| kind.accepts(name)) else {
                continue;
            };
            let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            if !metadata.is_file() || crate::storage::linked(&metadata) {
                continue;
            }
            let (a, b, _) = file_hashes_checked(&path, &checkpoint)?;
            for hash in [format!("1:{a}"), format!("2:{b}")] {
                known.insert(hash, format!("{}/{name}", kind.folder()));
            }
        }
        Ok(known)
    }).await.map_err(|error| error.to_string())?
}

pub(crate) async fn check_dependencies(
    state: &LauncherState,
    client: &reqwest::Client,
    key: &str,
    selected: &CfFile,
    game_dir: &Path,
    minecraft: &str,
    loader: Option<&str>,
    live_game: Option<&Path>,
) -> Result<Vec<String>, String> {
    if !selected
        .dependencies
        .iter()
        .any(|d| d.relation_type == 3 || d.relation_type == 5)
    {
        return Ok(Vec::new());
    }
    crate::resource_transactions::require_no_resource_transaction(live_game.unwrap_or(game_dir))?;
    let mut installed = HashMap::new();
    let mut kept = Vec::new();
    let mut enabled_projects = HashMap::new();
    let mut conflict_hashes = HashMap::new();
    let mut scanned_projects = false;
    let mut pending: VecDeque<Dependency> = selected.dependencies.clone().into();
    let mut visited = HashSet::new();
    let mut missing = Vec::new();
    while let Some(dependency) = pending.pop_front() {
        state.control.checkpoint().await?;
        if ![3, 5].contains(&dependency.relation_type)
            || !visited.insert((dependency.mod_id, dependency.relation_type))
        {
            continue;
        }
        if visited.len() > 64 {
            return Err("CurseForge 依赖关系超过安全处理上限，请手动检查".into());
        }
        if dependency.mod_id == selected.mod_id && dependency.relation_type == 3 {
            return Err("CurseForge 依赖关系回指当前项目，拒绝循环依赖".into());
        }
        let request_error = |error| dependency_request_error(dependency.mod_id, error);
        let project: Response<Project> =
            in_task(state, api(client, key, &format!("mods/{}", dependency.mod_id), &[])).await.map_err(request_error)?;
        if project.data.id != dependency.mod_id || project.data.game_id != 432 {
            return Err(dependency_unavailable_error(&dependency.mod_id.to_string(), "项目身份或游戏不一致"));
        }
        let incompatible = dependency.relation_type == 5;
        if incompatible {
            // Class and game tags describe compatible candidates, not what is
            // enabled on disk. Identify all three folders once per update.
            if !scanned_projects {
                for kind in [ResourceKind::Mod, ResourceKind::ResourcePack, ResourceKind::Shader] {
                    let directory = dependency_directory(game_dir, live_game, kind)?;
                    if let std::collections::hash_map::Entry::Vacant(slot) = installed.entry(class_id(kind.project_type())?) {
                        slot.insert(enabled_hashes(state, directory.clone(), kind).await?);
                    }
                    enabled_projects.extend(installed_dependencies(state, client, key, &directory, kind, None).await?);
                }
                // Only search file lists if some enabled bytes remain unidentified.
                let identified: HashSet<_> = enabled_projects.values().flatten()
                    .filter_map(|(_, file)| file.hashes.iter().find(|hash| hash.algo == 1))
                    .map(|hash| format!("1:{}", hash.value.to_ascii_lowercase()))
                    .collect();
                if installed.values().flat_map(|files| files.keys()).any(|hash| hash.starts_with("1:") && !identified.contains(hash)) {
                    conflict_hashes.extend(installed.values().flat_map(|files| files.clone()));
                }
                scanned_projects = true;
            }
            if let Some((name, _)) = enabled_projects.get(&dependency.mod_id).and_then(|files| files.first()) {
                return Err(format!("{}{name}", crate::errors::RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX));
            }
        }
        let class = project.data.class_id.unwrap_or(0);
        // Long local names and MD5-only files can miss fingerprint identification.
        // Apply class, game version and loader filters only to required dependencies.
        let (hashes, game_version, dependency_loader) = if incompatible {
            (Some(&conflict_hashes), "", None)
        } else {
            if let Some(kind) = kind_for_class(class) {
                if let std::collections::hash_map::Entry::Vacant(slot) = installed.entry(class) {
                    let directory = dependency_directory(game_dir, live_game, kind)?;
                    slot.insert(enabled_hashes(state, directory, kind).await?);
                }
            }
            (installed.get(&class), minecraft, (class == 6).then_some(loader).flatten())
        };
        let known = hashes.filter(|hashes| !hashes.is_empty());
        let mut found = None;
        let mut candidate = None;
        if known.is_some() || dependency.relation_type == 3 {
            for offset in (0..500).step_by(50) {
                state.control.checkpoint().await?;
                let (files, total) = in_task(
                    state,
                    files_page(client, key, dependency.mod_id, game_version, dependency_loader, offset),
                )
                .await.map_err(request_error)?;
                let last = files.len() < 50 || (incompatible && total == Some((offset + files.len()) as u64));
                for file in files {
                    let eligible = if incompatible {
                        matches!(file.game_id, 0 | 432)
                    } else {
                        compatible(&file, minecraft, dependency_loader)
                    };
                    if !eligible {
                        continue;
                    }
                    if let Some(hashes) = known {
                        if let Ok(expected) = expected_hashes(&file) {
                            let best = expected.iter().find(|v| v.0 == 1).unwrap_or(&expected[0]);
                            if let Some(path) = hashes.get(&format!("{}:{}", best.0, best.1)) {
                                kept.push(path.clone());
                                found = Some(file);
                                break;
                            }
                        } else if !is_restricted_file(&project.data, &file) {
                            return Err(dependency_unavailable_error(&project.data.name, "依赖文件缺少校验"));
                        }
                    }
                    prefer_dependency(&mut candidate, file);
                }
                if found.is_some() || last || (known.is_none() && candidate.as_ref().is_some_and(|f| f.release_type == 1)) {
                    break;
                }
                if offset == 450 && known.is_some() {
                    return Err(format!(
                        "「{}」兼容文件过多，无法完整核对；请先安装其最新兼容版本再重试",
                        project.data.name
                    ));
                }
            }
        }
        if incompatible {
            if found.is_some() {
                return Err(format!("{}{}", crate::errors::RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX, project.data.name));
            }
        } else if let Some(file) = found {
            pending.extend(file.dependencies);
        } else {
            let kind = kind_for_class(class).ok_or_else(|| dependency_install_first_error(&project.data, None))?;
            available_dependency(&project.data, kind, candidate)?;
            missing.push(format!(
                "{}（项目 {}）",
                project.data.name, dependency.mod_id
            ));
        }
    }
    if !missing.is_empty() {
        missing.sort();
        missing.dedup();
        return Err(format!(
            "缺少、未启用或版本不兼容的必需依赖：{}。请先安装这些依赖；当前资源尚未写入。",
            missing.join("、")
        ));
    }
    Ok(kept)
}

#[allow(clippy::too_many_arguments)]
async fn download(
    state: &LauncherState,
    project: &Project,
    file: &CfFile,
    directory: &Path,
    kind: ResourceKind,
    duplicates: Duplicates<'_>,
    reuse: Option<&crate::part_store::Reuse>,
    progress: Option<&crate::resource_catalog::ResourceProgress>,
) -> Result<StagedFile, String> {
    validate_id(&file.file_name)?;
    if !kind.accepts(&file.file_name) {
        return Err("CurseForge 文件类型与资源分类不匹配".into());
    }
    if is_restricted_file(project, file) {
        return Err(distribution_error(project, file));
    }
    let expected = expected_hashes(file)?;
    if file.file_length == 0 || file.file_length > MAX_FILE {
        return Err("CurseForge 文件大小无效或超过 1 GiB".into());
    }
    let url = download_url(file.download_url.as_deref().ok_or("资源缺少下载地址")?)?;
    if let Some(progress) = progress {
        progress.emit(
            state,
            "resource-download",
            0,
            1,
            0,
            file.file_length,
            &format!("下载 {}", file.file_name),
        );
    }
    crate::storage::checked_absolute(directory)?;
    fs::create_dir_all(directory).map_err(|_| "无法创建资源目录")?;
    let target = safe_join(directory, &file.file_name)?;
    let staged = kind == ResourceKind::Mod && duplicates.stage().is_some();
    if target.exists() {
        if target.is_file() && matches(&file_hashes(&target)?, file.file_length, &expected) {
            if let Some((aside, planned)) = duplicates.stage() {
                if kind == ResourceKind::Mod {
                    set_aside_duplicate_mods(&target, directory, &file.file_name, aside, planned)?;
                    // The selected file itself must still be there (its name may
                    // differ in case only); otherwise nothing is committed.
                    if !target.is_file() {
                        return Err("选定文件已不在暂存目录中，原目录未改变".into());
                    }
                }
            }
            if let Some(progress) = progress {
                progress.emit(
                    state,
                    "resource-download",
                    1,
                    1,
                    file.file_length,
                    file.file_length,
                    &format!("复用已校验文件 {}", file.file_name),
                );
            }
            return Ok(StagedFile {
                path: target,
                written: false,
            });
        }
        // In a staged replace a same-named enabled copy of this mod is set aside
        // below; any other same-named file is still refused there.
        if !staged {
            return Err(format!(
            "已存在内容不同的同名文件 {}，已保留原文件，请先备份或重命名",
            file.file_name
        ));
        }
    }
    let builder = reqwest::Client::builder()
        .user_agent(concat!(
            "VoxelightLauncher/",
            env!("CARGO_PKG_VERSION"),
            " (Tauri desktop)"
        ))
        .connect_timeout(Duration::from_secs(20))
        .redirect(crate::request_pacing::redirect_policy(
            |next, _| download_url(next).is_ok(),
            "重定向过多",
            "重定向到非 CurseForge CDN",
        ));
    #[cfg(test)]
    let builder = match crate::modrinth_api::test_endpoints() {
        Some(endpoints) => ["mediafilez.forgecdn.net", "edge.forgecdn.net", "media.forgecdn.net"]
            .into_iter()
            .fold(builder, |builder, host| builder.resolve(host, endpoints.cdn)),
        None => builder,
    };
    let client = crate::state::for_state_builder(state, builder)?
        .build()
        .map_err(|_| "无法创建资源下载客户端")?;
    let temporary = safe_join(
        directory,
        &format!(".curseforge-{}.part", uuid::Uuid::new_v4()),
    )?;
    let result = async {
        if !download_part(state, &client, &url, file, &expected, reuse, &temporary, progress).await? {
            let origin = crate::sources::origin(&url);
            let _connection = loop {
                crate::download_io::wait_for_download(&state.control, &origin, CF_RATE_LIMITED).await?;
                let permit = state.control.connection().await?;
                if crate::request_pacing::cooldown(&origin).is_none() {
                    break permit;
                }
            };
            let control = &state.control;
            let response = crate::parts::within_stall(&control, client.get(url).send())
                .await?
                .map_err(|error| crate::network::proxy_auth_code(&error)
                    .unwrap_or_else(|| "CurseForge 下载连接失败".into()))?;
            if response.status() == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
                return Err(crate::errors::network::Error::Authentication.code().into());
            }
            if !response.status().is_success() {
                let http = crate::request_pacing::HttpFailure::from_response(&response);
                http.record(&origin, Duration::from_millis(500));
                if http.over_budget() || http.status == 429 {
                    return Err(CF_RATE_LIMITED.into());
                }
                return Err(format!("CurseForge 资源下载失败（HTTP {}）", http.status));
            }
            download_url(response.url().as_str())?;
            if response
                .content_length()
                .is_some_and(|size| size != file.file_length)
            {
                return Err("下载大小与 CurseForge 声明不一致".into());
            }
            let mut output = tokio::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)
                .await
                .map_err(|_| "无法创建临时资源文件")?;
            let mut sha1 = Sha1::new();
            let mut md5 = md5::Context::new();
            let mut count = 0u64;
            let mut stream = response.bytes_stream();
            while let Some(chunk) = crate::parts::within_stall(&control, stream.next()).await? {
                state.control.checkpoint().await?;
                let chunk = chunk.map_err(|_| "CurseForge 文件传输中断")?;
                state.control.throttle(chunk.len()).await?;
                count = count.saturating_add(chunk.len() as u64);
                if count > file.file_length {
                    return Err("下载内容超过声明大小".into());
                }
                sha1.update(&chunk);
                md5.consume(&chunk);
                output
                    .write_all(&chunk)
                    .await
                    .map_err(|_| "资源写入失败，请检查磁盘空间")?;
                if let Some(progress) = progress {
                    progress.emit(
                        state,
                        "resource-download",
                        0,
                        1,
                        count,
                        file.file_length,
                        &format!("下载 {}", file.file_name),
                    );
                }
            }
            output.sync_all().await.map_err(|_| "无法保存资源文件")?;
            drop(output);
            let values = (
                format!("{:x}", sha1.finalize()),
                format!("{:x}", md5.compute()),
                count,
            );
            if !matches(&values, file.file_length, &expected) {
                return Err("CurseForge SHA-1 / MD5 或大小校验失败，文件未安装".into());
            }
        }
        state.control.checkpoint().await?;
        crate::storage::checked_absolute(directory)?;
        let target = safe_join(directory, &file.file_name)?;
        if kind == ResourceKind::Mod {
            if let Some((aside, planned)) = duplicates.stage() {
                set_aside_duplicate_mods(&temporary, directory, &file.file_name, aside, planned)?;
            } else if matches!(duplicates, Duplicates::Refuse) {
                refuse_duplicate_mod(&temporary, directory, &target)?;
            }
        }
        if target.exists() {
            return Err("下载期间出现同名文件，现有文件未覆盖".into());
        }
        // H08: publish without replacing a file that appeared meanwhile.
        crate::storage::publish_archive_file(&temporary, &target)
            .map_err(|_| "无法提交已校验资源：目标文件已存在或无法写入，现有文件未覆盖")?;
        if let Some(reuse) = reuse {
            reuse.moved(&temporary, &target);
        }
        if let Some(progress) = progress {
            progress.emit(
                state,
                "resource-download",
                1,
                1,
                file.file_length,
                file.file_length,
                &format!("已校验 {}", file.file_name),
            );
        }
        Ok(StagedFile {
            path: target,
            written: true,
        })
    }
    .await;
    if result.is_err() {
        // A verified file goes back to its part before the leftovers go.
        if let Some(reuse) = reuse {
            reuse.restore();
        }
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    result
}

/// Brings `file` into `temporary` through its resumable part (1 MiB or more,
/// with a SHA-1). The part lives beside the game folder, outside any staged
/// copy, so a failed or cancelled install leaves it for the next one. False
/// when there is no part (a small file, no SHA-1, a folder elsewhere, a part
/// held by another download, or an unusable parts folder): the caller
/// downloads in one go.
#[allow(clippy::too_many_arguments)]
async fn download_part(
    state: &LauncherState,
    client: &reqwest::Client,
    url: &reqwest::Url,
    file: &CfFile,
    expected: &[(u32, String)],
    reuse: Option<&crate::part_store::Reuse>,
    temporary: &Path,
    progress: Option<&crate::resource_catalog::ResourceProgress>,
) -> Result<bool, String> {
    let key = expected
        .iter()
        .find(|(algo, _)| *algo == 1)
        .and_then(|(_, hex)| crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, hex, file.file_length))
        .filter(|_| file.file_length >= crate::part_store::RESUME_MIN);
    let (Some(key), Some(reuse)) = (key, reuse) else { return Ok(false) };
    // Held by another download, or a parts folder that cannot be used.
    let Some(part) = reuse.store().open(&key, file.file_length).ok().flatten() else {
        return Ok(false);
    };
    let origin = crate::sources::origin(url);
    if !part.complete() {
        crate::download_io::wait_for_download(&state.control, &origin, CF_RATE_LIMITED).await?;
    }
    let mut slot = Some(part);
    let mut sha1 = Sha1::new();
    let mut md5 = md5::Context::new();
    let control = &state.control;
    let report = |done: u64| {
        if let Some(progress) = progress {
            progress.emit(
                state,
                "resource-download",
                0,
                1,
                done,
                file.file_length,
                &format!("下载 {}", file.file_name),
            );
        }
    };
    let reporting = crate::parts::Reporting {
        hooks: &control,
        report: &report,
    };
    let transferred = crate::parts::transfer(
        client.get(url.clone()),
        url,
        &mut slot,
        file.file_length,
        &reporting,
        &|response| download_url(response.url().as_str()).map(|_| ()),
        &mut |bytes| {
            sha1.update(bytes);
            md5.consume(bytes);
        },
    )
    .await;
    if let Err(error) = transferred {
        if let Some(http) = crate::request_pacing::HttpFailure::from_part(&error) {
            http.record(&origin, Duration::from_millis(500));
        }
        if error == crate::part_store::OVERRUN {
            // Bytes from an answer longer than the file are not continued.
            if let Some(part) = slot.take() {
                part.discard();
            }
        }
        return Err(crate::resource_downloads::transfer_message(error, "CurseForge"));
    }
    let part = slot.take().ok_or("资源下载分片不可用")?;
    let values = (format!("{:x}", sha1.finalize()), format!("{:x}", md5.compute()), file.file_length);
    if !matches(&values, file.file_length, expected) {
        part.discard();
        return Err("CurseForge SHA-1 / MD5 或大小校验失败，文件未安装".into());
    }
    crate::part_store::publish_new_off_task(part, temporary)
        .await
        .map_err(|_| "无法移入已校验的资源文件，原目录未改变")?;
    // Back to its part if the install does not complete.
    reuse.add(&key, file.file_length, temporary);
    Ok(true)
}

/// Moves a downloaded file to its `.disabled` name in the stage without
/// replacing anything there; the stage's list of verified downloads follows.
fn publish_disabled(downloaded: &Path, next: &Path, file_name: &str, reuse: Option<&crate::part_store::Reuse>) -> Result<PathBuf, String> {
    let disabled = safe_join(next, &format!("{file_name}.disabled"))?;
    crate::storage::publish_archive_file(downloaded, &disabled)
        .map_err(|_| "已存在同名的停用文件，原目录未改变".to_string())?;
    if let Some(reuse) = reuse {
        reuse.moved(downloaded, &disabled);
    }
    Ok(disabled)
}

/// What a download does about other enabled copies of the same mod.
#[derive(Clone, Copy)]
enum Duplicates<'a> {
    /// A new instance: refuse to add a second enabled copy. Kept for the
    /// download-level tests; installs now stage every copy through SetAside.
    #[allow(dead_code)]
    Refuse,
    /// A staged copy: move them into this folder (journaled, can be rolled back).
    SetAside(&'a Path),
    Planned(&'a Path, &'a HashSet<String>),
    /// A disabled file is being updated: enabled copies are not touched.
    Keep,
}

impl<'a> Duplicates<'a> {
    fn stage(self) -> Option<(&'a Path, Option<&'a HashSet<String>>)> {
        match self {
            Self::SetAside(aside) => Some((aside, None)),
            Self::Planned(aside, destinations) => Some((aside, Some(destinations))),
            _ => None,
        }
    }
}

fn set_aside_duplicate_mods(
    downloaded: &Path, directory: &Path, target: &str, aside: &Path, planned: Option<&HashSet<String>>,
) -> Result<(), String> {
    let ids = crate::mod_metadata::declared_mod_ids(downloaded);
    let duplicates = crate::mod_metadata::overlapping_jars(directory, &ids, downloaded);
    for (name, existing) in &duplicates {
        let key = name.to_lowercase();
        if planned.is_some_and(|files| files.contains(&key)) && key != target.to_lowercase() {
            return Err(format!("{}{name}", crate::errors::RESOURCE_DEPENDENCY_CONFLICT_PREFIX));
        }
        crate::mod_metadata::check_bundle_replacement(name, existing, &ids)?;
    }
    for (name, _) in duplicates {
        let destination = safe_join(aside, &name)?;
        if destination.exists() {
            return Err("暂存的替换目录中已有同名文件，原目录未改变".into());
        }
        fs::rename(safe_join(directory, &name)?, destination).map_err(|e| e.to_string())?;
    }
    Ok(())
}

async fn fetch_pinned_file(
    client: &reqwest::Client,
    key: &str,
    project_id: &str,
    resource_type: &str,
    file_id: u64,
) -> AppResult<(Project, CfFile)> {
    let id = crate::resource_request::project_id(project_id)?;
    if !(1..=u64::from(u32::MAX)).contains(&file_id) {
        return Err("CurseForge 文件标识无效".into());
    }
    let project: Response<Project> = api(client, key, &format!("mods/{id}"), &[]).await
        .map_err(|error| discover_failure(DiscoverSource::CurseForge, error))?;
    if project.data.id != id || project.data.game_id != 432 || project.data.class_id != Some(class_id(resource_type)?) {
        return Err("CurseForge 项目身份、游戏或分类不一致".into());
    }
    let file: Response<CfFile> = api(client, key, &format!("mods/{id}/files/{file_id}"), &[]).await
        .map_err(|error| discover_failure(DiscoverSource::CurseForge, error))?;
    Ok((project.data, file.data))
}

pub(crate) async fn get_pinned_file(
    client: &reqwest::Client,
    key: &str,
    project_id: &str,
    resource_type: &str,
    file_id: u64,
    kind: ResourceKind,
) -> AppResult<(Project, CfFile)> {
    let (project, file) = fetch_pinned_file(client, key, project_id, resource_type, file_id).await?;
    validate_pinned_file(&project, &file, file_id, kind)?;
    Ok((project, file))
}

/// Planning only needs the file's identity and compatibility. A manual-only
/// file is not an error at this point: the picker explains it and the install
/// command still refuses it.
async fn get_pinned_file_for_plan(
    client: &reqwest::Client,
    key: &str,
    project_id: &str,
    resource_type: &str,
    file_id: u64,
    kind: ResourceKind,
) -> AppResult<(Project, CfFile)> {
    let (project, file) = fetch_pinned_file(client, key, project_id, resource_type, file_id).await?;
    // A file the launcher may download must still pass every install check.
    if manual_reason(&project, &file).is_some() {
        validate_pinned_file_metadata(&project, &file, file_id, kind)?;
    } else {
        validate_pinned_file(&project, &file, file_id, kind)?;
    }
    Ok((project, file))
}

fn validate_pinned_file_metadata(project: &Project, file: &CfFile, file_id: u64, kind: ResourceKind) -> Result<(), String> {
    if file.id != file_id || file.mod_id != project.id {
        return Err("CurseForge 文件不属于所选项目".into());
    }
    if !client_file(file) {
        return Err("CurseForge 文件不可用于 Minecraft 客户端".into());
    }
    validate_id(&file.file_name)?;
    if !kind.accepts(&file.file_name) {
        return Err("CurseForge 文件类型与资源分类不匹配".into());
    }
    if file.file_length == 0 || file.file_length > MAX_FILE {
        return Err("CurseForge 文件大小无效或超过 1 GiB".into());
    }
    Ok(())
}

fn validate_pinned_file(project: &Project, file: &CfFile, file_id: u64, kind: ResourceKind) -> Result<(), String> {
    validate_pinned_file_metadata(project, file, file_id, kind)?;
    if is_restricted_file(project, file) {
        return Err(distribution_error(project, file));
    }
    expected_hashes(file)?;
    Ok(())
}

/// The install refuses every file the plan marks manual-only, with the stable
/// prefix the picker uses to show the manual-download section.
fn manual_install_refusal(project: &Project, file: &CfFile) -> Option<String> {
    manual_reason(project, file).map(|_| distribution_error(project, file))
}

/// The file's CurseForge page. It is built only from the project's own
/// `https://www.curseforge.com/minecraft/{section}/{slug}` link and the file
/// id, both inside the opener's scope; any other link gives the project page.
fn file_page(project: &Project, file: &CfFile) -> String {
    project
        .links
        .website_url
        .as_deref()
        .and_then(|value| reqwest::Url::parse(value).ok())
        .filter(|url| {
            url.scheme() == "https"
                && url.host_str() == Some("www.curseforge.com")
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
        .and_then(|url| {
            let segments: Vec<String> = url.path_segments()?.filter(|part| !part.is_empty()).map(str::to_owned).collect();
            match segments.as_slice() {
                [game, section, slug]
                    if game == "minecraft"
                        && ["mc-mods", "shaders", "texture-packs"].contains(&section.as_str())
                        && slug.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
                {
                    Some(format!("https://www.curseforge.com/minecraft/{section}/{slug}/files/{}", file.id))
                }
                _ => None,
            }
        })
        .unwrap_or_else(|| format!("https://www.curseforge.com/projects/{}", project.id))
}

fn manual_download(project: &Project, file: &CfFile) -> Option<ManualDownload> {
    manual_reason(project, file).map(|reason| ManualDownload {
        reason,
        url: file_page(project, file),
        display_name: version_label(file),
        file_name: file.file_name.clone(),
    })
}

fn pinned_metadata(file: &CfFile, kind: ResourceKind) -> VersionLite {
    let mut loaders = loader_tags(file);
    // A CurseForge resource-pack ZIP with no loader/renderer tags uses the
    // vanilla resource-pack format. Do not apply that inference to mods/shaders.
    if kind == ResourceKind::ResourcePack && loaders.is_empty() {
        loaders.push("vanilla".into());
    }
    VersionLite { id: file.id.to_string(), game_versions: file.game_versions.clone(), loaders,
        dependencies: file_dependencies(file).collect(),
        version_type: "release".into(), date_published: file.file_date.clone() }
}

fn pinned_target_plan(
    project_id: &str,
    resource_type: &str,
    kind: ResourceKind,
    project: &Project,
    file: &CfFile,
    targets: &[TargetCandidate],
    manifest: &[(String, String)],
) -> ResourceTargetPlan {
    let mut plan = crate::resource_targets::build_pinned_plan(
        project_id, &project.name, resource_type, kind, targets, &pinned_metadata(file, kind), manifest,
    );
    plan.mark_manual_download(manual_download(project, file));
    plan
}

pub(crate) async fn resolve_pinned_targets(
    state: &LauncherState,
    project_id: &str,
    resource_type: &str,
    file_id: u64,
) -> AppResult<ResourceTargetPlan> {
    ResourceKind::parse(resource_type)?;
    let key = service_key(state)?;
    let client = api_client(state)?;
    pinned_targets(state, &client, &key, project_id, resource_type, file_id, crate::manifests::manifest(state)).await
}

/// The plan for one CurseForge file. A file the launcher must not download
/// is planned with its manual-download details rather than refused.
async fn pinned_targets(
    state: &LauncherState,
    client: &reqwest::Client,
    key: &str,
    project_id: &str,
    resource_type: &str,
    file_id: u64,
    manifest: impl std::future::Future<Output = Result<serde_json::Value, String>>,
) -> AppResult<ResourceTargetPlan> {
    let kind = ResourceKind::parse(resource_type)?;
    let (project, file) = get_pinned_file_for_plan(client, key, project_id, resource_type, file_id, kind).await?;
    let manifest = crate::resource_targets::manifest_releases(manifest.await);
    let targets = crate::resource_targets::target_candidates(state)?;
    let plan = pinned_target_plan(project_id, resource_type, kind, &project, &file, &targets, &manifest);
    Ok(crate::resource_targets::with_free_folder_name(state, plan))
}

pub(crate) async fn create_with_pinned_file(
    state: &Arc<LauncherState>,
    app: Option<&tauri::AppHandle>,
    task_id: &str,
    request: crate::resource_request::ResourceRequest,
) -> AppResult<crate::resource_targets::ResourceInstanceResult> {
    use crate::resource_request::ResourceTarget;
    use crate::{
        resource_catalog::{ResourceProgress, resource_target},
        resource_deletion::require_resource_stopped, resource_targets::create_resource_instance_then_install,
        resource_tasks::with_reserved_resource_task,
    };
    let ResourceTarget::Create { game_version, loader, loader_version, name, file_id: Some(file_id), .. } = request.target.clone() else {
        return Err("请选择要安装的 CurseForge 文件".into());
    };
    let (project_id, resource_type) = (request.project_id.clone(), request.resource_type.clone());
    let (game_version, loader, loader_version, name) = (game_version.as_str(), loader.as_str(), loader_version.as_deref(), name.as_str());
    let (project_id, resource_type) = (project_id.as_str(), resource_type.as_str());
    with_reserved_resource_task(state, task_id, request.clone(), async {
        let kind = ResourceKind::parse(resource_type)?;
        let name = crate::resource_targets::resource_create_folder(state, name, game_version)?;
        let progress = ResourceProgress::new(app, game_version);
        progress.stage(state, "resource-preflight", "检查资源及必需前置");
        let key = service_key(state)?;
        let client = api_client(state)?;
        let (project, file) = state.control
            .during_cancellable_io(get_pinned_file(&client, &key, project_id, resource_type, file_id, kind))
            .await??;
        crate::resource_targets::validate_pinned_creation_pair(&pinned_metadata(&file, kind), kind, loader, game_version)?;
        // A blank instance has nothing installed yet, so this preflight only
        // resolves the dependency graph. It still refuses restricted, missing
        // cross-category, or unavailable required dependencies before the
        // loader or the instance is created.
        prepare_install(
            state,
            &client,
            &key,
            &project,
            &file,
            None,
            game_version,
            (kind == ResourceKind::Mod).then_some(loader),
            (loader != "vanilla").then_some(loader),
            kind,
            resource_type,
        )
        .await?;
        state.control.checkpoint().await?;
        progress.stage(state, "resource-loader", "安装 Minecraft 及加载器");
        let parents = crate::loader_parents::LoaderParents::before_active_install(state);
        let version_id = match crate::resource_targets::prepared_version() {
            Some(version_id) => version_id,
            None => {
                let app = app.ok_or_else(|| crate::errors::AppError::from("创建实例需要启动器窗口"))?;
                if loader == "vanilla" {
                    crate::minecraft::install(state, app, game_version).await?;
                    game_version.to_owned()
                } else {
                    crate::loaders::install_loader_inner(state, app, loader, game_version, loader_version.unwrap_or("latest")).await?.version_id
                }
            }
        };
        progress.stage(state, "resource-create", "创建实例");
        let derived_from = parents.derived_from(&version_id, &name);
        create_resource_instance_then_install(state, task_id, name, version_id.clone(), derived_from, move |instance| async move {
            let version_id = instance.version_id.clone();
            require_resource_stopped(state, &version_id, Some(&instance.id))?;
            let target = resource_target(state, &version_id, Some(&instance.id), kind)?;
            crate::resource_transactions::require_no_pending(&target.directory)?;
            progress.stage(state, "resource-plan", "检查资源及必需前置");
            // The instance may share a game root with other files: scan it now
            // so an already-installed dependency is kept instead of downloaded.
            let prepared = prepare_install(
                state,
                &client,
                &key,
                &project,
                &file,
                Some(&target.directory),
                &target.minecraft,
                target.loader.as_deref(),
                target.detected_loader.as_deref(),
                kind,
                resource_type,
            )
            .await?;
            let installed = install_prepared(
                state,
                &target.directory,
                &project.name,
                kind,
                &progress,
                prepared,
            )
            .await?;
            progress.stage(state, "complete", "实例及资源安装完成");
            Ok(installed)
        }).await
    }).await
}

/// The dependency-resolved files of one CurseForge install. A `None` project
/// belongs to a dependency that is already installed and only kept.
struct PreparedInstall {
    entries: Vec<InstallEntry<(Option<Project>, CfFile)>>,
    destinations: HashSet<String>,
    projects: Vec<String>,
    root_destination: String,
    root_mod_id: u64,
}

impl PreparedInstall {
    /// True when every non-root dependency is already kept and needs no work.
    fn all_dependencies_kept(&self) -> bool {
        self.entries.iter().all(|entry| {
            entry.source.1.mod_id == self.root_mod_id
                || (entry.keep.is_some() && entry.remove.is_empty())
        })
    }
}

/// Resolves the required dependency graph and builds the staged transaction's
/// entries. `local_directory` is `None` for the preflight before a new
/// instance exists: nothing is installed then, so nothing can be skipped.
#[allow(clippy::too_many_arguments)]
async fn prepare_install(
    state: &LauncherState,
    client: &reqwest::Client,
    key: &str,
    project: &Project,
    file: &CfFile,
    local_directory: Option<&Path>,
    minecraft: &str,
    loader: Option<&str>,
    detected_loader: Option<&str>,
    kind: ResourceKind,
    resource_type: &str,
) -> Result<PreparedInstall, String> {
    // Only a file that declares required or incompatible dependencies needs
    // the local fingerprint scan. A file without dependencies keeps the
    // previous request count.
    let needs_local_identity = file
        .dependencies
        .iter()
        .any(|dependency| dependency.relation_type == 3 || dependency.relation_type == 5);
    let installed = if needs_local_identity {
        match local_directory {
            Some(directory) => {
                crate::resource_transactions::require_no_resource_transaction(directory.parent().ok_or("资源目录无效")?)?;
                installed_dependencies(
                    state,
                    client,
                    key,
                    directory,
                    kind,
                    Some((file.mod_id, file.id)),
                )
                .await?
            }
            None => HashMap::new(),
        }
    } else {
        HashMap::new()
    };
    let source = CurseforgeDependencySource {
        state,
        client,
        key,
        minecraft,
        loader,
        detected_loader,
        game_dir: local_directory.and_then(Path::parent),
        kind,
        resource_type,
        installed,
        other_installed: Mutex::new(HashMap::new()),
        projects: Mutex::new(HashMap::new()),
        files: Mutex::new(HashMap::new()),
    };
    let root_file_id = file.id;
    let root_mod_id = project.id;
    source.remember(project.clone(), file.clone());
    let nodes = resource_transactions::resolve_dependency_plan(
        state,
        &source,
        plan_version(file),
        true,
        minecraft,
        loader,
        kind,
    )
    .await?;
    let mut entries = Vec::new();
    let mut projects = Vec::new();
    let mut root_destination = None;
    let mut destinations = HashSet::new();
    for node in &nodes {
        let dependency_file = source
            .file(&node.version.id)
            .ok_or("CurseForge 安装计划缺少文件")?;
        validate_id(&dependency_file.file_name)?;
        if !kind.accepts(&dependency_file.file_name) {
            return Err("CurseForge 安装计划包含错误的文件类型".into());
        }
        // Never mark the root file as keep: it always goes through download()
        // with Duplicates::Planned so other enabled copies of the same mod
        // are moved aside inside the journaled stage.
        let keep = if dependency_file.id == root_file_id || dependency_file.mod_id == root_mod_id {
            None
        } else {
            source
                .installed
                .get(&dependency_file.mod_id)
                .and_then(|files| {
                    files
                        .iter()
                        .find(|(_, local)| local.id == dependency_file.id)
                })
                .map(|(name, _)| name.clone())
        };
        // A dependency already installed under this exact file is kept and
        // needs no project lookup; its kept entry is never downloaded.
        let dependency_project = if keep.is_none() {
            Some(source.project(dependency_file.mod_id).await?)
        } else {
            None
        };
        let destination = keep
            .clone()
            .unwrap_or_else(|| dependency_file.file_name.clone());
        if !destinations.insert(destination.to_lowercase()) {
            return Err(format!("{}{destination}", crate::errors::RESOURCE_DEPENDENCY_CONFLICT_PREFIX));
        }
        if dependency_file.id == root_file_id {
            root_destination = Some(destination.clone());
        }
        projects.push(format!("cf:{}", dependency_file.mod_id));
        entries.push(InstallEntry {
            source: (dependency_project, dependency_file),
            verify: |(_, file), path| Ok(matches(&file_hashes(path)?, file.file_length, &expected_hashes(file)?)),
            destination,
            keep,
            remove: Vec::new(),
        });
    }
    Ok(PreparedInstall {
        entries,
        destinations,
        projects,
        root_destination: root_destination.ok_or("缺少根资源计划")?,
        root_mod_id,
    })
}

/// Commits a [`PreparedInstall`] in one staged transaction.
async fn install_prepared(
    state: &Arc<LauncherState>,
    directory: &Path,
    name: &str,
    kind: ResourceKind,
    progress: &crate::resource_catalog::ResourceProgress,
    prepared: PreparedInstall,
) -> Result<ResourceInstall, String> {
    let PreparedInstall {
        entries,
        ref destinations,
        projects,
        root_destination,
        ..
    } = prepared;
    progress.begin_plan(state, entries.iter().map(|entry| (entry.source.1.file_length, entry.keep.is_some())))?;
    // Parts live beside the game folder, not in next/: they outlive a failed stage.
    let parts = crate::resource_downloads::resource_parts(state, directory).map(crate::part_store::Reuse::new);
    let reuse = parts.as_ref();
    let install_state = state.clone();
    let progress_ref = progress;
    let fetch = move |(dependency_project, dependency_file): (Option<Project>, CfFile), next: PathBuf, aside: PathBuf| {
        let state = install_state.clone();
        async move {
            let project = dependency_project.ok_or("已安装的必需前置不应再次下载")?;
            download(
                &state,
                &project,
                &dependency_file,
                &next,
                kind,
                Duplicates::Planned(&aside, destinations),
                reuse,
                Some(progress_ref),
            )
            .await
        }
    };
    resource_transactions::install_entries(
        state,
        directory,
        name,
        InstallSource::Curseforge,
        root_destination,
        projects,
        entries,
        kind,
        Some(progress),
        reuse,
        fetch,
    )
    .await
}

pub(crate) async fn install_curseforge(
    state: &Arc<LauncherState>,
    app: Option<&tauri::AppHandle>,
    task_id: &str,
    request: crate::resource_request::ResourceRequest,
) -> AppResult<ResourceInstall> {
    use crate::resource_request::ResourceTarget;
    let ResourceTarget::Existing { version_id, instance_id, file_id, .. } = request.target.clone() else {
        return Err("资源文件标识无效".into());
    };
    let (project_id, resource_type, retry) = (request.project_id.clone(), request.resource_type.clone(), request.clone());
    crate::resource_tasks::with_reserved_resource_task(state, task_id, request, async {
        let id = crate::resource_request::project_id(&project_id)?;
        let kind = ResourceKind::parse(&resource_type)?;
        crate::resource_catalog::bind_install_target(state, task_id, &retry, false)?;
        crate::resource_deletion::require_resource_stopped(state, &version_id, instance_id.as_deref())?;
        let target =
            crate::resource_catalog::resource_target(state, &version_id, instance_id.as_deref(), kind)?;
        crate::resource_transactions::require_no_pending(&target.directory)?;
        let progress = crate::resource_catalog::ResourceProgress::new(app, &version_id);
        progress.stage(state, "resource-plan", "检查资源及必需前置");
        let key = service_key(state)?;
        let client = api_client(state)?;
        let directory = target.directory;
        let minecraft = target.minecraft;
        let loader = target.loader;
        let detected_loader = target.detected_loader;
        let project: Response<Project> = in_task(state, api(&client, &key, &format!("mods/{id}"), &[])).await
            .map_err(|error| discover_failure(DiscoverSource::CurseForge, error))?;
        if project.data.id != id
            || project.data.game_id != 432
            || project.data.class_id != Some(class_id(&resource_type)?)
        {
            return Err("CurseForge 项目身份、游戏或分类不一致".into());
        }
        let file = if let Some(file_id) = file_id {
            if file_id == 0 || file_id > u32::MAX as u64 {
                return Err("CurseForge 文件标识无效".into());
            }
            let response: Response<CfFile> =
                in_task(state, api(&client, &key, &format!("mods/{id}/files/{file_id}"), &[])).await
                    .map_err(|error| discover_failure(DiscoverSource::CurseForge, error))?;
            if response.data.id != file_id || response.data.mod_id != id {
                return Err("CurseForge 文件不属于所选项目".into());
            }
            response.data
        } else {
            let file = newest_release(state, &client, &key, id, &minecraft, loader.as_deref(), None).await
                .map_err(|error| discover_failure(DiscoverSource::CurseForge, error))?
                .ok_or_else(|| crate::errors::resources::no_compatible_version(&minecraft, loader.as_deref()))?;
            crate::resource_catalog::pin_retry(state, task_id, &retry, crate::resource_catalog::Pin::Curseforge(file.id));
            file
        };
        if !compatible(&file, &minecraft, loader.as_deref()) {
            return Err(crate::errors::resources::no_compatible_version(&minecraft, loader.as_deref()));
        }
        if let Some(refusal) = manual_install_refusal(&project.data, &file) {
            return Err(refusal.into());
        }
        let exact_root = installed_already(&directory, &file)?
            && !other_enabled_copies(&directory, &file, kind)?;
        let needs_dependencies = file
            .dependencies
            .iter()
            .any(|dependency| dependency.relation_type == 3 || dependency.relation_type == 5);
        // Only a dependency-free exact file short-circuits before planning; a
        // present root with required/incompatible dependencies still resolves
        // them so missing dependencies are installed in one transaction.
        if exact_root && !needs_dependencies {
            progress.emit(state, "complete", 1, 1, file.file_length, file.file_length, "资源已是选定版本");
            return Ok(ResourceInstall {
                name: project.data.name,
                path: directory.join(&file.file_name).to_string_lossy().into_owned(),
                file_name: file.file_name,
                warning: Some("资源已是选定版本。".into()),
                update_id: None,
                dependency_count: 0,
                changed_count: 0,
                already_installed: true,
                kept_files: Vec::new(),
                batch_plan: Default::default(),
                verified_updates: Vec::new(),
            });
        }
        let prepared = prepare_install(
            state,
            &client,
            &key,
            &project.data,
            &file,
            Some(&directory),
            &minecraft,
            loader.as_deref(),
            detected_loader.as_deref(),
            kind,
            &resource_type,
        )
        .await?;
        if exact_root && prepared.all_dependencies_kept() {
            progress.begin_plan(state, prepared.entries.iter().map(|entry| (entry.source.1.file_length, true)))?;
            progress.stage(state, "complete", "资源及其必需前置已是选定版本");
            return Ok(ResourceInstall {
                name: project.data.name,
                path: directory
                    .join(&prepared.root_destination)
                    .to_string_lossy()
                    .into_owned(),
                file_name: prepared.root_destination,
                warning: Some("资源及其必需前置已是选定版本。".into()),
                update_id: None,
                dependency_count: prepared.entries.len().saturating_sub(1),
                changed_count: 0,
                already_installed: true,
                kept_files: Vec::new(),
                batch_plan: Default::default(),
                verified_updates: Vec::new(),
            });
        }
        let installed = install_prepared(
            state,
            &directory,
            &project.data.name,
            kind,
            &progress,
            prepared,
        )
        .await?;
        progress.emit(state, "complete", 1, 1, 0, 0, "资源安装完成");
        Ok(installed)
    }).await
}

/// Whether another enabled jar in `directory` declares the same mod as the
/// file of this name already there.
fn other_enabled_copies(directory: &Path, file: &CfFile, kind: ResourceKind) -> Result<bool, String> {
    if kind != ResourceKind::Mod {
        return Ok(false);
    }
    let target = safe_join(directory, &file.file_name)?;
    let ids = crate::mod_metadata::declared_mod_ids(&target);
    Ok(!crate::mod_metadata::overlapping_jars(directory, &ids, &target).is_empty())
}

/// Whether the exact file is already in `directory` (same name, size and hashes).
fn installed_already(directory: &Path, file: &CfFile) -> Result<bool, String> {
    let target = safe_join(directory, &file.file_name)?;
    Ok(target.is_file() && matches(&file_hashes(&target)?, file.file_length, &expected_hashes(file)?))
}

/// Installs `file` into `directory` through a journaled staged copy that can be
/// rolled back. The file being updated (`current`) and every other enabled copy
/// of the same mod move aside; disabled copies and unknown jars stay. With
/// `enabled: false` the new file is installed disabled.
pub(crate) async fn replace_with_file<'a>(
    state: &Arc<LauncherState>,
    target: impl Into<resource_transactions::InstallTarget<'a>>,
    kind: ResourceKind,
    project: &Project,
    file: &CfFile,
    current: &LocalFile,
    enabled: bool,
) -> Result<ResourceInstall, String> {
    validate_id(&file.file_name)?;
    let target = target.into();
    let directory = target.path;
    crate::resource_transactions::require_no_pending(directory)?;
    let installed_name = if enabled { file.file_name.clone() } else { format!("{}.disabled", file.file_name) };
    let projects = vec![format!("cf:{}", project.id)];
    // Parts live beside the game folder, not in next/: they outlive a failed stage.
    let parts = crate::resource_downloads::resource_parts(state, directory).map(crate::part_store::Reuse::new);
    let reuse = parts.as_ref();
    let expected = expected_hashes(file)?;
    let target = target.with_destinations(std::iter::once(installed_name.clone()));
    let (id, (written, replaced)) = resource_transactions::stage_commit_checked(
        state,
        target,
        &project.name,
        projects,
        None,
        reuse,
        |_, after, next| {
            after.iter().any(|record| record.relative == installed_name && record.size == file.file_length)
                && file_hashes(&next.join(&installed_name))
                    .is_ok_and(|values| matches(&values, file.file_length, &expected))
        },
        |next, aside| async move {
            let from = safe_join(&next, &current.name)?;
            if !from.is_file() || file_hashes(&from)?.0 != current.sha1 {
                return Err(crate::errors::RESOURCE_PLAN_CHANGED.into());
            }
            fs::rename(&from, safe_join(&aside, &current.name)?).map_err(|e| e.to_string())?;
            if !enabled && safe_join(&next, &file.file_name)?.exists() {
                return Err(format!("已存在同名文件 {}，停用的副本未更新，原目录未改变", file.file_name));
            }
            let duplicates = if enabled { Duplicates::SetAside(&aside) } else { Duplicates::Keep };
            let downloaded = download(state, project, file, &next, kind, duplicates, reuse, None).await?;
            if kind == ResourceKind::Mod {
                crate::mod_metadata::check_parked_bundle(&safe_join(&aside, &current.name)?, &current.name, &downloaded.path)?;
            }
            if !enabled {
                publish_disabled(&downloaded.path, &next, &file.file_name, reuse)?;
            }
            #[cfg(test)]
            if let Some(change) = tests::CHANGE_REPLACEMENT.take() {
                change(&next);
            }
            let mut replaced: Vec<String> = fs::read_dir(&aside)
                .map_err(|e| e.to_string())?
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect();
            replaced.sort();
            Ok((downloaded.written || !enabled, replaced))
        },
    )
    .await?;
    let mut notices = Vec::new();
    if !replaced.is_empty() {
        notices.push(format!("已替换 {}，可在更新历史中回滚", replaced.join("、")));
    }
    if kind == ResourceKind::Shader {
        notices.push("光影文件已安装；游戏内仍需 Iris、OptiFine 或兼容加载器才能启用。".into());
    }
    Ok(ResourceInstall {
        name: project.name.clone(),
        path: directory.join(&installed_name).to_string_lossy().into_owned(),
        file_name: installed_name,
        warning: (!notices.is_empty()).then(|| notices.join("；")),
        update_id: Some(id),
        dependency_count: 0,
        changed_count: usize::from(written),
        already_installed: false,
        kept_files: Vec::new(),
        batch_plan: Default::default(),
        verified_updates: Vec::new(),
    })
}

#[cfg(test)]
mod tests;
