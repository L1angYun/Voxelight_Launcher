//! Resource target planning over metadata collected by the command layer.

use crate::errors::{AppError, AppResult};
use crate::models::ResourceDependency;
use crate::resources::ResourceKind;
use serde::Serialize;
use std::collections::HashSet;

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

#[cfg(test)]
mod tests;
