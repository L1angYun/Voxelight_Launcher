//! Searching CurseForge.

use crate::{
    curseforge_api::{CfFile, FileIndex, Project, Response, api, api_client, class_id, client_file, loader_code, loader_name, service_key},
    errors::{AppResult, DiscoverSource, discover_failure},
    state::LauncherState, storage::validate_id,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use tauri::State;

#[derive(Serialize)]
pub struct SearchProject {
    pub project_id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub icon_url: Option<String>,
    pub downloads: f64,
    pub author: String,
    pub project_type: String,
    pub versions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loaders: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub loaders_by_version: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub indexed_loaders_by_version: BTreeMap<String, BTreeSet<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_url: Option<String>,
}
/// One Discover page. `next_offset` counts the projects CurseForge returned,
/// including any the launcher left out, so paging stays aligned with its index.
#[derive(Serialize)]
pub struct SearchResult {
    pub hits: Vec<SearchProject>,
    #[serde(rename = "totalHits", skip_serializing_if = "Option::is_none")]
    pub total_hits: Option<u64>,
    #[serde(rename = "nextOffset")]
    pub next_offset: u32,
}

pub(crate) fn extract_cf_search_loaders(indexes: &[FileIndex], files: &[CfFile]) -> Vec<String> {
    let mut loaders = Vec::new();
    let mut push_unique = |value: &str| {
        if !loaders.iter().any(|seen| seen == value) {
            loaders.push(value.to_owned());
        }
    };
    for index in indexes {
        if let Some(name) = index.mod_loader.and_then(loader_name) {
            push_unique(name);
        }
    }
    for file in files {
        for tag in &file.game_versions {
            match tag.to_ascii_lowercase().as_str() {
                "forge" => push_unique("forge"),
                "fabric" => push_unique("fabric"),
                "quilt" => push_unique("quilt"),
                "neoforge" => push_unique("neoforge"),
                _ => {}
            }
        }
    }
    loaders.sort();
    loaders
}

/// Keep each loader with the game versions of the file that declared it.
/// Independent project-wide lists cannot establish that a pair exists.
fn loaders_by_version(files: &[CfFile]) -> BTreeMap<String, BTreeSet<String>> {
    let mut pairs = BTreeMap::<String, BTreeSet<String>>::new();
    for file in files {
        let loaders = extract_cf_search_loaders(&[], std::slice::from_ref(file));
        if loaders.is_empty() {
            continue;
        }
        // Files mix game versions with loader, side and other category tags.
        for game in &file.game_versions {
            if game.starts_with(|c: char| c.is_ascii_digit()) {
                pairs.entry(game.clone()).or_default().extend(loaders.iter().cloned());
            }
        }
    }
    pairs
}

/// Validates a Discover search and builds its `mods/search` parameters, with
/// the class the hits must belong to. Building it sends nothing.
pub(crate) fn curseforge_search_query(
    query: String,
    resource_type: &str,
    game_version: Option<String>,
    loader: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<&str>,
) -> Result<(u64, crate::resource_catalog::SearchQuery), String> {
    use crate::resource_catalog::invalid_request;
    if query.len() > 500 || query.chars().any(char::is_control) {
        return Err(invalid_request("搜索内容过长或包含无效字符"));
    }
    let class = class_id(resource_type).map_err(invalid_request)?;
    let limit = crate::resource_catalog::search_limit(limit)?;
    let offset = crate::resource_catalog::search_offset(offset, limit)?;
    let (sort_field, sort_order) = crate::resource_catalog::curseforge_sort(sort)?;
    let mut params = vec![
        ("gameId".into(), "432".into()),
        ("classId".into(), class.to_string()),
        ("searchFilter".into(), query),
        ("pageSize".into(), limit.to_string()),
        ("index".into(), offset.to_string()),
        ("sortField".into(), sort_field.to_string()),
        ("sortOrder".into(), sort_order.into()),
    ];
    let game_version = game_version.filter(|v| !v.is_empty());
    if let Some(loader) = loader.filter(|v| resource_type == "mod" && !v.is_empty()) {
        let code = loader_code(&loader).map_err(invalid_request)?;
        if code != 0 {
            if game_version.is_none() {
                return Err(invalid_request("CurseForge loader filters require a game version"));
            }
            params.push(("modLoaderType".into(), code.to_string()));
        }
    }
    if let Some(game) = game_version {
        validate_id(&game).map_err(invalid_request)?;
        params.push(("gameVersion".into(), game));
    }
    Ok((
        class,
        crate::resource_catalog::SearchQuery {
            params,
            offset,
            limit,
        },
    ))
}

pub(crate) async fn search_curseforge_inner(
    state: &LauncherState,
    query: String,
    resource_type: String,
    game_version: Option<String>,
    loader: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<String>,
) -> Result<SearchResult, String> {
    let (class, request) = curseforge_search_query(
        query,
        &resource_type,
        game_version,
        loader,
        offset,
        limit,
        sort.as_deref(),
    )?;
    let key = service_key(state)?;
    let client = api_client(state)?;
    let result: Response<Vec<Project>> = api(&client, &key, "mods/search", &request.params).await?;
    let total_hits = result.pagination.map(|page| page.total_count);
    let next_offset =
        crate::resource_catalog::next_search_offset(request.offset, request.limit, result.data.len());
    let hits = result
        .data
        .into_iter()
        .filter(|p| p.game_id == 432 && p.class_id == Some(class))
        .map(|mut project| {
            project.latest_files.retain(client_file);
            let loaders = extract_cf_search_loaders(&[], &project.latest_files);
            let loaders_by_version = if resource_type == "mod" {
                loaders_by_version(&project.latest_files)
            } else {
                BTreeMap::new()
            };
            // Indexes omit availability and server-pack flags. Retain those
            // hints separately so they neither prove nor rule out a match.
            let mut indexed_loaders_by_version = BTreeMap::<String, BTreeSet<String>>::new();
            if resource_type == "mod" {
                for index in &project.latest_files_indexes {
                    let Some(loader) = index.mod_loader.and_then(loader_name) else { continue };
                    let version = &index.game_version;
                    if !loaders_by_version.get(version).is_some_and(|known| known.contains(loader)) {
                        indexed_loaders_by_version.entry(version.clone()).or_default().insert(loader.into());
                    }
                }
            }
            let mut versions: Vec<String> = project
                .latest_files_indexes
                .into_iter()
                .map(|v| v.game_version)
                .chain(
                    project
                        .latest_files
                        .into_iter()
                        .flat_map(|v| v.game_versions),
                )
                .collect();
            versions.sort();
            versions.dedup();
            let external_url = project.links.website_url.filter(|value| {
                reqwest::Url::parse(value).is_ok_and(|url| {
                    url.scheme() == "https"
                        && ["www.curseforge.com", "curseforge.com"]
                            .contains(&url.host_str().unwrap_or(""))
                        && url.username().is_empty()
                        && url.password().is_none()
                })
            });
            SearchProject {
                project_id: project.id.to_string(),
                slug: project.slug,
                title: project.name,
                description: project.summary,
                icon_url: project.logo.map(|logo| logo.url),
                downloads: project.download_count,
                author: project
                    .authors
                    .into_iter()
                    .map(|a| a.name)
                    .collect::<Vec<_>>()
                    .join(", "),
                project_type: resource_type.clone(),
                versions,
                loaders,
                loaders_by_version,
                indexed_loaders_by_version,
                external_url,
            }
        })
        .collect();
    Ok(SearchResult {
        hits,
        total_hits,
        next_offset,
    })
}

/// What the Discover command runs: the page, or a failure with a Discover code.
pub(crate) async fn search_curseforge_for_discover(
    state: &LauncherState,
    query: String,
    resource_type: String,
    game_version: Option<String>,
    loader: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<String>,
) -> AppResult<SearchResult> {
    search_curseforge_inner(
        state,
        query,
        resource_type,
        game_version,
        loader,
        offset,
        limit,
        sort,
    )
    .await
    .map_err(|error| discover_failure(DiscoverSource::CurseForge, error))
}

#[tauri::command]
pub async fn search_curseforge(
    state: State<'_, Arc<LauncherState>>,
    query: String,
    resource_type: String,
    game_version: Option<String>,
    loader: Option<String>,
    offset: Option<u32>,
    limit: Option<u32>,
    sort: Option<String>,
) -> AppResult<SearchResult> {
    search_curseforge_for_discover(
        &state,
        query,
        resource_type,
        game_version,
        loader,
        offset,
        limit,
        sort,
    )
    .await
}
