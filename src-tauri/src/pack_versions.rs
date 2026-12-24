//! The versions of a modpack that its site offers.

use crate::{
    archives::MAX_METADATA,
    curseforge_packs::{cf_platform, installable},
    errors::modpacks::{PLATFORM_INTERRUPTED, PLATFORM_REFUSED, PLATFORM_UNREACHABLE},
    managed_pack::identifier, pack_files::client, state::LauncherState,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc};
use tauri::State;
use futures_util::StreamExt;

pub(crate) const API: &str = "https://api.modrinth.com/v2";

#[derive(Clone, Deserialize)]
pub(crate) struct ApiVersion {
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) name: String,
    pub(crate) version_number: String,
    #[serde(default)]
    pub(crate) game_versions: Vec<String>,
    #[serde(default)]
    pub(crate) loaders: Vec<String>,
    pub(crate) date_published: String,
    pub(crate) files: Vec<ApiFile>,
}
#[derive(Clone, Deserialize)]
pub(crate) struct ApiFile {
    pub(crate) url: String,
    pub(crate) filename: String,
    primary: bool,
    pub(crate) size: u64,
    pub(crate) hashes: BTreeMap<String, String>,
}
#[derive(Deserialize)]
pub(crate) struct ApiProject {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) project_type: String,
    // Malformed optional artwork metadata must not stop a pack install.
    #[serde(default)]
    pub(crate) icon_url: Value,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModpackVersion {
    pub id: String,
    pub name: String,
    pub version_number: String,
    pub game_versions: Vec<String>,
    pub loaders: Vec<String>,
    pub date_published: String,
    pub size: u64,
}

pub(crate) async fn json_response<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T, String> {
    let response = crate::modrinth_api::send_modrinth(request, PLATFORM_UNREACHABLE).await?;
    json_body(response).await
}

/// Like `json_response`, with something the platform no longer has (404 or
/// 410) as `None`; every other failure is still an error.
pub(crate) async fn json_response_or_missing<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<Option<T>, String> {
    let response = crate::modrinth_api::send_modrinth(request, PLATFORM_UNREACHABLE).await?;
    if matches!(response.status().as_u16(), 404 | 410) {
        return Ok(None);
    }
    json_body(response).await.map(Some)
}

pub(crate) async fn json_body<T: DeserializeOwned>(response: reqwest::Response) -> Result<T, String> {
    if !response.status().is_success() {
        return Err(format!(
            "{PLATFORM_REFUSED}{}）；CurseForge 请求请检查自己的 API Key 和分发权限",
            response.status().as_u16()
        ));
    }
    if response
        .content_length()
        .is_some_and(|n| n > MAX_METADATA as u64)
    {
        return Err("整合包元数据过大".into());
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| PLATFORM_INTERRUPTED)?;
        if bytes.len().saturating_add(chunk.len()) > MAX_METADATA {
            return Err("整合包元数据超过限制".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "整合包平台返回的数据格式无效".into())
}
pub(crate) fn primary(version: &ApiVersion) -> Result<&ApiFile, String> {
    version
        .files
        .iter()
        .find(|f| f.primary)
        .or_else(|| version.files.first())
        .ok_or_else(|| "整合包版本没有下载文件".into())
}

/// The Modrinth API base; tests point it at a local server.
pub(crate) fn modrinth_api() -> String {
    #[cfg(test)]
    if let Some(endpoints) = crate::modrinth_api::test_endpoints() {
        return endpoints.modrinth_api;
    }
    API.to_owned()
}

/// The versions of a Modrinth modpack project (it must be a modpack).
pub(crate) async fn fetch_pack_versions(state: &LauncherState, project_id: &str) -> Result<Vec<ApiVersion>, String> {
    identifier(project_id)?;
    let api = client(state, false)?;
    let base = modrinth_api();
    let project: ApiProject = json_response(api.get(format!("{base}/project/{project_id}"))).await?;
    if project.project_type != "modpack" {
        return Err("所选项目不是整合包".into());
    }
    json_response(
        api.get(format!("{base}/project/{}/version", project.id))
            .query(&[("include_changelog", "false")]),
    )
    .await
}

/// Release files of a modpack project newer than `installed` (all releases
/// when the installed file is gone: the bool), newest first. Up to 10 pages of
/// 50; stops on a short page or one that holds the installed file. Not wrapped
/// in `in_task`: the update check is not a task.
pub(crate) async fn curseforge_pack_versions(
    state: &LauncherState,
    project_id: u64,
    installed: Option<u64>,
) -> Result<(Vec<ModpackVersion>, bool), String> {
    let session = crate::curseforge_packs::CfSession::new(state, None)?;
    let project = crate::curseforge_packs::pack_project(&session, project_id).await.map_err(cf_platform)?;
    if project.class_id != Some(4471) {
        return Err("所选项目不是整合包".into());
    }
    let mut releases = Vec::new();
    let mut current = None;
    for page in 0..10 {
        let mut files = crate::curseforge_packs::pack_files_page(&session, project_id, page * 50).await.map_err(cf_platform)?;
        let short = files.len() < 50;
        if let Some(id) = installed {
            if let Some(position) = files.iter().position(|file| file.id == id) {
                current = Some(files.remove(position));
            }
        }
        releases.extend(files.into_iter().filter(installable));
        if short || current.is_some() {
            break;
        }
    }
    let mut missing = false;
    if let Some(id) = installed {
        if current.is_none() {
            match crate::curseforge_packs::pack_file(&session, project_id, id).await {
                Ok(file) => current = Some(file),
                Err(error) if error == crate::errors::curseforge::NOT_FOUND => missing = true,
                Err(error) => return Err(cf_platform(error)),
            }
        }
    }
    if let Some(current) = current.as_ref() {
        releases.retain(|file| file.id != current.id && crate::curseforge_packs::pack_newer(file, current));
    }
    releases.sort_by(|a, b| {
        if crate::curseforge_packs::pack_newer(a, b) {
            std::cmp::Ordering::Less
        } else if crate::curseforge_packs::pack_newer(b, a) {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    });
    let versions = releases
        .into_iter()
        .map(|file| {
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
            ModpackVersion {
                id: file.id.to_string(),
                name: file.label.clone(),
                version_number: file.label,
                game_versions: file
                    .game_versions
                    .iter()
                    .filter(|tag| tag.starts_with(|c: char| c.is_ascii_digit()))
                    .cloned()
                    .collect(),
                loaders,
                date_published: file.file_date,
                size: file.size,
            }
        })
        .collect();
    Ok((versions, missing))
}

#[tauri::command]
pub async fn list_modpack_versions(state: State<'_, Arc<LauncherState>>, project_id: String) -> crate::errors::AppResult<Vec<ModpackVersion>> {
    let mut versions = fetch_pack_versions(&state, &project_id).await?;
    versions.sort_by(|a, b| b.date_published.cmp(&a.date_published));
    versions
        .into_iter()
        .map(|v| {
            let size = primary(&v)?.size;
            Ok(ModpackVersion {
                id: v.id,
                name: v.name,
                version_number: v.version_number,
                game_versions: v.game_versions,
                loaders: v.loaders,
                date_published: v.date_published,
                size,
            })
        })
        .collect()
}

#[tauri::command]
pub async fn list_curseforge_modpack_versions(
    state: State<'_, Arc<LauncherState>>,
    project_id: String,
) -> crate::errors::AppResult<Vec<ModpackVersion>> {
    let project_id = crate::resource_request::project_id(&project_id)?;
    Ok(curseforge_pack_versions(&state, project_id, None).await?.0)
}
