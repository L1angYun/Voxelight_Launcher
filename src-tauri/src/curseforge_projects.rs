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

const SUPPORT_FILE_LIMIT: u32 = crate::resource_catalog::SEARCH_INDEX_LIMIT as u32;

fn support_page_size(offset: u32) -> u32 {
    SUPPORT_FILE_LIMIT.saturating_sub(offset).min(50)
}

/// CurseForge mixes Minecraft IDs, loader names and unrelated category tags in one list.
fn support_tags(file: CfFile) -> (Vec<String>, Vec<String>) {
    static GAME_ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)^(?:[0-9]+\.(?:[0-9]|rv-)|[0-9]{2}w[0-9]{2}|[abc][0-9]\.|",
            r"(?:rd|inf)-[0-9]|(?:alpha|beta|classic|combat test) [0-9]|3d shareware v[0-9])",
        ))
        .expect("Minecraft version ID prefixes")
    });
    let mut games = Vec::new();
    let mut loaders = Vec::new();
    for tag in file.game_versions {
        if GAME_ID.is_match(tag.trim()) {
            games.push(tag);
        } else if matches!(
            tag.trim().to_ascii_lowercase().as_str(),
            "forge" | "fabric" | "quilt" | "neoforge" | "liteloader" | "rift"
        ) {
            loaders.push(tag);
        }
    }
    (games, loaders)
}

fn support_page(
    mut files: Vec<CfFile>,
    offset: u32,
    total: Option<u64>,
) -> crate::resource_support::ModSupportPage {
    // Advance by raw files even when a whole page has no usable client versions.
    let size = support_page_size(offset);
    files.truncate(size as usize);
    let end = crate::resource_catalog::next_search_offset(offset, size, files.len());
    let more = total.map_or(files.len() == size as usize, |count| u64::from(end) < count);
    let next_offset = (more && end > offset && end < SUPPORT_FILE_LIMIT).then_some(end);
    let limited = total.is_some_and(|count| count > u64::from(SUPPORT_FILE_LIMIT))
        || (more && next_offset.is_none());
    crate::resource_support::ModSupportPage {
        versions: crate::resource_support::support_rows(
            files.into_iter().filter(client_file).map(support_tags),
        ),
        next_offset,
        limited,
    }
}

/// Discover selects Minecraft mods by classId. The files endpoint verifies the project
/// ID on every page, and client_file checks availability, game and server-pack status.
pub(crate) async fn curseforge_mod_support(
    state: &LauncherState,
    project_id: &str,
    offset: u32,
) -> AppResult<crate::resource_support::ModSupportPage> {
    let refused = |error| discover_error(DiscoverSource::CurseForge, error);
    let source = curseforge_source(state, project_id, None, None, "mod")
        .await
        .map_err(refused)?;
    let size = support_page_size(offset);
    if size == 0 {
        return Ok(support_page(Vec::new(), offset, None));
    }
    let (files, total) = files_page_with_total(
        &source.client,
        &source.key,
        source.id,
        "",
        None,
        offset as usize,
        size,
    )
    .await
    .map_err(|error| refused(expected(error)))?;
    Ok(support_page(files, offset, total))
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

#[cfg(test)]
mod support_tests {
    use super::*;

    fn file(tags: &[&str]) -> CfFile {
        serde_json::from_value(serde_json::json!({
            "id": 21, "modId": 42, "gameId": 432, "isAvailable": true,
            "fileName": "test.jar", "fileLength": 1, "hashes": [], "gameVersions": tags
        }))
        .unwrap()
    }

    #[test]
    fn raw_file_offsets_survive_an_empty_mapped_page_and_the_details_scan_limit() {
        let mut server = file(&["1.21.1", "Fabric"]);
        server.is_server_pack = true;
        let empty = support_page(vec![server; 50], 500, Some(551));
        assert!(empty.versions.is_empty());
        assert_eq!(empty.next_offset, Some(550));
        assert!(!empty.limited);

        let old = support_page(vec![file(&["1.7.10", "Forge"])], 550, Some(551));
        assert_eq!(old.versions[0].game_version, "1.7.10");
        assert_eq!(old.versions[0].loaders, ["forge"]);
        assert_eq!(old.next_offset, None);
        assert!(!old.limited);
    }

    #[test]
    fn mixed_tags_keep_releases_snapshots_and_legacy_versions_without_guessing_loaders() {
        let page = support_page(
            vec![
                file(&[
                    "1.21.1", "24w14a", "1.21-pre1", "26.1-snapshot-1", "b1.7.3",
                    "Java 17", "Java 21", "Client", "Server", "Adventure", "Fabric API",
                    "16x", "64x64", "OptiFine", "Iris", "Quilt",
                ]),
                file(&["1.12.2", "Java 8"]),
            ],
            0,
            None,
        );
        let versions: Vec<_> = page.versions.iter().map(|row| row.game_version.as_str()).collect();
        assert_eq!(
            versions,
            ["1.21.1", "24w14a", "1.21-pre1", "26.1-snapshot-1", "b1.7.3", "1.12.2"]
        );
        assert!(page.versions[..5].iter().all(|row| row.loaders == ["quilt"]));
        assert!(page.versions[5].loaders.is_empty());
        assert_eq!(page.next_offset, None);
    }

    #[test]
    fn only_available_minecraft_client_files_contribute_their_own_loader_pairs() {
        let mut unavailable = file(&["1.20.1", "Forge"]);
        unavailable.is_available = false;
        let mut other_game = file(&["1.21.1", "Fabric"]);
        other_game.game_id = 7;
        let mut server = file(&["1.21.1", "Quilt"]);
        server.is_server_pack = true;
        let page = support_page(
            vec![
                unavailable,
                other_game,
                server,
                file(&["1.20.1", "Fabric"]),
                file(&["1.21.1", "NeoForge"]),
                file(&["1.21.1", "FORGE"]),
            ],
            0,
            Some(6),
        );
        assert_eq!(page.versions.len(), 2);
        assert_eq!(page.versions[0].loaders, ["fabric"]);
        assert_eq!(page.versions[1].loaders, ["neoforge", "forge"]);
    }

    #[test]
    fn pagination_uses_received_files_even_for_a_short_page_or_duplicate_versions() {
        let mut files = vec![file(&["1.21", "Fabric"]); 30];
        files.push(file(&["1.16.5", "Forge"]));
        let first = support_page(files, 0, Some(70));
        assert_eq!(first.versions.len(), 2);
        assert_eq!(first.versions[1].game_version, "1.16.5");
        assert_eq!(first.next_offset, Some(31));
        assert!(!first.limited);

        assert_eq!(support_page_size(9_990), 10);
        for offset in [10_000, u32::MAX] {
            assert_eq!(support_page_size(offset), 0);
            let capped = support_page(Vec::new(), offset, None);
            assert!(capped.versions.is_empty());
            assert_eq!(capped.next_offset, None);
            assert!(capped.limited);
        }
    }

    #[test]
    fn distinguish_exhaustion_from_truncated_or_missing_pagination() {
        let full = vec![file(&["1.21"]); 50];
        assert_eq!(support_page(full.clone(), 0, None).next_offset, Some(50));
        assert_eq!(support_page(full.clone(), 0, Some(50)).next_offset, None);
        assert!(!support_page(full.clone(), 9_950, Some(10_000)).limited);
        for total in [None, Some(10_001)] {
            let capped = support_page(full.clone(), 9_950, total);
            assert_eq!(capped.next_offset, None);
            assert!(capped.limited);
        }
        let stalled = support_page(Vec::new(), 50, Some(60));
        assert_eq!(stalled.next_offset, None);
        assert!(stalled.limited);
    }
}
