//! What a modpack needs to know from CurseForge.

use crate::{
    curseforge_api::{CfFile, Project, Response, api, api_client, api_post, download_url, files_page, in_task, newer, project_page, projects, split_missing_batch, version_label},
    errors::{curseforge::NOT_FOUND, modpacks::{PLATFORM_REFUSED, PLATFORM_UNREACHABLE}},
    managed_pack::MAX_ARCHIVE_BYTES, state::LauncherState,
};
use std::collections::HashMap;

/// A CurseForge API client with the user's key (explicit, else saved, else built in).
pub(crate) struct CfSession {
    pub(crate) client: reqwest::Client,
    pub(crate) key: String,
}

impl CfSession {
    /// No key: the same error text `service_key` returns (it maps to
    /// `auth.serviceKeyMissing`).
    pub(crate) fn new(state: &LauncherState, explicit: Option<&str>) -> Result<Self, String> {
        let key = crate::curseforge_key::effective_cf_key(&state.data_dir, explicit)?
            .ok_or_else(|| "请先在设置中保存你自己申请的 CurseForge API Key；不会使用其它启动器的 Key。".to_string())?;
        Ok(Self { client: api_client(state)?, key })
    }
}

/// What a modpack lock and its update pipeline need from a CurseForge project.
pub(crate) struct PackProject {
    #[cfg(test)]
    pub(crate) id: u64,
    pub(crate) class_id: Option<u64>,
    pub(crate) name: String,
    pub(crate) icon_url: Option<String>,
    /// `project_page()`: an https curseforge.com page.
    pub(crate) page: String,
    /// `allow_mod_distribution != Some(false)`.
    pub(crate) distributable: bool,
}

impl PackProject {
    fn from_project(project: Project) -> Self {
        Self {
            #[cfg(test)]
            id: project.id,
            class_id: project.class_id,
            page: project_page(&project),
            name: project.name,
            icon_url: project.logo.map(|logo| logo.url),
            distributable: project.allow_mod_distribution != Some(false),
        }
    }
}

/// What a modpack lock and its update pipeline need from a CurseForge file.
pub(crate) struct PackFile {
    pub(crate) id: u64,
    pub(crate) project_id: u64,
    pub(crate) file_name: String,
    /// `version_label()`: display name, else file name.
    pub(crate) label: String,
    pub(crate) file_date: String,
    pub(crate) size: u64,
    /// The algo-1 hash when it is 40 hex digits, lowercased.
    pub(crate) sha1: Option<String>,
    pub(crate) game_versions: Vec<String>,
    pub(crate) available: bool,
    /// `release_type == 1 && is_available && !is_server_pack`.
    pub(crate) release: bool,
    /// `download_url` when non-empty and accepted by `download_url()` (the
    /// forgecdn hosts).
    pub(crate) url: Option<String>,
    raw: CfFile,
}

impl PackFile {
    fn from_file(file: CfFile) -> Self {
        let sha1 = file.hashes.iter().find_map(|hash| {
            (hash.algo == 1 && hash.value.len() == 40 && hash.value.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| hash.value.to_ascii_lowercase())
        });
        let url = file
            .download_url
            .as_deref()
            .filter(|value| !value.is_empty())
            .filter(|value| download_url(value).is_ok())
            .map(str::to_owned);
        Self {
            id: file.id,
            project_id: file.mod_id,
            file_name: file.file_name.clone(),
            label: version_label(&file),
            file_date: file.file_date.clone(),
            size: file.file_length,
            sha1,
            game_versions: file.game_versions.clone(),
            available: file.is_available,
            release: file.release_type == 1 && file.is_available && !file.is_server_pack,
            url,
            raw: file,
        }
    }
}

/// `newer(&a.raw, &b.raw)`.
pub(crate) fn pack_newer(a: &PackFile, b: &PackFile) -> bool {
    newer(&a.raw, &b.raw)
}

/// GET `mods/{id}`: the id must match and the game must be Minecraft (432).
pub(crate) async fn pack_project(session: &CfSession, id: u64) -> Result<PackProject, String> {
    let answer: Response<Project> = api(&session.client, &session.key, &format!("mods/{id}"), &[]).await?;
    if answer.data.id != id || answer.data.game_id != 432 {
        return Err("CurseForge 项目身份或游戏不一致".into());
    }
    Ok(PackProject::from_project(answer.data))
}

/// GET `mods/{project}/files/{file}`: id and modId must match.
pub(crate) async fn pack_file(session: &CfSession, project: u64, file: u64) -> Result<PackFile, String> {
    let answer: Response<CfFile> = api(&session.client, &session.key, &format!("mods/{project}/files/{file}"), &[]).await?;
    if answer.data.id != file || answer.data.mod_id != project {
        return Err("CurseForge 文件不属于所选项目".into());
    }
    Ok(PackFile::from_file(answer.data))
}

/// `files_page(.., "", None, offset)`: one page (50) of a project's files,
/// newest first.
pub(crate) async fn pack_files_page(session: &CfSession, project: u64, offset: usize) -> Result<Vec<PackFile>, String> {
    let (files, _) = files_page(&session.client, &session.key, project, "", None, offset).await?;
    Ok(files.into_iter().map(PackFile::from_file).collect())
}

/// POST `mods/files` `{"fileIds": [...]}` 100 ids per request (a checkpoint
/// and `in_task` around each, like `projects`), then `projects(...)` for their
/// modIds. Files or projects CurseForge does not return are left out.
pub(crate) async fn manifest_files(
    state: &LauncherState,
    session: &CfSession,
    file_ids: &[u64],
) -> Result<(HashMap<u64, PackFile>, HashMap<u64, PackProject>), String> {
    let mut ids = file_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut files = HashMap::new();
    let mut pending: Vec<_> = ids.chunks(100).rev().collect();
    while let Some(chunk) = pending.pop() {
        state.control.checkpoint().await?;
        let answer: Response<Vec<CfFile>> = match in_task(
            state,
            api_post(&session.client, &session.key, "mods/files", &serde_json::json!({ "fileIds": chunk })),
        )
        .await
        {
            Ok(answer) => answer,
            Err(error) if error == NOT_FOUND => {
                split_missing_batch(&mut pending, chunk);
                continue;
            }
            Err(error) => return Err(error),
        };
        for file in answer.data {
            if chunk.contains(&file.id) {
                files.insert(file.id, PackFile::from_file(file));
            }
        }
    }
    let project_ids: Vec<u64> = files.values().map(|file| file.project_id).collect();
    let projects = projects(state, &session.client, &session.key, &project_ids).await?;
    Ok((
        files,
        projects
            .into_iter()
            .filter(|(_, project)| project.game_id == 432)
            .map(|(id, project)| (id, PackProject::from_project(project)))
            .collect(),
    ))
}

/// A CurseForge client failure in a modpack flow as the modpack platform's
/// (codes the UI explains: check the network, your own key), a 404 included.
/// `curseforge_pack_file` maps the selected file's 404 to the version mismatch
/// itself. Other texts pass through.
pub(crate) fn cf_platform(error: String) -> String {
    use crate::{
        curseforge_api::CF_HTTP_FAILED,
        errors::curseforge::{CF_RATE_LIMITED, CF_READ_FAILED, CF_REFUSED, CF_UNREACHABLE, NOT_FOUND},
    };
    let refused = |status: &str| format!("{PLATFORM_REFUSED}{status}）；CurseForge 请求请检查自己的 API Key 和分发权限");
    match error.as_str() {
        CF_UNREACHABLE | CF_READ_FAILED => PLATFORM_UNREACHABLE.to_owned(),
        CF_REFUSED => refused("401/403"),
        CF_RATE_LIMITED => refused("429"),
        NOT_FOUND => "discover.projectNotFound".to_owned(),
        other => match other.strip_prefix(CF_HTTP_FAILED).and_then(|rest| rest.strip_suffix('）')) {
            Some(status) => refused(status),
            None => error,
        },
    }
}

/// A file that passes `curseforge_pack_file`'s file checks, so the version list
/// and the update check never offer one it refuses for its own form. Whether
/// the launcher may download it is left to the install (which then lists the
/// page to download it from) and the plan (`PACK_NOT_DOWNLOADABLE`): such a
/// version still exists and is worth showing.
pub(crate) fn installable(file: &crate::curseforge_packs::PackFile) -> bool {
    file.release
        && file.file_name.to_ascii_lowercase().ends_with(".zip")
        && file.sha1.is_some()
        && (1..=MAX_ARCHIVE_BYTES).contains(&file.size)
        && file.label.len() <= 256
}
