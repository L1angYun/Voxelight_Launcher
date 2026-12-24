//! Searching Modrinth.

use crate::{
    errors::AppResult,
    modrinth_api::{api_json, client},
    resource_catalog::{SearchQuery, invalid_request, modrinth_sort, next_search_offset, search_limit, search_offset},
    state::LauncherState,
};
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

pub(crate) const MOD_LOADER_CATEGORIES: [&str; 4] = ["fabric", "forge", "neoforge", "quilt"];

/// Modrinth facets for a search. Discover asks for `any_loader`: a mod search
/// without one of the four installable loaders still keeps to projects for one
/// of them. The assistant's search keeps its own unfiltered facets.
pub(crate) fn modrinth_search_facets(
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

pub(crate) fn extract_modrinth_loaders(categories: &[String]) -> Vec<String> {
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

pub(crate) fn string_list(value: &Value) -> Vec<String> {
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
