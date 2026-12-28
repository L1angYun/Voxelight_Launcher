//! Resource target planning over metadata collected by the command layer.

use crate::{
    errors::{AppError, AppResult},
    instance_guards::target_running,
    models::{Instance, Persisted, ResourceDependency},
    resource_catalog::ResourceInstall,
    resource_request::{ResourceKind, ResourceRequest, ResourceTarget as ReservedTarget},
    state::LauncherState,
    version_context::{VersionSources, minecraft_context_in},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashSet, path::Path};

const MOD_LOADERS: [&str; 4] = ["fabric", "neoforge", "forge", "quilt"];

#[derive(Clone, Debug)]
pub(crate) struct VersionLite {
    pub dependencies: Vec<ResourceDependency>,
    pub id: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub version_type: String,
    pub date_published: String,
}

#[derive(Clone, Debug)]
pub(crate) struct TargetCandidate {
    pub kind: String,
    pub instance_id: Option<String>,
    pub version_id: String,
    pub name: String,
    pub game_version: Option<String>,
    pub loader: Option<String>,
    pub last_played: Option<String>,
    pub running: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TargetRow {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    pub version_id: String,
    pub name: String,
    pub game_version: String,
    pub loader: Option<String>,
    pub compatible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_version_id: Option<String>,
    pub dependencies: Vec<ResourceDependency>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoaderMatrix {
    pub loader: String,
    pub game_versions: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NewInstanceSuggestion {
    pub loader: String,
    pub game_version: String,
    pub name: String,
    pub matrix: Vec<LoaderMatrix>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResourceTargetPlan {
    pub project_id: String,
    pub title: String,
    pub project_type: String,
    pub targets: Vec<TargetRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<NewInstanceSuggestion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsupported_reason: Option<String>,
    pub manifest_unavailable: bool,
    /// The selected CurseForge file must be downloaded by hand.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub manual_only: bool,
    /// Why, where and which file, whenever `manual_only` is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manual_download: Option<ManualDownload>,
}

/// Why the launcher will not download a CurseForge file itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ManualReason {
    /// The author does not allow other apps to download the project's files.
    DistributionForbidden,
    /// CurseForge offered no download address for the file.
    NoDownloadUrl,
    /// CurseForge's address is not on one of its official download servers.
    UntrustedUrl,
}

/// A file the user downloads from CurseForge and puts in place by hand.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManualDownload {
    pub reason: ManualReason,
    /// The file's own CurseForge page, or the project page when CurseForge's
    /// project link cannot be used to build one.
    pub url: String,
    /// The name CurseForge lists the file under.
    pub display_name: String,
    /// The name of the file that goes into the resource folder.
    pub file_name: String,
}

impl ResourceTargetPlan {
    /// Marks a plan whose file cannot be installed by the launcher. The
    /// details always travel with the flag so the UI can explain both together.
    pub(crate) fn mark_manual_download(&mut self, download: Option<ManualDownload>) {
        self.manual_only = download.is_some();
        self.manual_download = download;
    }
}

pub(crate) fn build_plan(
    project_id: &str,
    title: &str,
    project_type: &str,
    kind: ResourceKind,
    candidates: &[TargetCandidate],
    versions: &[VersionLite],
    manifest: &[(String, String)],
) -> ResourceTargetPlan {
    assemble_plan(project_id, title, project_type, kind, candidates, versions, manifest,
        suggest(versions, manifest, kind, title))
}

fn assemble_plan(
    project_id: &str,
    title: &str,
    project_type: &str,
    kind: ResourceKind,
    candidates: &[TargetCandidate],
    versions: &[VersionLite],
    manifest: &[(String, String)],
    suggestion: Option<NewInstanceSuggestion>,
) -> ResourceTargetPlan {
    let targets = rows(candidates, versions, kind);
    let manifest_unavailable = manifest.is_empty();
    let unsupported_reason = if versions.is_empty() {
        Some("noVersions")
    } else if kind == ResourceKind::Mod
        && !versions.iter().any(|version| {
            version
                .loaders
                .iter()
                .any(|loader| MOD_LOADERS.contains(&loader.as_str()))
        })
    {
        let loaders: Vec<_> = versions
            .iter()
            .flat_map(|version| &version.loaders)
            .collect();
        Some(
            if !loaders.is_empty() && loaders.iter().all(|loader| loader.as_str() == "datapack") {
                "datapack"
            } else {
                "noSupportedLoader"
            },
        )
    } else if !targets.iter().any(|row| row.compatible) && suggestion.is_none() {
        Some(if manifest_unavailable {
            "manifestUnavailable"
        } else {
            "noReleaseVersions"
        })
    } else {
        None
    };
    ResourceTargetPlan {
        project_id: project_id.into(),
        title: title.into(),
        project_type: project_type.into(),
        targets,
        suggestion,
        unsupported_reason: unsupported_reason.map(str::to_string),
        manifest_unavailable,
        manual_only: false,
        manual_download: None,
    }
}

pub(crate) fn rows(
    candidates: &[TargetCandidate],
    versions: &[VersionLite],
    kind: ResourceKind,
) -> Vec<TargetRow> {
    let mut planned: Vec<_> = candidates
        .iter()
        .map(|candidate| {
            let game = candidate
                .game_version
                .as_deref()
                .filter(|game| !game.is_empty());
            let loader = candidate
                .loader
                .as_deref()
                .filter(|loader| !loader.is_empty());
            let reason = if candidate.running {
                Some("running")
            } else if game.is_none() {
                Some("metadataMissing")
            } else if kind == ResourceKind::Mod && loader.is_none_or(|loader| matches!(loader, "vanilla" | "optifine")) {
                Some("vanilla")
            } else if !versions.iter().any(|version| {
                version
                    .game_versions
                    .iter()
                    .any(|version_game| Some(version_game.as_str()) == game)
            }) {
                Some("gameVersionMismatch")
            } else if kind == ResourceKind::Mod
                && (!loader.is_some_and(|loader| MOD_LOADERS.contains(&loader))
                    || select_version(versions, kind, loader, game.unwrap()).is_none())
            {
                Some("loaderMismatch")
            } else {
                None
            };
            let selected = if reason.is_none() {
                select_version(versions, kind, loader, game.unwrap())
            } else {
                None
            };
            (
                TargetRow {
                    kind: candidate.kind.clone(),
                    instance_id: candidate.instance_id.clone(),
                    version_id: candidate.version_id.clone(),
                    name: candidate.name.clone(),
                    game_version: game.unwrap_or_default().into(),
                    loader: loader.map(str::to_string),
                    compatible: selected.is_some(),
                    reason: reason.map(str::to_string),
                    resource_version_id: selected.map(|version| version.id.clone()),
                    dependencies: selected.map(|version| version.dependencies.clone()).unwrap_or_default(),
                },
                candidate.last_played.as_deref(),
            )
        })
        .collect();
    planned.sort_by(|(left, left_played), (right, right_played)| {
        right
            .compatible
            .cmp(&left.compatible)
            .then_with(|| right_played.cmp(left_played))
    });
    planned.into_iter().map(|(row, _)| row).collect()
}

pub(crate) fn build_pinned_plan(
    project_id: &str,
    title: &str,
    project_type: &str,
    kind: ResourceKind,
    candidates: &[TargetCandidate],
    version: &VersionLite,
    manifest: &[(String, String)],
) -> ResourceTargetPlan {
    let mut plan = assemble_plan(project_id, title, project_type, kind, candidates, std::slice::from_ref(version), manifest,
        suggest_pinned(version, manifest, kind, title));
    if plan.unsupported_reason.as_deref() == Some("noReleaseVersions")
        && !MOD_LOADERS.into_iter().chain(["vanilla"]).any(|loader| supports_pinned_loader(version, kind, loader))
    {
        plan.unsupported_reason = Some("noPinnedCreationLoader".into());
    }
    plan
}

fn supports_pinned_loader(version: &VersionLite, kind: ResourceKind, loader: &str) -> bool {
    let declares = |tag: &str| version.loaders.iter().any(|value| value == tag);
    if MOD_LOADERS.contains(&loader) && declares(loader) {
        return true;
    }
    match kind {
        ResourceKind::Mod => false,
        ResourceKind::ResourcePack => loader == "vanilla" && (declares("minecraft") || declares("vanilla")),
        // The UI still warns that the renderer itself must be installed.
        ResourceKind::Shader => loader == "fabric" && declares("iris"),
    }
}

fn suggest_pinned(
    version: &VersionLite,
    manifest: &[(String, String)],
    kind: ResourceKind,
    title: &str,
) -> Option<NewInstanceSuggestion> {
    let games = ordered_games(std::iter::once(version), manifest);
    let game_version = games.first()?.clone();
    let matrix: Vec<_> = MOD_LOADERS.into_iter().chain(["vanilla"])
        .filter(|loader| supports_pinned_loader(version, kind, loader))
        .map(|loader| LoaderMatrix { loader: loader.into(), game_versions: games.clone() })
        .collect();
    let loader = matrix.first()?.loader.clone();
    Some(NewInstanceSuggestion { loader, game_version, name: title.trim().chars().take(80).collect(), matrix })
}

pub(crate) fn validate_pinned_creation_pair(
    version: &VersionLite,
    kind: ResourceKind,
    loader: &str,
    game: &str,
) -> AppResult<()> {
    (supports_pinned_loader(version, kind, loader) && version.game_versions.iter().any(|value| value == game))
        .then_some(())
        .ok_or_else(|| AppError::new("resource.noCompatibleVersion")
            .with_param("gameVersion", game).with_param("loader", loader))
}

pub(crate) fn suggest(
    versions: &[VersionLite],
    manifest: &[(String, String)],
    kind: ResourceKind,
    title: &str,
) -> Option<NewInstanceSuggestion> {
    let loaders: &[&str] = match kind {
        ResourceKind::Mod => &MOD_LOADERS,
        ResourceKind::ResourcePack => &["vanilla"],
        // Shader runtimes are a separate installation; this selects a useful
        // game profile while the UI explains that Iris may still be needed.
        ResourceKind::Shader => &["fabric"],
    };
    let matrix: Vec<_> = loaders
        .iter()
        .filter_map(|loader| {
            let games = ordered_games(
                versions.iter().filter(|version| {
                    kind != ResourceKind::Mod || version.loaders.iter().any(|value| value == loader)
                }),
                manifest,
            );
            (!games.is_empty()).then(|| LoaderMatrix {
                loader: (*loader).into(),
                game_versions: games,
            })
        })
        .collect();
    let preferred = matrix.first()?;
    let release_games = ordered_games(
        versions.iter().filter(|version| {
            version.version_type == "release"
                && (kind != ResourceKind::Mod || version.loaders.contains(&preferred.loader))
        }),
        manifest,
    );
    let game_version = release_games
        .first()
        .unwrap_or(&preferred.game_versions[0])
        .clone();
    Some(NewInstanceSuggestion {
        loader: preferred.loader.clone(),
        game_version,
        name: title.trim().chars().take(80).collect(),
        matrix,
    })
}

pub(crate) fn validate_request<'a>(
    versions: &'a [VersionLite],
    kind: ResourceKind,
    loader: &str,
    game: &str,
) -> AppResult<&'a VersionLite> {
    let allowed_loader =
        MOD_LOADERS.contains(&loader) || (kind != ResourceKind::Mod && loader == "vanilla");
    allowed_loader
        .then(|| select_version(versions, kind, Some(loader), game))
        .flatten()
        .ok_or_else(|| {
            AppError::new("resource.noCompatibleVersion")
                .with_param("gameVersion", game)
                .with_param("loader", loader)
        })
}

fn select_version<'a>(
    versions: &'a [VersionLite],
    kind: ResourceKind,
    loader: Option<&str>,
    game: &str,
) -> Option<&'a VersionLite> {
    versions
        .iter()
        .filter(|version| {
            version.game_versions.iter().any(|value| value == game)
                && (kind != ResourceKind::Mod
                    || loader
                        .is_some_and(|loader| version.loaders.iter().any(|value| value == loader)))
        })
        .max_by(|left, right| {
            (left.version_type == "release")
                .cmp(&(right.version_type == "release"))
                .then_with(|| left.date_published.cmp(&right.date_published))
        })
}

fn ordered_games<'a>(
    versions: impl Iterator<Item = &'a VersionLite>,
    manifest: &[(String, String)],
) -> Vec<String> {
    let supported: HashSet<_> = versions
        .flat_map(|version| version.game_versions.iter().map(String::as_str))
        .collect();
    // Without an authoritative Mojang order there is no default to suggest.
    // Existing target compatibility is independent of this creation matrix.
    let mut seen = HashSet::new();
    manifest
        .iter()
        .filter(|(id, kind)| {
            kind == "release" && supported.contains(id.as_str()) && seen.insert(id.as_str())
        })
        .map(|(id, _)| id.clone())
        .collect()
}

/// A test's stand-in for the Minecraft and loader install (never in a release build).
pub(crate) fn prepared_version() -> Option<String> {
    #[cfg(test)]
    return crate::modrinth_api::test_endpoints().and_then(|endpoints| endpoints.prepared_version).inspect(|_| {
        if let Some(write) = PREPARED_INSTALL.with(|hook| hook.borrow_mut().take()) {
            write();
        }
    });
    #[cfg(not(test))]
    None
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
    for instance in crate::instance_profiles::active_folder_instances(&data) {
        let instance_root = crate::manifests::metadata_root(&data, Some(&instance)).ok();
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
    let root = crate::storage::configured_game_root(Path::new(&data.config.game_directory)).ok();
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
    for version in crate::installed_versions::scan_versions(&data.config) {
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

/// A project title often holds a colon or is already an instance here; the
/// name suggested from it can be used as it is.
pub(crate) fn with_free_folder_name(
    state: &LauncherState,
    mut plan: crate::resource_targets::ResourceTargetPlan,
) -> crate::resource_targets::ResourceTargetPlan {
    let root = state.snapshot()
        .and_then(|data| crate::storage::configured_game_root(Path::new(&data.config.game_directory)));
    if let (Some(suggestion), Ok(root)) = (&mut plan.suggestion, root) {
        suggestion.name = crate::instance_profiles::unique_version_folder_name_unless(&root, &suggestion.name, "instance", |name| {
            // Only a reservation can be resolved by trying another name.
            // Creation still checks availability and reports any I/O error.
            crate::instance_guards::require_version_available(state, &root, name).is_err_and(|error| {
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

pub(crate) fn after_create_error(error: AppError, instance: Option<&Instance>) -> AppError {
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

pub(crate) fn resource_create_folder(state: &LauncherState, name: &str, game_version: &str) -> AppResult<String> {
    let name = crate::storage::validate_version_folder_name(name)?;
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    if name.eq_ignore_ascii_case(game_version) || crate::instance_profiles::folder_name_taken(&root, &name) {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_TAKEN.into());
    }
    crate::instance_profiles::require_non_official_folder_name(state, &config, &name)?;
    crate::instance_guards::require_version_available(state, &root, &name)?;
    Ok(name)
}

#[cfg(test)]
thread_local! {
    /// What the stand-in install writes to the game folder, as the real
    /// install would (for example a loader folder it creates).
    pub(crate) static PREPARED_INSTALL: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A version folder's name and ID can both be reused. Match the pinned task,
/// the registration that was actually saved, and the launcher-written profile.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResourceCreation {
    pub(crate) task_id: String,
    instance_id: String,
    identity: String,
}

impl ResourceCreation {
    fn new(data: &Persisted, task: &str, request: &ResourceRequest, instance: &Instance) -> Self {
        let profile = Path::new(&instance.game_directory).join(format!("{}.json", instance.version_id));
        let owned = data.owned_profiles.get(&crate::loader_switch::owned_profile_key(&profile));
        let identity = serde_json::json!([
            task, request, instance.id, instance.created_at, instance.version_id,
            instance.game_folder, instance.game_directory, owned,
        ]);
        Self {
            task_id: task.into(),
            instance_id: instance.id.clone(),
            identity: crate::storage::sha256_bytes(identity.to_string().as_bytes()),
        }
    }

    pub(crate) fn recover(
        &self, data: &Persisted, folder: &str, request: ResourceRequest,
    ) -> Option<ResourceRequest> {
        let ReservedTarget::Create { name, .. } = &request.target else { return None };
        let mut matches = data.instances.iter().filter(|item| item.id == self.instance_id);
        let instance = matches.next()?;
        if matches.next().is_some() || !instance.is_version_folder() || !instance.isolated
            || instance.hidden || instance.folder_missing_since.is_some() || instance.version_id != name.trim()
            || Self::new(data, &self.task_id, &request, instance).identity != self.identity
            || !data.config.game_folder_roots().contains(&instance.game_folder)
        {
            return None;
        }
        // Resolve from the configured folder only. The journal's path is a
        // comparison guard and can never select a directory to read or write.
        let root = crate::storage::configured_game_root(Path::new(&instance.game_folder)).ok()?;
        if root != Path::new(folder) {
            return None;
        }
        let directory = crate::storage::safe_join(&root, &format!("versions/{}", instance.version_id)).ok()?;
        if directory != Path::new(&instance.game_directory) {
            return None;
        }
        let profile = crate::storage::safe_join(&directory, &format!("{}.json", instance.version_id)).ok()?;
        let bytes = crate::storage::read_local_profile(&profile, &instance.version_id).ok()?;
        crate::instance_records::profile_hash_matches(&data.owned_profiles, &profile, &bytes)
            .then(|| into_instance(request, instance))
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
    let retry = state.control.retry_of(task);
    let instance = crate::instance_creation::create_instance_from_version_with_registration(
        state,
        Some(name),
        version_id,
        derived_from,
        |data, instance| {
            if let Some(crate::downloads::RetryRequest::Resource { request }) = &retry {
                data.pending_resource_creation = Some(ResourceCreation::new(data, task, request, instance));
            }
        },
    )?;
    crate::test_points::at(&state.data_dir, "resource-registered");
    if let Some(crate::downloads::RetryRequest::Resource { request }) = retry {
        let request = into_instance(request, &instance);
        crate::resource_catalog::bind_install_target(state, task, &request, true)
            .map_err(|error| after_create_error(error, Some(&instance)))?;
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

/// A Create request as an install into the instance it made (other requests unchanged).
pub(crate) fn into_instance(request: ResourceRequest, instance: &Instance) -> ResourceRequest {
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

#[cfg(test)]
mod tests;
