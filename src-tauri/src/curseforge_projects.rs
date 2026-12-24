//! The page of one CurseForge project and its files.

use crate::{
    curseforge_api::{CfFile, Project, Response, api, api_client, client_file, file_dependencies, files_page_with_total, service_key},
    errors::{AppResult, DiscoverSource, discover_error, expected},
    models::{ResourceProject, ResourceProjectDetails, ResourceVersion},
    resource_request::{ResourceKind, project_id},
    state::LauncherState,
};
use std::sync::Arc;
use tauri::State;

pub(crate) fn curseforge_version(file: &CfFile, minecraft: &str) -> ResourceVersion {
    let compatible =
        !minecraft.is_empty() && file.game_versions.iter().any(|game| game == minecraft);
    let loaders = file
        .game_versions
        .iter()
        .filter_map(|tag| match tag.to_ascii_lowercase().as_str() {
            "fabric" => Some("fabric".into()),
            "quilt" => Some("quilt".into()),
            "forge" => Some("forge".into()),
            "neoforge" => Some("neoforge".into()),
            _ => None,
        })
        .collect();
    ResourceVersion {
        id: file.id.to_string(),
        name: file.file_name.clone(),
        version_number: file.file_name.clone(),
        date_published: file.file_date.clone(),
        game_versions: file.game_versions.clone(),
        loaders,
        compatible,
    }
}

/// A mod version also has to declare the target instance's loader.
pub(crate) fn apply_loader_compatibility(
    versions: &mut [ResourceVersion],
    target: Option<&crate::resource_catalog::ResourceContext>,
    resource_type: &str,
) {
    if resource_type == "mod" {
        for version in versions {
            version.compatible &= target
                .and_then(|target| target.mod_loader())
                .is_some_and(|loader| version.loaders.iter().any(|tag| tag == loader));
        }
    }
}

pub(crate) fn curseforge_details(
    project: Project,
    files: Vec<CfFile>,
    resource_type: &str,
    minecraft: &str,
) -> ResourceProjectDetails {
    let mut dependencies = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let versions = files
        .into_iter()
        .filter(|file| client_file(file))
        .take(crate::resource_catalog::PROJECT_VERSION_PAGE)
        .map(|file| {
            dependencies.extend(file_dependencies(&file).filter(|dep| {
                seen.insert((dep.project_id.clone(), dep.kind.clone()))
            }));
            curseforge_version(&file, minecraft)
        })
        .collect();
    ResourceProjectDetails {
        project: ResourceProject {
            project_id: project.id.to_string(),
            slug: project.slug,
            title: project.name,
            description: project.summary,
            icon_url: project.logo.map(|logo| logo.url),
            downloads: project.download_count as u64,
            author: project
                .authors
                .into_iter()
                .map(|author| author.name)
                .collect::<Vec<_>>()
                .join(", "),
            project_type: resource_type.into(),
            versions: project
                .latest_files_indexes
                .into_iter()
                .map(|index| index.game_version)
                .chain(
                    project
                        .latest_files
                        .into_iter()
                        .flat_map(|file| file.game_versions),
                )
                .collect(),
            external_url: project.links.website_url,
        },
        versions,
        dependencies,
    }
}

pub(crate) struct CurseforgeSource {
    id: u64,
    pub(crate) target: Option<crate::resource_catalog::ResourceContext>,
    key: String,
    client: reqwest::Client,
    /// The game version and loader used to filter the files endpoint.
    pub(crate) game: String,
    pub(crate) loader: Option<String>,
}

pub(crate) async fn curseforge_source(
    state: &LauncherState,
    project: &str,
    version_id: Option<&str>,
    instance_id: Option<&str>,
    resource_type: &str,
) -> AppResult<CurseforgeSource> {
    let kind = if resource_type == "modpack" {
        ResourceKind::Mod
    } else {
        ResourceKind::parse(resource_type)
            .map_err(|error| expected(crate::resource_catalog::invalid_request(error)))?
    };
    let id = project_id(project).map_err(|error| expected(crate::resource_catalog::invalid_request(error)))?;
    let target = version_id
        .filter(|version| !version.is_empty())
        .and_then(|version| crate::resource_catalog::resource_context(state, version, instance_id).ok());
    let key = service_key(state).map_err(expected)?;
    let client = api_client(state).map_err(expected)?;
    let filter = target.as_ref().filter(|target| {
        resource_type != "modpack" && (kind != ResourceKind::Mod || target.loader.is_some())
    });
    let game = filter
        .map(|target| target.game_version.clone())
        .unwrap_or_default();
    let loader = filter
        .and_then(|target| target.mod_loader())
        .filter(|_| kind == ResourceKind::Mod)
        .map(str::to_owned);
    Ok(CurseforgeSource {
        id,
        target,
        key,
        client,
        game,
        loader,
    })
}

pub(crate) async fn curseforge_details_for_state(
    state: &LauncherState,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
) -> AppResult<crate::resource_catalog::ProjectDetailsPage> {
    let refused = |error| discover_error(DiscoverSource::CurseForge, error);
    let source = curseforge_source(
        state,
        &project_id,
        version_id.as_deref(),
        instance_id.as_deref(),
        &resource_type,
    )
    .await
    .map_err(refused)?;
    let project: Response<Project> = api(
        &source.client,
        &source.key,
        &format!("mods/{}", source.id),
        &[],
    )
    .await
    .map_err(|error| refused(expected(error)))?;
    let (files, raw_total) = files_page_with_total(
        &source.client,
        &source.key,
        source.id,
        &source.game,
        source.loader.as_deref(),
        0,
        50,
    )
    .await
    .map_err(|error| refused(expected(error)))?;
    let available = files.iter().filter(|file| client_file(file)).count();
    let has_more_versions = available > crate::resource_catalog::PROJECT_VERSION_PAGE
        || (files.len() == 50 && raw_total.is_none_or(|total| total > 50));
    let minecraft = source
        .target
        .as_ref()
        .map(|target| target.game_version.as_str())
        .unwrap_or("");
    let mut details = curseforge_details(project.data, files, &resource_type, minecraft);
    apply_loader_compatibility(&mut details.versions, source.target.as_ref(), &resource_type);
    Ok(crate::resource_catalog::ProjectDetailsPage {
        details,
        has_more_versions,
    })
}

pub(crate) fn version_scan_exhausted(
    fetched: usize,
    raw_index: u64,
    raw_total: Option<u64>,
    needed: usize,
    mapped: usize,
) -> bool {
    mapped > needed
        || fetched < 50
        || raw_total.is_some_and(|total| raw_index >= total)
        || raw_index >= 500
}

pub(crate) async fn curseforge_versions_page(
    state: &LauncherState,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
    offset: Option<u32>,
) -> AppResult<crate::resource_catalog::ResourceVersionPage> {
    let refused = |error| discover_error(DiscoverSource::CurseForge, error);
    let offset = crate::resource_catalog::version_offset(offset).map_err(refused)?;
    let source = curseforge_source(
        state,
        &project_id,
        version_id.as_deref(),
        instance_id.as_deref(),
        &resource_type,
    )
    .await
    .map_err(refused)?;
    let needed = offset + crate::resource_catalog::PROJECT_VERSION_PAGE;
    let mut mapped: Vec<ResourceVersion> = Vec::new();
    let mut raw_index = 0_u64;
    let mut raw_total = None;
    loop {
        let (files, total) = files_page_with_total(
            &source.client,
            &source.key,
            source.id,
            &source.game,
            source.loader.as_deref(),
            raw_index as usize,
            50,
        )
        .await
        .map_err(|error| refused(expected(error)))?;
        if total.is_some() {
            raw_total = total;
        }
        let fetched = files.len();
        let minecraft = source
            .target
            .as_ref()
            .map(|target| target.game_version.as_str())
            .unwrap_or("");
        mapped.extend(
            files
                .into_iter()
                .filter(|file| client_file(file))
                .map(|file| curseforge_version(&file, minecraft)),
        );
        raw_index += fetched as u64;
        if version_scan_exhausted(fetched, raw_index, raw_total, needed, mapped.len()) {
            break;
        }
    }
    let total = mapped.len();
    let mut versions: Vec<ResourceVersion> = mapped
        .into_iter()
        .skip(offset)
        .take(crate::resource_catalog::PROJECT_VERSION_PAGE)
        .collect();
    apply_loader_compatibility(&mut versions, source.target.as_ref(), &resource_type);
    let next = offset + versions.len();
    Ok(crate::resource_catalog::ResourceVersionPage {
        has_more: next < total && next <= crate::resource_catalog::MAX_PROJECT_VERSION_OFFSET,
        versions,
    })
}

#[tauri::command]
pub async fn get_curseforge_project_details(
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
) -> AppResult<crate::resource_catalog::ProjectDetailsPage> {
    curseforge_details_for_state(&state, project_id, version_id, instance_id, resource_type).await
}

#[tauri::command]
pub async fn get_curseforge_project_versions(
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
    offset: Option<u32>,
) -> AppResult<crate::resource_catalog::ResourceVersionPage> {
    curseforge_versions_page(
        &state,
        project_id,
        version_id,
        instance_id,
        resource_type,
        offset,
    )
    .await
}
