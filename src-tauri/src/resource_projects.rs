//! The page of one Modrinth project and its versions.

use crate::{
    errors::{AppResult, expected},
    models::{ResourceDependency, ResourceProject, ResourceProjectDetails, ResourceVersion},
    modrinth_api::{Project, Version, api_json, client, compatible, project_versions},
    resource_catalog::{MAX_PROJECT_VERSION_OFFSET, PROJECT_VERSION_PAGE, ProjectDetailsPage, ResourceContext, ResourceVersionPage, invalid_request, resource_context, version_offset},
    resource_request::{ResourceKind, identifier},
    state::LauncherState,
};
use std::{collections::HashSet, sync::Arc};

pub(crate) fn modrinth_dependencies(versions: &[Version]) -> Vec<ResourceDependency> {
    let mut dependencies = Vec::new();
    let mut seen = HashSet::new();
    for version in versions {
        for dependency in &version.dependencies {
            let Some(project_id) = dependency.project_id.clone() else {
                continue;
            };
            if project_id.is_empty() {
                continue;
            }
            let kind = match dependency.dependency_type.as_str() {
                "required" => "required",
                "optional" => "optional",
                "incompatible" => "incompatible",
                "embedded" => "embedded",
                _ => "unknown",
            };
            if seen.insert((project_id.clone(), kind.to_string())) {
                dependencies.push(ResourceDependency {
                    project_id,
                    kind: kind.into(),
                    name: dependency.file_name.clone(),
                });
            }
        }
    }
    dependencies
}

pub(crate) fn modrinth_details(
    project: Project,
    versions: Vec<Version>,
    context: Option<&ResourceContext>,
) -> ResourceProjectDetails {
    let dependencies = modrinth_dependencies(&versions);
    let mut game_versions = Vec::new();
    for version in &versions {
        for game in &version.game_versions {
            if !game_versions.contains(game) {
                game_versions.push(game.clone());
            }
        }
    }
    let needs_loader = project.project_type == "mod";
    ResourceProjectDetails {
        project: ResourceProject {
            project_id: project.id,
            slug: project.slug.unwrap_or_default(),
            title: project.title,
            description: project.description.unwrap_or_default(),
            icon_url: project.icon_url,
            downloads: project.downloads.unwrap_or(0),
            author: project.author.unwrap_or_default(),
            project_type: project.project_type,
            versions: game_versions,
            external_url: project.external_url,
        },
        versions: versions
            .into_iter()
            .map(|version| modrinth_version(version, context, needs_loader))
            .collect(),
        dependencies,
    }
}

pub(crate) fn modrinth_version(
    version: Version,
    context: Option<&ResourceContext>,
    needs_loader: bool,
) -> ResourceVersion {
    let matches = context.is_some_and(|target| {
        (!needs_loader || target.mod_loader().is_some())
            && compatible(
                &version,
                &target.game_version,
                target.mod_loader().filter(|_| needs_loader),
            )
    });
    ResourceVersion {
        id: version.id,
        name: version.name,
        version_number: version.version_number,
        date_published: version.date_published,
        game_versions: version.game_versions,
        loaders: version.loaders,
        compatible: matches,
    }
}

/// Fetches the project and every version the drawer may page through, using
/// exactly the same context filter and ordering as the initial details.
pub(crate) async fn modrinth_details_source(
    state: &LauncherState,
    project_id: &str,
    version_id: Option<&str>,
    instance_id: Option<&str>,
    resource_type: &str,
) -> AppResult<(Project, Vec<Version>, Option<ResourceContext>)> {
    let kind = if resource_type == "modpack" {
        ResourceKind::Mod
    } else {
        ResourceKind::parse(resource_type).map_err(|error| expected(invalid_request(error)))?
    };
    identifier(project_id).map_err(|error| expected(invalid_request(error)))?;
    let context = version_id
        .filter(|id| !id.is_empty())
        .and_then(|id| resource_context(state, id, instance_id).ok());
    let api = client(state, false).map_err(expected)?;
    let project: Project = api_json(&api, &format!("project/{project_id}"), &[])
        .await
        .map_err(expected)?;
    let expected_type = if resource_type == "modpack" {
        "modpack"
    } else {
        kind.project_type()
    };
    if project.project_type != expected_type {
        return Err(expected("资源项目类型与所选分类不一致，已拒绝安装"));
    }
    let filter = context.as_ref().filter(|target| {
        resource_type != "modpack" && (kind != ResourceKind::Mod || target.loader.is_some())
    });
    let versions = if let Some(target) = filter {
        project_versions(
            &api,
            &project.id,
            &target.game_version,
            target.mod_loader().filter(|_| kind == ResourceKind::Mod),
        )
        .await?
    } else {
        all_project_versions(&api, &project.id).await?
    };
    Ok((project, versions, context))
}

/// Modrinth returns the complete project history in one request. Keep each
/// version's own loader declarations, independent of the installation target.
pub(crate) async fn modrinth_mod_support(
    state: &LauncherState,
    project_id: &str,
    offset: u32,
) -> AppResult<crate::resource_support::ModSupportPage> {
    use crate::{
        errors::{DiscoverSource, discover_failure},
        resource_support::{ModSupportPage, support_rows},
    };

    #[derive(serde::Deserialize)]
    struct SupportProject {
        #[serde(flatten)]
        project: Project,
        client_side: Option<String>,
    }

    let failed = |detail: String| discover_failure(DiscoverSource::Modrinth, detail);
    if offset != 0 {
        return Err(failed(invalid_request("Modrinth 支持版本不分页")));
    }
    identifier(project_id).map_err(invalid_request).map_err(failed)?;
    let api = client(state, false).map_err(failed)?;
    let SupportProject { project, client_side } =
        api_json(&api, &format!("project/{project_id}"), &[]).await.map_err(failed)?;
    if project.project_type != ResourceKind::Mod.project_type() {
        return Err(failed("Modrinth 项目不是模组".into()));
    }
    if identifier(&project.id).is_err()
        || (project.id != project_id && project.slug.as_deref() != Some(project_id))
    {
        return Err(failed("Modrinth 项目标识与请求不一致".into()));
    }

    let versions = if client_side.as_deref() == Some("unsupported") {
        Vec::new()
    } else {
        all_project_versions(&api, &project.id).await.map_err(failed)?
    };
    let files = versions
        .into_iter()
        .filter(|v| !v.files.is_empty())
        .filter(|v| !matches!(v.environment.as_str(), "server_only" | "dedicated_server_only"))
        .map(|v| (v.game_versions, v.loaders));
    Ok(ModSupportPage {
        versions: support_rows(files),
        next_offset: None,
        limited: false,
    })
}

pub(crate) async fn modrinth_details_for_state(
    state: &LauncherState,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
) -> AppResult<ProjectDetailsPage> {
    let (project, mut versions, context) = modrinth_details_source(
        state,
        &project_id,
        version_id.as_deref(),
        instance_id.as_deref(),
        &resource_type,
    )
    .await
    .map_err(|error| crate::errors::discover_error(crate::errors::DiscoverSource::Modrinth, error))?;
    let has_more_versions = versions.len() > PROJECT_VERSION_PAGE;
    versions.truncate(PROJECT_VERSION_PAGE);
    Ok(ProjectDetailsPage {
        details: modrinth_details(project, versions, context.as_ref()),
        has_more_versions,
    })
}

pub(crate) async fn modrinth_versions_page(
    state: &LauncherState,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
    offset: Option<u32>,
) -> AppResult<ResourceVersionPage> {
    let refused = |error| crate::errors::discover_error(crate::errors::DiscoverSource::Modrinth, error);
    let offset = version_offset(offset).map_err(refused)?;
    let (project, versions, context) = modrinth_details_source(
        state,
        &project_id,
        version_id.as_deref(),
        instance_id.as_deref(),
        &resource_type,
    )
    .await
    .map_err(refused)?;
    let total = versions.len();
    let versions: Vec<ResourceVersion> = versions
        .into_iter()
        .skip(offset)
        .take(PROJECT_VERSION_PAGE)
        .map(|version| {
            modrinth_version(version, context.as_ref(), project.project_type == "mod")
        })
        .collect();
    let next = offset + versions.len();
    Ok(ResourceVersionPage {
        has_more: next < total && next <= MAX_PROJECT_VERSION_OFFSET,
        versions,
    })
}

#[tauri::command]
pub async fn get_modrinth_project_details(
    state: tauri::State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
) -> AppResult<ProjectDetailsPage> {
    modrinth_details_for_state(
        &state,
        project_id,
        version_id,
        instance_id,
        resource_type,
    )
    .await
}

#[tauri::command]
pub async fn get_modrinth_project_versions(
    state: tauri::State<'_, Arc<LauncherState>>,
    project_id: String,
    version_id: Option<String>,
    instance_id: Option<String>,
    resource_type: String,
    offset: Option<u32>,
) -> AppResult<ResourceVersionPage> {
    modrinth_versions_page(
        &state,
        project_id,
        version_id,
        instance_id,
        resource_type,
        offset,
    )
    .await
}

pub(crate) async fn all_project_versions(
    api: &reqwest::Client,
    project_id: &str,
) -> Result<Vec<Version>, String> {
    identifier(project_id)?;
    let mut versions: Vec<Version> = api_json(
        api,
        &format!("project/{project_id}/version"),
        &[("include_changelog".into(), "false".into())],
    )
    .await?;
    if versions
        .iter()
        .any(|version| version.project_id != project_id)
    {
        return Err("Modrinth 版本与项目标识不一致".into());
    }
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    Ok(versions)
}

pub(crate) fn version_lite(version: &Version) -> crate::resource_targets::VersionLite {
    crate::resource_targets::VersionLite {
        id: version.id.clone(),
        dependencies: modrinth_dependencies(std::slice::from_ref(version)),
        game_versions: version.game_versions.clone(),
        loaders: version.loaders.clone(),
        version_type: version.version_type.clone(),
        date_published: version.date_published.clone(),
    }
}

#[cfg(test)]
mod mod_support_tests {
    use super::*;
    use crate::{
        modrinth_api::{TEST_ENDPOINTS, TestEndpoints},
        parts::range_server::{RangeServer, Scripted},
        state::SameRootFixture,
    };
    use serde_json::{Value, json};
    use tokio::runtime::Runtime;

    fn response(value: Value) -> Scripted {
        Scripted::ok(value.to_string().as_bytes(), "\"support\"")
    }

    fn with_api(replies: Vec<Scripted>, test: impl FnOnce(&LauncherState, &RangeServer, &Runtime)) {
        struct Restore(Option<TestEndpoints>);
        impl Drop for Restore {
            fn drop(&mut self) {
                TEST_ENDPOINTS.set(self.0.take());
            }
        }

        let fixture = SameRootFixture::new();
        fixture.state.update(|data| {
            data.config.proxy_mode = "none".into();
            Ok(())
        }).unwrap();
        let api = RangeServer::new(replies);
        let _restore = Restore(TEST_ENDPOINTS.replace(Some(TestEndpoints {
            modrinth_api: format!("http://{}", api.address),
            curseforge_api: format!("http://{}", api.address),
            cdn: api.address.parse().unwrap(),
            prepared_version: None,
        })));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        test(&fixture.state, &api, &runtime);
    }

    #[test]
    fn modrinth_support_keeps_old_files_and_snapshots_with_their_own_loaders() {
        let project = json!({"id":"project", "slug":"slug", "title":"Example", "project_type":"mod"});
        let files = json!([{"filename":"mod.jar", "url":"https://example.invalid/mod.jar",
                            "primary":true, "size":1, "hashes":{"sha512":"0".repeat(128)}}]);
        let mut versions: Vec<_> = (0..PROJECT_VERSION_PAGE).map(|n| json!({
            "id":format!("new-{n}"), "project_id":"project", "game_versions":["1.21.4"],
            "loaders":["fabric"], "environment":"client_only", "files":files
        })).collect();
        versions.extend([
            json!({"id":"empty", "project_id":"project", "game_versions":["1.10.2"],
                   "loaders":["forge"], "files":[]}),
            json!({"id":"old", "project_id":"project", "game_versions":["1.20.1", "1.8.9"],
                   "loaders":["forge"], "files":files}),
            json!({"id":"preview", "project_id":"project", "game_versions":["24w14a", "1.20.1"],
                   "loaders":["quilt"], "version_type":"alpha", "files":files}),
            json!({"id":"unlabelled", "project_id":"project", "game_versions":["b1.7.3"], "files":files}),
            json!({"id":"server", "project_id":"project", "game_versions":["1.21.4", "1.8"],
                   "environment":"server_only", "loaders":["forge"], "files":files}),
            json!({"id":"dedicated", "project_id":"project", "game_versions":["1.7.10"],
                   "environment":"dedicated_server_only", "loaders":["forge"], "files":files}),
        ]);
        with_api(vec![response(project), response(Value::Array(versions))], |state, api, rt| {
            let page = rt.block_on(modrinth_mod_support(state, "slug", 0)).unwrap();
            assert_eq!(api.count(), 2);
            assert_eq!(
                api.header(1, ":path").as_deref(),
                Some("/project/project/version?include_changelog=false")
            );
            assert_eq!(serde_json::to_value(page).unwrap(), json!({
                "versions":[
                    {"gameVersion":"1.21.4", "loaders":["fabric"]},
                    {"gameVersion":"1.20.1", "loaders":["forge","quilt"]},
                    {"gameVersion":"1.8.9", "loaders":["forge"]},
                    {"gameVersion":"24w14a", "loaders":["quilt"]},
                    {"gameVersion":"b1.7.3", "loaders":[]}
                ],
                "nextOffset":null, "limited":false
            }));
        });
    }

    #[test]
    fn modrinth_support_rejects_invalid_requests_and_unrelated_metadata() {
        let project = json!({"id":"project", "title":"Example", "project_type":"mod"});
        let replies = vec![
            response(json!({"id":"project", "title":"Pack", "project_type":"modpack"})),
            response(json!({"id":"other", "title":"Other", "project_type":"mod"})),
            response(json!({"id":"bad/id", "slug":"project", "title":"Other", "project_type":"mod",
                            "client_side":"unsupported"})),
            response(project),
            response(json!([{"id":"v", "project_id":"other", "game_versions":["1.8.9"], "files":[]}])),
            Scripted::status(404),
        ];
        with_api(replies, |state, api, rt| {
            let error = |id: &str, offset| {
                rt.block_on(modrinth_mod_support(state, id, offset)).unwrap_err().code
            };
            assert_eq!(error("project", 1), "discover.requestInvalid");
            assert_eq!(error("bad/id", 0), "discover.requestInvalid");
            assert_eq!(api.count(), 0);
            for count in [1, 2, 3, 5] {
                assert_eq!(error("project", 0), "discover.modrinthFailed");
                assert_eq!(api.count(), count);
            }
            assert_eq!(error("project", 0), "discover.projectNotFound");
        });
    }

    #[test]
    fn modrinth_support_excludes_a_server_only_project_before_fetching_versions() {
        let server = json!({"id":"project", "project_type":"mod", "title":"Server", "client_side":"unsupported"});
        with_api(vec![response(server)], |state, api, rt| {
            let page = rt.block_on(modrinth_mod_support(state, "project", 0)).unwrap();
            assert!(page.versions.is_empty());
            assert!(page.next_offset.is_none() && !page.limited);
            assert_eq!(api.count(), 1);
        });
    }
}
