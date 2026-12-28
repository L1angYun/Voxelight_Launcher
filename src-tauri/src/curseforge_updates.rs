//! Finding newer CurseForge files by the fingerprints of the installed ones.

use crate::{
    curseforge::{ResourceUpdate, check_dependencies, get_pinned_file, replace_with_file},
    curseforge_api::{api_client, class_id, compatible, in_task, is_restricted_file, newest_release, project_page, projects, service_key, version_label},
    curseforge_identity::{candidate_names, identify, local_files},
    errors::{AppResult, curseforge::NOT_FOUND},
    resource_catalog::ResourceInstall, resource_request::ResourceKind, state::LauncherState,
    storage::{safe_join, validate_id},
};
use std::{collections::HashSet, path::Path, sync::Arc};

/// Update rows for the CurseForge files in `directory` that Modrinth did not
/// identify (`skip`). Without a CurseForge key nothing is checked and the
/// second value is true. The third flags a project that exceeded the page
/// limit. Only releases are offered; a file whose author forbids third-party downloads becomes a
/// manual-download row.
pub(crate) async fn curseforge_updates(
    state: &LauncherState,
    directory: &Path,
    minecraft: &str,
    loader: Option<&str>,
    kind: ResourceKind,
    resource_type: &str,
    skip: &HashSet<String>,
) -> Result<(Vec<ResourceUpdate>, bool, bool), String> {
    let Some(key) = crate::curseforge_key::effective_cf_key(&state.data_dir, None)? else {
        return Ok((Vec::new(), true, false));
    };
    let names = candidate_names(directory, kind, skip);
    if names.is_empty() {
        return Ok((Vec::new(), false, false));
    }
    let class = class_id(resource_type)?;
    let client = api_client(state)?;
    let locals = local_files(state, directory, names).await?;
    state.control.checkpoint().await?;
    let identified = in_task(state, identify(&client, &key, &locals)).await?;
    let ids: Vec<u64> = identified.values().map(|(id, _)| *id).collect();
    let projects = projects(state, &client, &key, &ids).await?;
    let mut names: Vec<_> = identified.keys().cloned().collect();
    names.sort();
    let mut rows = Vec::new();
    let mut incomplete = false;
    for name in names {
        state.control.checkpoint().await?;
        let (mod_id, current) = &identified[&name];
        // A project CurseForge no longer returns is skipped, not an error.
        let Some(project) = projects.get(mod_id) else { continue };
        if project.game_id != 432 || project.class_id != Some(class) {
            continue;
        }
        let newest = match newest_release(state, &client, &key, *mod_id, minecraft, loader, Some(current)).await {
            Ok(Some(newest)) => newest,
            Ok(None) => continue,
            Err(error) if error == NOT_FOUND => continue,
            Err(error) if error == crate::errors::resources::VERSION_PAGE_LIMIT => {
                incomplete = true;
                continue;
            }
            Err(error) => return Err(error),
        };
        // No usable download (forbidden, missing or not the official CDN): the
        // user downloads it from the project page.
        let manual_only = is_restricted_file(project, &newest);
        rows.push(ResourceUpdate {
            file_name: name.clone(),
            name: project.name.clone(),
            current_version: version_label(current),
            new_version: version_label(&newest),
            project_id: mod_id.to_string(),
            new_version_id: newest.id.to_string(),
            enabled: locals.iter().any(|local| local.name == name && local.enabled),
            source: "curseforge".into(),
            new_file_id: Some(newest.id),
            manual_only,
            project_url: manual_only.then(|| project_page(project)),
        });
    }
    Ok((rows, false, incomplete))
}

/// Updates one identified CurseForge file to `new_file_id` through the
/// journaled replace; a disabled file stays disabled. The current file must
/// still be the one CurseForge identifies; the new one must belong to the same
/// mod, pass the same checks as a pinned install and fit the instance.
pub(crate) async fn update_one<'a>(
    state: &Arc<LauncherState>,
    target: impl Into<crate::resource_transactions::InstallTarget<'a>>,
    minecraft: &str,
    loader: Option<&str>,
    detected: Option<&str>,
    kind: ResourceKind,
    resource_type: &str,
    file_name: &str,
    new_file_id: u64,
    live_game: Option<&Path>,
) -> AppResult<ResourceInstall> {
    validate_id(file_name)?;
    if !(1..=u64::from(u32::MAX)).contains(&new_file_id) {
        return Err("CurseForge 文件标识无效".into());
    }
    let target = target.into();
    let directory = target.path;
    crate::resource_transactions::require_no_pending(directory)?;
    if !safe_join(directory, file_name)?.is_file() {
        return Err("待更新资源不存在".into());
    }
    let key = service_key(state)?;
    let client = api_client(state)?;
    let (_, enabled) = crate::resource_request::resource_file_name(file_name);
    let locals = local_files(state, directory, vec![(file_name.to_owned(), enabled)]).await?;
    let identified = in_task(state, identify(&client, &key, &locals)).await?;
    let (mod_id, current) = identified
        .get(file_name)
        .cloned()
        .ok_or("无法确认此文件的 CurseForge 身份，未知资源不会被自动替换")?;
    let (project, file) = state.control
        .during_cancellable_io(get_pinned_file(&client, &key, &mod_id.to_string(), resource_type, new_file_id, kind))
        .await??;
    if file.id == current.id {
        return Err("资源已是选定版本".into());
    }
    if !crate::modrinth_api::published_later(&file.file_date, &current.file_date) {
        return Err(crate::errors::RESOURCE_NOT_NEWER.into());
    }
    if !compatible(&file, minecraft, loader) {
        return Err(crate::errors::resources::no_compatible_version(minecraft, loader));
    }
    let game_dir = directory.parent().ok_or("目标游戏目录无效")?;
    let kept = check_dependencies(state, &client, &key, &file, game_dir, minecraft, detected, live_game).await?;
    let local = locals.first().ok_or("待更新资源不存在")?;
    let mut install = replace_with_file(state, target, kind, &project, &file, local, enabled).await?;
    install.kept_files = kept;
    Ok(install)
}

/// The readable label of the CurseForge file an update will install. The local
/// file is identified the same way as an update check, and the new file must
/// belong to that project exactly as `update_one` requires.
pub(crate) async fn update_file_label(
    state: &LauncherState,
    directory: &Path,
    file_name: &str,
    resource_type: &str,
    new_file_id: u64,
) -> Result<String, String> {
    validate_id(file_name)?;
    if !(1..=u64::from(u32::MAX)).contains(&new_file_id) {
        return Err("CurseForge 文件标识无效".into());
    }
    let kind = ResourceKind::parse(resource_type)?;
    let key = service_key(state)?;
    let client = api_client(state)?;
    let (_, enabled) = crate::resource_request::resource_file_name(file_name);
    let locals = local_files(state, directory, vec![(file_name.to_owned(), enabled)]).await?;
    let identified = identify(&client, &key, &locals).await?;
    let (mod_id, _) = identified
        .get(file_name)
        .ok_or("无法确认此文件的 CurseForge 身份，未知资源不会被自动替换")?;
    let (_project, file) =
        get_pinned_file(&client, &key, &mod_id.to_string(), resource_type, new_file_id, kind)
            .await
            .map_err(|error| error.detail.unwrap_or(error.code))?;
    Ok(version_label(&file))
}
