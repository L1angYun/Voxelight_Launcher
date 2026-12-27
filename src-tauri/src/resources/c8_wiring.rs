use crate::{
    errors::resources::{DISCOVER_REQUEST_INVALID, SEARCH_PAGE_LIMIT},
    models::{Persisted, ResourceVersion},
    modrinth_api::{TEST_ENDPOINTS, TestEndpoints},
    parts::range_server::{RangeServer, Scripted},
    resource_catalog::{PROJECT_VERSION_PAGE, SEARCH_PAGE_SIZE, SearchQuery, next_search_offset},
    resource_projects::{modrinth_details_for_state, modrinth_versions_page},
    resource_search::{modrinth_search_query, search_modrinth_for_discover, search_modrinth_for_state},
    resources::*,
};
use std::{fs, path::Path};

fn json(value: serde_json::Value) -> Scripted {
    Scripted::ok(value.to_string().as_bytes(), "\"j\"")
}

fn c8_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct Endpoints;

impl Endpoints {
    fn set(state: &LauncherState, api: &RangeServer, cdn: &RangeServer) -> Self {
        state.update(|persisted| {
            persisted.config.proxy_mode = "none".into();
            Ok(())
        }).unwrap();
        TEST_ENDPOINTS.with(|endpoints| {
            *endpoints.borrow_mut() = Some(TestEndpoints {
                modrinth_api: format!("http://{}", api.address),
                curseforge_api: format!("http://{}", api.address),
                cdn: cdn.address.parse().unwrap(),
                prepared_version: None,
            })
        });
        Endpoints
    }
}

impl Drop for Endpoints {
    fn drop(&mut self) {
        TEST_ENDPOINTS.with(|endpoints| *endpoints.borrow_mut() = None);
    }
}

fn modrinth_project() -> Scripted {
    json(serde_json::json!({"id": "fixture-project", "title": "Fixture", "project_type": "mod"}))
}

fn save_curseforge_key(state: &LauncherState) -> String {
    let key = ["$", "2a", "$", "10", "$"].join("") + &"a".repeat(53);
    crate::secrets::save_service_secret(&state.data_dir, "curseforge-api-key", &key).unwrap();
    key
}

#[test]
fn c8_curseforge_installs_and_updates_go_through_the_journaled_replace() {
    let resources = crate::storage::executable_source(include_str!("../resource_updates.rs"));
    let curseforge = crate::storage::executable_source(concat!(
        include_str!("../curseforge.rs"),
        include_str!("../curseforge_updates.rs"),
    ));
    let body = |source: &str, marker: &str| -> String {
        source.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("
}").unwrap().0.to_owned()
    };
    // The update check runs CurseForge after Modrinth, skipping what Modrinth identified.
    let check = body(&resources, "pub(crate) async fn check_resource_updates_for_state(");
    let modrinth = check.find("resource_transactions::updates(").unwrap();
    let curse = check.find("crate::curseforge_updates::curseforge_updates(").unwrap();
    assert!(modrinth < curse && check[curse..].contains("&identified,"));
    assert!(check.contains("curseforge_part("), "a CurseForge failure keeps the Modrinth rows");
    // A cancel is checked after CurseForge answered, before its failure becomes a notice.
    let guard = check.find("state.control.checkpoint().await.map_err(expected)?").unwrap();
    assert!(curse < guard && guard < check.find("curseforge_part(curseforge)").unwrap());
    // Installing into an instance resolves required dependencies through
    // the shared planner and commits every file in one journaled replace.
    let install = body(&curseforge, "pub(crate) async fn install_curseforge(");
    assert!(install.contains("prepare_install("));
    assert!(install.contains("install_prepared("));
    assert!(!install.contains("download(state"), "no direct write into the live folder");
    let prepare = body(&curseforge, "async fn prepare_install(");
    assert!(prepare.contains("resource_transactions::resolve_dependency_plan("));
    let commit = body(&curseforge, "async fn install_prepared(");
    let commit_compact: String = commit.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(commit_compact.contains("resource_transactions::install_entries(state,directory,name,InstallSource::Curseforge,root_destination,projects,entries,kind,Some(progress),reuse,fetch,)"));
    let update = body(&curseforge, "pub(crate) async fn update_one(");
    assert!(update.find("identify(&client, &key, &locals)").unwrap() < update.find("get_pinned_file(").unwrap());
    assert!(update.contains("let mut install = replace_with_file(state, directory, kind, &project, &file, local, enabled).await?;"));
    assert!(update.contains("install.kept_files = kept;"));
    assert!(update.trim_end().ends_with("Ok(install)"));
    let replace = body(&curseforge, "async fn replace_with_file(");
    assert!(replace.find("require_no_pending(directory)").unwrap() < replace.find("stage_commit_checked(").unwrap());
    assert!(replace.contains("download(state, project, file, &next, kind, duplicates, reuse, None)"), "writes only into the staged copy");
    assert!(replace.contains("if enabled { Duplicates::SetAside(&aside) } else { Duplicates::Keep }"), "a disabled update leaves enabled copies alone");
}

/// Every CurseForge request made inside a task is raced against its cancel
/// (requests outside a task, such as searches, must not be).
#[test]
fn c8_every_curseforge_request_in_a_task_can_be_cancelled() {
    let curseforge = crate::storage::executable_source(concat!(
        include_str!("../curseforge.rs"),
        include_str!("../curseforge_projects.rs"),
        include_str!("../curseforge_updates.rs"),
        include_str!("../curseforge_api.rs"),
        include_str!("../curseforge_search.rs"),
    ));
    let body = |marker: &str| -> String {
        let text = curseforge.split_once(marker).unwrap_or_else(|| panic!("{marker}")).1.split_once("\n}").unwrap().0;
        text.chars().filter(|c| !c.is_whitespace()).collect()
    };
    for marker in [
        "async fn check_dependencies(",
        "async fn installed_dependencies(",
        "async fn project(",
        "async fn selected_file(",
        "pub(crate) async fn create_with_pinned_file(",
        "pub(crate) async fn install_curseforge(",
        "async fn projects(",
        "async fn newest_release(",
        "pub(crate) async fn curseforge_updates(",
        "pub(crate) async fn update_one(",
    ] {
        let text = body(marker);
        let mut calls = 0;
        for call in ["api(", "api_post(", "files_page(", "identify(", "get_pinned_file("] {
            for (at, _) in text.match_indices(call) {
                if text[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                calls += 1;
                assert!(
                    text[..at].ends_with("in_task(state,")
                        || text[..at].ends_with("in_task(self.state,")
                        || text[..at].ends_with("during_cancellable_io("),
                    "{marker} calls {call} outside in_task"
                );
            }
        }
        assert!(calls > 0, "{marker} makes CurseForge requests");
    }
    let download = body("async fn download(");
    assert!(download.contains("within_stall(&control,client.get(url).send())"));
    assert!(download.contains("whileletSome(chunk)=crate::parts::within_stall(&control,stream.next()).await?"));
    // Searches, project details and version pages are not tasks: a
    // cancelled install must not stop them. Read the bodies that send the
    // requests, not only the command wrappers.
    for marker in [
        "pub async fn search_curseforge(",
        "pub(crate) async fn search_curseforge_for_discover(",
        "pub(crate) async fn search_curseforge_inner(",
        "pub async fn get_curseforge_project_details(",
        "pub async fn get_curseforge_project_versions(",
        "pub(crate) async fn curseforge_details_for_state(",
        "pub(crate) async fn curseforge_versions_page(",
        "async fn curseforge_source(",
    ] {
        let text = body(marker);
        assert!(!text.contains("in_task(") && !text.contains("during_cancellable_io("), "{marker}");
    }
    for marker in [
        "pub(crate) async fn search_curseforge_inner(",
        "pub(crate) async fn curseforge_details_for_state(",
        "pub(crate) async fn curseforge_versions_page(",
    ] {
        let text = body(marker);
        assert!(text.contains("api(") || text.contains("files_page_with_total("), "{marker} makes CurseForge requests");
    }
}

// ---- Discover paging and sorting ---------------------------------------

fn discover_fixture() -> (crate::staging::StagingDirectory, LauncherState) {
    let folder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/discover-paging-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let mut persisted = Persisted::default();
    persisted.config.game_directory = folder.path().join("game").to_string_lossy().into_owned();
    let state = LauncherState::test_fixture(
        folder.path().join("data"),
        persisted,
        crate::storage::test_client(),
    );
    (folder, state)
}

fn query_params(server: &RangeServer, request: usize) -> std::collections::HashMap<String, String> {
    let path = server.header(request, ":path").expect("a recorded request path");
    reqwest::Url::parse(&format!("http://test.invalid{path}"))
        .unwrap()
        .query_pairs()
        .into_owned()
        .collect()
}

fn facets(query: &SearchQuery) -> Vec<Vec<String>> {
    serde_json::from_str(query.param("facets").expect("facets")).unwrap()
}

fn modrinth_hit(id: &str) -> serde_json::Value {
    serde_json::json!({
        "project_id": id, "slug": id, "title": id, "description": "Rendering",
        "icon_url": "https://cdn.invalid/icon.png", "downloads": 1200, "author": "Author",
        "project_type": "mod", "versions": ["1.21.1"], "categories": ["fabric"]
    })
}

fn modrinth_search_answer() -> Scripted {
    json(serde_json::json!({
        "hits": [modrinth_hit("sodium"), modrinth_hit("iris")],
        "offset": 20, "limit": 15, "total_hits": 123
    }))
}

#[test]
fn discover_modrinth_search_query_carries_paging_sort_and_target_facets() {
    let query = modrinth_search_query(
        "sodium",
        "mod",
        Some("1.21.1"),
        Some("fabric"),
        Some(20),
        Some(15),
        Some("downloads"),
    )
    .unwrap();
    assert_eq!(query.param("query"), Some("sodium"));
    assert_eq!(query.param("offset"), Some("20"));
    assert_eq!(query.param("limit"), Some("15"));
    assert_eq!(query.param("index"), Some("downloads"));
    assert_eq!(
        facets(&query),
        [vec!["project_type:mod"], vec!["versions:1.21.1"], vec!["categories:fabric"]]
    );
    let defaults = modrinth_search_query("", "shader", None, None, None, None, None).unwrap();
    assert_eq!((defaults.offset, defaults.limit), (0, SEARCH_PAGE_SIZE));
    assert_eq!(defaults.param("index"), Some("relevance"));
    for sort in ["relevance", "downloads", "follows", "newest", "updated"] {
        let query = modrinth_search_query("", "mod", None, None, None, None, Some(sort)).unwrap();
        assert_eq!(query.param("index"), Some(sort));
    }
    // index + limit may reach the 10000 window exactly.
    assert!(modrinth_search_query("", "mod", None, None, Some(9976), Some(24), None).is_ok());
}

#[test]
fn discover_modrinth_mod_search_without_a_usable_loader_keeps_to_the_four_loaders() {
    let any = vec![
        "categories:fabric",
        "categories:forge",
        "categories:neoforge",
        "categories:quilt",
    ];
    for loader in [None, Some(""), Some("vanilla")] {
        let query =
            modrinth_search_query("", "mod", Some("1.21.1"), loader, None, None, None).unwrap();
        assert_eq!(
            facets(&query),
            [vec!["project_type:mod"], vec!["versions:1.21.1"], any.clone()],
            "{loader:?}"
        );
    }
    let packs = modrinth_search_query("", "resourcepack", None, None, None, None, None).unwrap();
    assert_eq!(facets(&packs), [vec!["project_type:resourcepack"]]);

    // The Discover command itself sends the any-of facet; the test above
    // would not catch a command that stopped asking for it.
    let (_folder, state) = discover_fixture();
    let api = RangeServer::new(vec![modrinth_search_answer()]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    c8_runtime()
        .block_on(search_modrinth_for_discover(
            &state,
            "",
            "mod",
            Some("1.21.1"),
            None,
            None,
            None,
            None,
        ))
        .unwrap();
    let query = query_params(&api, 0);
    let sent: Vec<Vec<String>> = serde_json::from_str(&query["facets"]).unwrap();
    assert_eq!(sent[2], any, "the Discover command keeps the four-loader group");
}

#[test]
fn optifine_modrinth_search_and_file_pages_only_filter_by_game() {
    for loader in ["any", "optifine"] {
        let search = modrinth_search_query("", "mod", Some("1.21.1"), Some(loader), None, None, None).unwrap();
        assert_eq!(facets(&search), [vec!["project_type:mod"], vec!["versions:1.21.1"]]);
    }
    let (folder, state) = discover_fixture();
    let versions = folder.path().join("game/versions");
    for (name, data) in [
        ("1.21.1", r#"{"id":"1.21.1"}"#),
        ("optifine-test", r#"{"inheritsFrom":"1.21.1","launcherMetadata":{"loader":"optifine"}}"#),
    ] {
        let dir = versions.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{name}.json")), data).unwrap();
    }
    let api = RangeServer::new(vec![modrinth_project(), json(serde_json::json!([modrinth_paging_version(1)]))]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let details = c8_runtime().block_on(modrinth_details_for_state(
        &state, "fixture-project".into(), Some("optifine-test".into()), None, "mod".into(),
    )).unwrap();
    let query = query_params(&api, 1);
    assert_eq!(query["game_versions"], r#"["1.21.1"]"#);
    assert!(!query.contains_key("loaders"));
    assert!(!details.details.versions[0].compatible);
}

#[test]
fn assistant_modrinth_search_keeps_its_own_facets_and_limit() {
    let (_folder, state) = discover_fixture();
    let api = RangeServer::new(vec![modrinth_search_answer()]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let result = c8_runtime()
        .block_on(search_modrinth_for_state(&state, "sodium", "mod", None, None, 50))
        .unwrap();
    assert_eq!(result["count"], 2);
    assert_eq!(result["hits"][0]["projectId"], "sodium");
    let query = query_params(&api, 0);
    assert_eq!(query.get("limit").map(String::as_str), Some("20"));
    assert_eq!(query.get("index").map(String::as_str), Some("relevance"));
    assert!(!query.contains_key("offset"));
    let facets: Vec<Vec<String>> = serde_json::from_str(&query["facets"]).unwrap();
    assert_eq!(facets, [vec!["project_type:mod"]], "no loader group for the assistant");
}

#[test]
fn discover_modrinth_search_refuses_bad_requests_before_sending_anything() {
    let refused = |query: &str,
                   project_type: &str,
                   offset: Option<u32>,
                   limit: Option<u32>,
                   sort: Option<&str>| {
        modrinth_search_query(query, project_type, None, None, offset, limit, sort).unwrap_err()
    };
    assert_eq!(refused("", "mod", Some(9977), Some(24), None), SEARCH_PAGE_LIMIT);
    assert_eq!(refused("", "mod", Some(u32::MAX), Some(50), None), SEARCH_PAGE_LIMIT);
    for error in [
        refused("", "mod", None, Some(51), None),
        refused("", "mod", None, Some(0), None),
        refused("", "mod", None, None, Some("popularity")),
        refused("", "mod", None, None, Some("bogus")),
        refused("", "plugin", None, None, None),
        refused("x".repeat(501).as_str(), "mod", None, None, None),
        refused("a\nb", "mod", None, None, None),
    ] {
        assert!(error.starts_with(DISCOVER_REQUEST_INVALID), "{error}");
    }
    // The command path reports the Discover code and sends nothing.
    let (_folder, state) = discover_fixture();
    let api = RangeServer::new(vec![modrinth_search_answer()]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    for (offset, limit, sort, code) in [
        (Some(9977), Some(24), None, "discover.pageLimit"),
        (None, Some(51), None, "discover.requestInvalid"),
        (None, None, Some("popularity"), "discover.requestInvalid"),
    ] {
        let error = runtime
            .block_on(search_modrinth_for_discover(
                &state, "", "mod", None, None, offset, limit, sort,
            ))
            .err()
            .expect("a refused search");
        assert_eq!(error.code, code, "offset={offset:?} limit={limit:?} sort={sort:?}");
    }
    assert_eq!(api.count(), 0, "a refused search sends nothing");
}

#[test]
fn discover_modrinth_search_returns_the_total_and_where_the_next_page_starts() {
    let (_folder, state) = discover_fixture();
    let api = RangeServer::new(vec![modrinth_search_answer()]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let page = c8_runtime()
        .block_on(search_modrinth_for_discover(
            &state,
            "",
            "mod",
            Some("1.21.1"),
            Some("fabric"),
            Some(20),
            Some(15),
            Some("updated"),
        ))
        .unwrap();
    assert_eq!(page.total_hits, Some(123));
    assert_eq!(page.next_offset, 22);
    assert_eq!(page.hits[1].project_id, "iris");
    assert_eq!(page.hits[0].versions, ["1.21.1"]);
    let value = serde_json::to_value(&page).unwrap();
    assert_eq!(value["totalHits"], 123);
    assert_eq!(value["nextOffset"], 22);
    assert_eq!(value["hits"][0]["project_id"], "sodium");
    let query = query_params(&api, 0);
    assert!(api.header(0, ":path").is_some_and(|path| path.starts_with("/search?")));
    assert_eq!(query.get("offset").map(String::as_str), Some("20"));
    assert_eq!(query.get("limit").map(String::as_str), Some("15"));
    assert_eq!(query.get("index").map(String::as_str), Some("updated"));
    assert!(query
        .get("facets")
        .is_some_and(|facets| facets.contains("versions:1.21.1") && facets.contains("categories:fabric")));
}

#[test]
fn discover_next_search_offset_counts_raw_hits_but_never_passes_the_request() {
    assert_eq!(next_search_offset(20, 15, 2), 22);
    assert_eq!(next_search_offset(20, 15, 40), 35);
    assert_eq!(next_search_offset(0, 24, 0), 0);
}

fn modrinth_paging_version(day: u32) -> serde_json::Value {
    serde_json::json!({
        "id": format!("version-{day:02}"),
        "project_id": "fixture-project",
        "version_type": "release",
        "name": format!("Version {day}"),
        "version_number": format!("1.0.{day}"),
        "date_published": format!("2026-01-{day:02}T00:00:00Z"),
        "game_versions": ["1.21.1"],
        "loaders": ["fabric"],
        "files": [],
        "dependencies": []
    })
}

#[test]
fn aurora_modrinth_file_keeps_direct_requirements_and_conflicts() {
    let mut entry = modrinth_paging_version(1);
    entry["dependencies"] = serde_json::json!([
        {"project_id":"core", "dependency_type":"required", "file_name":"core.jar"},
        {"project_id":"core", "dependency_type":"required"},
        {"project_id":"legacy", "dependency_type":"incompatible"}
    ]);
    let version: Version = serde_json::from_value(entry).unwrap();
    let deps = version_lite(&version).dependencies;
    assert_eq!(deps.len(), 2);
    assert_eq!(deps[0].name.as_deref(), Some("core.jar"));
    assert_eq!(deps[0].kind, "required");
    assert_eq!(deps[1].project_id, "legacy");
    assert_eq!(deps[1].kind, "incompatible");
}

#[test]
fn discover_modrinth_versions_page_continues_after_the_details_cap() {
    let (_folder, state) = discover_fixture();
    let versions: Vec<_> = (1..=35).map(modrinth_paging_version).collect();
    let api = RangeServer::new(vec![
        modrinth_project(),
        json(serde_json::Value::Array(versions.clone())),
        modrinth_project(),
        json(serde_json::Value::Array(versions)),
    ]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    let details = runtime
        .block_on(modrinth_details_for_state(
            &state,
            "fixture-project".into(),
            None,
            None,
            "mod".into(),
        ))
        .unwrap();
    assert_eq!(details.details.versions.len(), PROJECT_VERSION_PAGE);
    assert!(details.has_more_versions);
    let serialized = serde_json::to_value(&details).unwrap();
    assert_eq!(serialized["hasMoreVersions"], true);
    assert_eq!(
        serialized["versions"].as_array().unwrap().len(),
        PROJECT_VERSION_PAGE
    );
    let page = runtime
        .block_on(modrinth_versions_page(
            &state,
            "fixture-project".into(),
            None,
            None,
            "mod".into(),
            Some(PROJECT_VERSION_PAGE as u32),
        ))
        .unwrap();
    assert_eq!(page.versions.len(), 5);
    assert!(!page.has_more);
    let refused = runtime
        .block_on(modrinth_versions_page(
            &state,
            "fixture-project".into(),
            None,
            None,
            "mod".into(),
            Some(301),
        ))
        .err()
        .expect("version paging is bounded");
    assert_eq!(refused.code, "discover.versionPageLimit");
    assert_eq!(api.count(), 4, "the bounded page sends nothing");
}

fn curseforge_search_page() -> serde_json::Value {
    let project = |id: u64, class: u64| {
        serde_json::json!({
            "id": id, "gameId": 432, "name": format!("Fixture {id}"), "slug": format!("fixture-{id}"),
            "summary": "Fixture", "classId": class, "downloadCount": 10.0,
            "authors": [{"name": "Author"}]
        })
    };
    serde_json::json!({
        "data": [project(456, 6), project(457, 12), project(458, 6)],
        "pagination": {"totalCount": 250, "index": 24, "pageSize": 24}
    })
}

#[test]
fn aurora_curseforge_rejects_loader_only_mod_searches() {
    for version in [None, Some(String::new())] {
        let result = crate::curseforge_search::curseforge_search_query(
            "Aurora".into(), "mod", version, Some("forge".into()), Some(20), None, None,
        );
        assert!(result.is_err(), "modLoaderType requires gameVersion");
    }
}

#[test]
fn aurora_curseforge_only_confirms_pairs_from_available_client_files() {
    let mut answer = curseforge_search_page();
    answer["data"][0]["latestFilesIndexes"] = serde_json::json!([
        {"gameVersion": "1.20.4", "modLoader": 4},
        {"gameVersion": "1.20.4", "modLoader": 1},
        {"gameVersion": "26.4.1", "modLoader": 1},
        {"gameVersion": "1.21.1"}
    ]);
    let mut file = curseforge_paging_file(1);
    file["gameVersions"] = serde_json::json!(["1.20.4", "1.20.3", "Fabric"]);
    let mut server = curseforge_paging_file(2);
    server["gameVersions"] = serde_json::json!(["1.20.4", "Forge"]);
    server["isServerPack"] = true.into();
    let mut unavailable = curseforge_paging_file(5);
    unavailable["gameVersions"] = serde_json::json!(["1.20.4", "Quilt"]);
    answer["data"][0]["latestFiles"] = serde_json::json!([file, server, unavailable]);
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let api = RangeServer::new(vec![json(answer)]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let page = c8_runtime()
        .block_on(crate::curseforge_search::search_curseforge_for_discover(
            &state, "Aurora".into(), "mod".into(), None, None, None, None, None,
        ))
        .unwrap();
    let value = serde_json::to_value(page).unwrap();
    assert_eq!(value["hits"][0]["loaders_by_version"], serde_json::json!({
        "1.20.3": ["fabric"], "1.20.4": ["fabric"],
    }));
    assert_eq!(value["hits"][0]["indexed_loaders_by_version"], serde_json::json!({
        "1.20.4": ["forge"], "26.4.1": ["forge"],
    }));
    assert_eq!(value["hits"][0]["loaders"], serde_json::json!(["fabric"]));
    assert!(value["hits"][0]["versions"].as_array().unwrap().contains(&serde_json::json!("26.4.1")));
}

#[test]
fn discover_curseforge_search_query_carries_paging_sort_and_order() {
    let (class, query) = crate::curseforge_search::curseforge_search_query(
        "sodium".into(),
        "mod",
        Some("1.21.1".into()),
        Some("fabric".into()),
        Some(24),
        Some(24),
        Some("popularity"),
    )
    .unwrap();
    assert_eq!(class, 6);
    for (name, value) in [
        ("gameId", "432"),
        ("classId", "6"),
        ("searchFilter", "sodium"),
        ("index", "24"),
        ("pageSize", "24"),
        ("sortField", "2"),
        ("sortOrder", "desc"),
        ("gameVersion", "1.21.1"),
        ("modLoaderType", "4"),
    ] {
        assert_eq!(query.param(name), Some(value), "{name}");
    }
    for (sort, field, order) in [
        (None, "6", "desc"),
        (Some("downloads"), "6", "desc"),
        (Some("totalDownloads"), "6", "desc"),
        (Some("updated"), "3", "desc"),
        (Some("lastUpdated"), "3", "desc"),
        (Some("featured"), "1", "desc"),
        (Some("popularity"), "2", "desc"),
        (Some("name"), "4", "asc"),
    ] {
        let (_, query) = crate::curseforge_search::curseforge_search_query(
            String::new(),
            "resourcepack",
            None,
            None,
            None,
            None,
            sort,
        )
        .unwrap();
        assert_eq!(
            (query.param("sortField"), query.param("sortOrder")),
            (Some(field), Some(order)),
            "{sort:?}"
        );
    }
    assert!(crate::curseforge_search::curseforge_search_query(
        String::new(),
        "mod",
        None,
        None,
        Some(9976),
        Some(24),
        None
    )
    .is_ok());
}

#[test]
fn discover_curseforge_search_refuses_bad_requests_before_sending_anything() {
    let refused = |query: &str,
                   kind: &str,
                   game: Option<&str>,
                   loader: Option<&str>,
                   offset: Option<u32>,
                   limit: Option<u32>,
                   sort: Option<&str>| {
        crate::curseforge_search::curseforge_search_query(
            query.to_owned(),
            kind,
            game.map(str::to_owned),
            loader.map(str::to_owned),
            offset,
            limit,
            sort,
        )
        .unwrap_err()
    };
    assert_eq!(
        refused("", "mod", None, None, Some(9977), Some(24), None),
        SEARCH_PAGE_LIMIT
    );
    for error in [
        refused("", "mod", None, None, None, Some(51), None),
        refused("", "mod", None, None, None, Some(0), None),
        refused("", "mod", None, None, None, None, Some("relevance")),
        refused("", "mod", None, None, None, None, Some("follows")),
        refused("", "mod", None, None, None, None, Some("bogus")),
        refused("", "plugin", None, None, None, None, None),
        refused("", "mod", Some("1.21/../x"), None, None, None, None),
        refused("", "mod", None, Some("liteloader"), None, None, None),
        refused("x".repeat(501).as_str(), "mod", None, None, None, None, None),
    ] {
        assert!(error.starts_with(DISCOVER_REQUEST_INVALID), "{error}");
    }
    // The command path reports the Discover code and sends nothing.
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let api = RangeServer::new(vec![json(curseforge_search_page())]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    for (offset, limit, sort, code) in [
        (Some(9977), Some(24), None, "discover.pageLimit"),
        (None, Some(51), None, "discover.requestInvalid"),
        (None, None, Some("relevance"), "discover.requestInvalid"),
    ] {
        let error = runtime
            .block_on(crate::curseforge_search::search_curseforge_for_discover(
                &state,
                String::new(),
                "mod".into(),
                None,
                None,
                offset,
                limit,
                sort.map(str::to_owned),
            ))
            .err()
            .expect("a refused search");
        assert_eq!(error.code, code, "offset={offset:?} limit={limit:?} sort={sort:?}");
    }
    assert_eq!(api.count(), 0, "a refused search sends nothing");
}

#[test]
fn discover_curseforge_search_returns_the_total_and_counts_skipped_hits_for_the_next_page() {
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let api = RangeServer::new(vec![json(curseforge_search_page())]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let page = c8_runtime()
        .block_on(crate::curseforge_search::search_curseforge_for_discover(
            &state,
            "sodium".into(),
            "mod".into(),
            Some("1.21.1".into()),
            Some("fabric".into()),
            Some(24),
            Some(24),
            Some("name".into()),
        ))
        .unwrap();
    assert_eq!(page.total_hits, Some(250));
    let ids: Vec<_> = page.hits.iter().map(|hit| hit.project_id.as_str()).collect();
    assert_eq!(ids, ["456", "458"], "a project of another class is left out");
    assert_eq!(page.next_offset, 27, "but it still counts for the next index");
    let value = serde_json::to_value(&page).unwrap();
    assert_eq!(value["totalHits"], 250);
    assert_eq!(value["nextOffset"], 27);
    assert!(api.header(0, ":path").is_some_and(|path| path.starts_with("/mods/search?")));
    let query = query_params(&api, 0);
    for (name, value) in [
        ("index", "24"),
        ("pageSize", "24"),
        ("sortField", "4"),
        ("sortOrder", "asc"),
        ("classId", "6"),
        ("gameVersion", "1.21.1"),
        ("modLoaderType", "4"),
    ] {
        assert_eq!(query.get(name).map(String::as_str), Some(value), "{name}");
    }
}

fn curseforge_paging_file(id: u64) -> serde_json::Value {
    serde_json::json!({
        "id": id, "modId": 98765, "gameId": 432, "isAvailable": id % 5 != 0,
        "fileName": format!("fixture-{id}.jar"), "fileLength": 1,
        "downloadUrl": null, "hashes": [],
        "gameVersions": ["1.21.1", "Fabric"], "dependencies": [],
        "fileDate": format!("2026-01-{:02}T00:00:00Z", id % 28 + 1)
    })
}

fn curseforge_files(ids: std::ops::Range<u64>, total: u64) -> Scripted {
    let files: Vec<_> = ids.map(curseforge_paging_file).collect();
    json(serde_json::json!({
        "data": files,
        "pagination": {"totalCount": total, "pageSize": 50}
    }))
}

/// Three raw pages of 50, 50 and 20 files where every fifth file is not
/// available: the pages the drawer shows count only the available ones.
#[test]
fn discover_curseforge_versions_page_skips_unavailable_files_across_raw_pages() {
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let project = json(serde_json::json!({"data": {
        "id": 98765, "gameId": 432, "name": "Fixture", "slug": "fixture",
        "classId": 6, "downloadCount": 0.0, "authors": []
    }}));
    let api = RangeServer::new(vec![
        project,
        curseforge_files(1000..1050, 120),
        curseforge_files(1050..1100, 120),
        curseforge_files(1100..1120, 120),
    ]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let available: Vec<String> = (1000..1120_u64)
        .filter(|id| id % 5 != 0)
        .map(|id| id.to_string())
        .collect();
    let runtime = c8_runtime();
    let details = runtime
        .block_on(crate::curseforge_projects::curseforge_details_for_state(
            &state,
            "98765".into(),
            None,
            None,
            "mod".into(),
        ))
        .unwrap();
    let ids = |versions: &[ResourceVersion]| -> Vec<String> {
        versions.iter().map(|version| version.id.clone()).collect()
    };
    assert_eq!(ids(&details.details.versions), available[..30]);
    assert!(details.has_more_versions);
    let versions = |offset: u32| {
        runtime
            .block_on(crate::curseforge_projects::curseforge_versions_page(
                &state,
                "98765".into(),
                None,
                None,
                "mod".into(),
                Some(offset),
            ))
            .unwrap()
    };
    let second = versions(30);
    assert_eq!(ids(&second.versions), available[30..60]);
    assert!(second.has_more);
    // The project, the first raw page (kept from the details) and one more.
    assert_eq!(api.count(), 3, "the scan stops once the page is filled");
    let third = versions(60);
    assert_eq!(ids(&third.versions), available[60..90]);
    assert!(third.has_more);
    assert_eq!(api.count(), 4);
    let last = versions(90);
    assert_eq!(ids(&last.versions), available[90..]);
    assert!(!last.has_more);
    assert_eq!(api.count(), 4, "every raw page is already known");
}

#[test]
fn discover_curseforge_versions_scan_stops_after_ten_raw_pages() {
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    // No file is available, so the scan never fills a page.
    let unavailable = |ids: std::ops::Range<u64>| {
        let files: Vec<_> = ids
            .map(|id| {
                let mut file = curseforge_paging_file(id);
                file["isAvailable"] = false.into();
                file
            })
            .collect();
        json(serde_json::json!({"data": files, "pagination": {"totalCount": 560, "pageSize": 50}}))
    };
    let mut script: Vec<Scripted> =
        (0..11_u64).map(|page| unavailable(page * 50..page * 50 + 50)).collect();
    script.push(unavailable(550..560));
    let api = RangeServer::new(script);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let page = c8_runtime()
        .block_on(crate::curseforge_projects::curseforge_versions_page(
            &state,
            "98765".into(),
            None,
            None,
            "mod".into(),
            Some(0),
        ))
        .unwrap();
    assert!(page.versions.is_empty());
    assert!(!page.has_more);
    assert_eq!(api.count(), 10, "at most 500 raw files are scanned");
}

#[test]
fn discover_frontend_keeps_the_webview_off_the_modrinth_api() {
    let launcher = include_str!("../../../src/lib/launcher.ts");
    assert!(!launcher.contains("searchResources"), "the dead direct fetch is gone");
    assert!(!launcher.contains("api.modrinth.com"), "the WebView does not call Modrinth directly");
    let config: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let csp = config["app"]["security"]["csp"].as_str().expect("the app CSP");
    assert!(!csp.contains("https://api.modrinth.com"), "connect-src no longer allows the API host");
    assert!(csp.contains("img-src 'self' data: blob: https:"), "cdn.modrinth.com images stay allowed");
    assert!(csp.contains("https://textures.minecraft.net"), "skin textures stay allowed");
}

#[test]
fn discover_shares_the_full_server_cooldown_across_callers() {
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let api = RangeServer::new(vec![
        Scripted::status(429).with_headers(vec![("Retry-After", "60".into())]),
        Scripted::status(403),
    ]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let runtime = c8_runtime();
    for query in ["first", "second"] {
        let error = runtime
            .block_on(crate::curseforge_search::search_curseforge_for_discover(
                &state, query.into(), "mod".into(), None, None, None, None, None,
            ))
            .err()
            .expect("a rate-limited search");
        assert_eq!(error.code, "discover.curseforgeRateLimited");
    }
    // The fixture routes both APIs to one origin.
    let error = runtime
        .block_on(search_modrinth_for_discover(&state, "", "mod", None, None, None, None, None))
        .err()
        .expect("a rate-limited search");
    assert_eq!(error.code, "discover.modrinthRateLimited");
    assert_eq!(api.count(), 1);
}

#[test]
fn discover_search_failures_reach_the_page_with_mapped_codes() {
    let runtime = c8_runtime();
    // Modrinth: proxy authentication, rate limiting and a server failure
    // each map to their own code, never to the generic error.
    for (status, code) in [
        (407, "proxy.authentication"),
        (429, "discover.modrinthRateLimited"),
        (502, "discover.modrinthFailed"),
    ] {
        let (_folder, state) = discover_fixture();
        let api = RangeServer::new(vec![Scripted::status(status)]);
        let cdn = RangeServer::new(Vec::new());
        let _endpoints = Endpoints::set(&state, &api, &cdn);
        let error = runtime
            .block_on(search_modrinth_for_discover(
                &state, "", "mod", None, None, None, None, None,
            ))
            .err()
            .expect("a failed search");
        assert_eq!(error.code, code, "HTTP {status}");
        assert_ne!(error.code, "internal.unexpected", "HTTP {status}");
        assert_eq!(api.count(), 1, "HTTP {status}");
    }
    // An invalid proxy configuration is refused before a request leaves.
    let (_folder, state) = discover_fixture();
    let api = RangeServer::new(Vec::new());
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    state
        .update(|persisted| {
            persisted.config.proxy_mode = "custom".into();
            persisted.config.proxy_scheme = "http".into();
            persisted.config.proxy_host = "http://bad host".into();
            persisted.config.proxy_port = 8080;
            Ok(())
        })
        .unwrap();
    let error = runtime
        .block_on(search_modrinth_for_discover(
            &state, "", "mod", None, None, None, None, None,
        ))
        .err()
        .expect("an invalid proxy");
    assert_eq!(error.code, "proxy.invalidHost");
    assert_eq!(api.count(), 0);

    // CurseForge: a refused key and a missing key keep their launcher-wide
    // codes; neither becomes the generic error.
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let api = RangeServer::new(vec![Scripted::status(403)]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let error = runtime
        .block_on(crate::curseforge_search::search_curseforge_for_discover(
            &state, String::new(), "mod".into(), None, None, None, None, None,
        ))
        .err()
        .expect("a refused search");
    assert_eq!(error.code, "discover.curseforgeRefused");

    // A CurseForge 407 keeps the launcher's proxy-authentication text.
    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let api = RangeServer::new(vec![Scripted::status(407)]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let error = runtime
        .block_on(crate::curseforge_search::search_curseforge_for_discover(
            &state, String::new(), "mod".into(), None, None, None, None, None,
        ))
        .err()
        .expect("a proxy-authenticated search");
    assert_eq!(error.code, "proxy.authentication");

    let (_folder, state) = discover_fixture();
    let api = RangeServer::new(Vec::new());
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let error = runtime
        .block_on(crate::curseforge_search::search_curseforge_for_discover(
            &state, String::new(), "mod".into(), None, None, None, None, None,
        ))
        .err()
        .expect("a missing key");
    assert_eq!(error.code, "auth.serviceKeyMissing");
    assert_eq!(api.count(), 0, "a missing key sends nothing");
}

#[test]
fn discover_version_pages_map_source_failures() {
    let runtime = c8_runtime();
    let (_folder, state) = discover_fixture();
    let api = RangeServer::new(vec![Scripted::status(502)]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let error = runtime
        .block_on(modrinth_versions_page(
            &state,
            "fixture-project".into(),
            None,
            None,
            "mod".into(),
            Some(0),
        ))
        .err()
        .expect("a failed version page");
    assert_eq!(error.code, "discover.modrinthFailed");

    let (_folder, state) = discover_fixture();
    save_curseforge_key(&state);
    let api = RangeServer::new(vec![Scripted::status(403)]);
    let cdn = RangeServer::new(Vec::new());
    let _endpoints = Endpoints::set(&state, &api, &cdn);
    let error = runtime
        .block_on(crate::curseforge_projects::curseforge_versions_page(
            &state,
            "98765".into(),
            None,
            None,
            "mod".into(),
            Some(0),
        ))
        .err()
        .expect("a refused version page");
    assert_eq!(error.code, "discover.curseforgeRefused");
}
