use crate::{
    game_libraries::{cache_verified_library, client_jar_path, launch_library, native_download},
    instance_guards::require_install_root_stopped,
    launcher_log::{log_optional, progress_optional},
    manifests::manifest, merged_profile::rules_allow, models::*,
    sources::{identity_url, valid_sha1},
    state::LauncherState,
    storage::{safe_join, validate_id},
    verified_downloads::{Download, DownloadPolicy, download_from, ensure_download_with_policy, ensure_json_download_with_source_and_control_resolved, file_valid_with_policy, part_store_for},
    version_profiles::resolve_metadata_resolved,
};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path, sync::atomic::{AtomicU64, AtomicUsize, Ordering}};
use tauri::AppHandle;
use tokio::io::AsyncWriteExt;

pub async fn list_versions(state: &LauncherState) -> Result<Value, String> {
    let data = manifest(state).await?;
    let versions: Vec<Value> = data["versions"]
        .as_array()
        .ok_or("官方版本列表为空")?
        .iter()
        .map(|v| {
            json!({
                "id": v["id"], "type": v["type"], "releaseTime": v["releaseTime"], "url": v["url"]
            })
        })
        .collect();
    Ok(
        json!({ "latestRelease": data["latest"]["release"], "latestSnapshot": data["latest"]["snapshot"], "versions": versions }),
    )
}

pub async fn install(
    state: &LauncherState,
    app: &AppHandle,
    id: &str,
) -> Result<(InstallResult, Value), String> {
    let config = state.snapshot()?.config;
    require_install_root_stopped(state, &config)?;
    let (result, metadata, _) =
        Box::pin(install_with_config(state, Some(app), id, &config, true, &identity_url)).await?;
    Ok((result, metadata))
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct InstallCompletion {
    total: usize,
    total_bytes: u64,
    downloaded: usize,
}

pub(crate) fn report_install_complete(
    app: Option<&AppHandle>,
    state: &LauncherState,
    id: &str,
    completion: &InstallCompletion,
) {
    progress_optional(
        app,
        state,
        id,
        "complete",
        completion.total,
        completion.total,
        completion.total_bytes,
        completion.total_bytes,
        "安装完成，全部资源校验通过",
    );
    if app.is_some() {
        log_optional(
            app,
            state,
            None,
            "info",
            format!(
                "{id} 安装完成：下载 {}，复用 {} 个文件",
                completion.downloaded,
                completion.total - completion.downloaded
            ),
        );
    }
}

pub(crate) async fn install_with_config(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    emit_complete: bool,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<(InstallResult, Value, InstallCompletion), String> {
    let effective = crate::source_select::with_effective_source(state, config).await?;
    let config = &effective;
    install_with_effective_source_resolved_inner(
        state,
        app,
        id,
        config,
        &config.download_source,
        resolver,
        emit_complete,
    )
    .await
}

async fn prepare_client_alias(
    state: &LauncherState,
    root: &Path,
    id: &str,
    client: &Download,
) -> Result<bool, String> {
    use crate::{loader_switch::owned_profile_key, storage::{publish_archive_file, sha256}};
    let policy = DownloadPolicy::Foreground(&state.control);
    let mut alias = Download { path: client_jar_path(root, id, false)?, ..client.clone() };
    if file_valid_with_policy(&alias, policy).await? {
        return Ok(false);
    }
    let exists = alias.path.try_exists().map_err(|error| error.to_string())?;
    let recorded = state.snapshot()?.owned_profiles.get(&owned_profile_key(&alias.path)).cloned();
    let private = if exists {
        let path = alias.path.clone();
        match recorded.as_ref() {
            Some(expected) => {
                let checkpoint = state.control.blocking_checkpoint();
                tokio::task::spawn_blocking(move || crate::storage::sha256_controlled(&path, &checkpoint))
                    .await.map_err(|error| error.to_string())?? != *expected
            }
            None => true,
        }
    } else {
        false
    };
    if private {
        alias.path = client_jar_path(root, id, true)?;
        if alias.path == client.path || file_valid_with_policy(&alias, policy).await? {
            state.control.checkpoint().await?;
            return Ok(true);
        }
    }
    let folder = alias.path.parent().ok_or("版本目录无效")?;
    tokio::fs::create_dir_all(folder).await.map_err(|error| error.to_string())?;
    let staged = folder.join(format!(".launcher-{}.part", uuid::Uuid::new_v4()));
    let mut part = crate::download_io::DownloadPart::create(staged.clone()).map_err(|e| e.to_string())?;
    let mut source = tokio::fs::File::open(&client.path).await.map_err(|e| e.to_string())?;
    crate::download_io::copy_controlled(&state.control, &mut source, part.file()).await?;
    part.file().flush().await.map_err(|e| e.to_string())?;
    if !file_valid_with_policy(&Download { path: staged.clone(), ..client.clone() }, policy).await? {
        return Err("SHA-1 或文件大小校验失败".into());
    }
    let key = owned_profile_key(&alias.path);
    let checkpoint = state.control.blocking_checkpoint();
    let hash = tokio::task::spawn_blocking(move || {
        let hash = crate::storage::sha256_controlled(&staged, &checkpoint)?;
        crate::test_points::at(&alias.path, "client-ready");
        // Once the first rename starts, finish publication and ownership together.
        checkpoint()?;
        if private {
            part.publish(&alias.path).map_err(|e| e.to_string())?;
        } else if !exists {
            part.publish_new(&alias.path).map_err(|e| e.to_string())?;
        } else {
            // Recheck the displaced file so a concurrent edit cannot be lost during publication.
            let previous = staged.with_extension("previous");
            publish_archive_file(&alias.path, &previous).map_err(|e| e.to_string())?;
            let result = if sha256(&previous).is_ok_and(|hash| recorded.as_ref() == Some(&hash)) {
                part.publish_new(&alias.path).map_err(|e| e.to_string())
            } else {
                Err(crate::file_inventory::COPY_CHANGED.to_owned())
            };
            if let Err(error) = result {
                publish_archive_file(&previous, &alias.path).map_err(|e| format!("{}: {e}", previous.display()))?;
                return Err(error);
            }
            let _ = fs::remove_file(previous);
        }
        Ok::<_, String>(hash)
    }).await.map_err(|e| e.to_string())??;
    state.update(|data| {
        data.owned_profiles.insert(key, hash);
        Ok(private)
    })
}

#[cfg(test)]
async fn install_with_effective_source_resolved(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<(InstallResult, Value), String> {
    let (result, metadata, _) = install_with_effective_source_resolved_inner(
        state, app, id, config, source, resolver, true,
    )
    .await?;
    Ok((result, metadata))
}

async fn install_with_effective_source_resolved_inner(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    emit_complete: bool,
) -> Result<(InstallResult, Value, InstallCompletion), String> {
    validate_id(id)?;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let root = root.as_path();
    crate::loader_publication::recover(state, root)?;
    crate::instance_guards::require_version_available(state, root, id)?;
    fs::create_dir_all(root).map_err(|e| e.to_string())?;
    state.control.checkpoint().await?;
    progress_optional(
        app,
        state,
        id,
        "metadata",
        0,
        0,
        0,
        0,
        "解析版本继承链并校验 Mojang 原版元数据",
    );
    if app.is_some() {
        log_optional(
            app,
            state,
            None,
            "info",
            format!("准备安装/修复 {id}；原版及加载器资源分别验证来源与 SHA-1"),
        );
    }
    let mut metadata = resolve_metadata_resolved(state, id, root, source, resolver).await?;
    let client_id = metadata["_launcherClientId"]
        .as_str()
        .unwrap_or(id)
        .to_owned();
    if client_id != id {
        crate::instance_guards::require_version_available(state, root, &client_id)?;
    }
    let mut files = BTreeMap::new();
    let mut client = download_from(
        &metadata["downloads"]["client"],
        root,
        Some(&format!("versions/{client_id}/{client_id}.jar")),
    )?;
    // Only the ownership-checked alias publisher may replace a public client.
    let public_valid = file_valid_with_policy(&client, DownloadPolicy::Foreground(&state.control)).await?;
    let stage;
    if !public_valid {
        client.path = client_jar_path(root, &client_id, true)?;
        if !client.path.try_exists().map_err(|e| e.to_string())? {
            // A normal install should leave only one copy in the version folder.
            stage = crate::staging::StagingDirectory::create(
                crate::storage::runtime_temp_directory(root)?.join(format!("client-{}", uuid::Uuid::new_v4())),
            )?;
            client.path = stage.path().join("client.jar");
        }
        files.insert(client.path.clone(), (client.clone(), None));
    }
    let libraries = safe_join(root, "libraries")?;
    for library in metadata["libraries"]
        .as_array()
        .ok_or("版本未提供依赖库列表")?
    {
        state.control.checkpoint().await?;
        if !rules_allow(library.get("rules")) {
            continue;
        }
        if let Some((file, sidecar)) =
            launch_library(state, library, &libraries, source, resolver).await?
        {
            files.insert(file.path.clone(), (file, sidecar));
        }
        if let Some(file) = native_download(library, &libraries)? {
            files.insert(file.path.clone(), (file, None));
        }
    }
    if !metadata["assetIndex"].is_null() {
        let asset_id = metadata["assetIndex"]["id"]
            .as_str()
            .ok_or("资源索引缺少 ID")?;
        validate_id(asset_id)?;
        let index = download_from(
            &metadata["assetIndex"],
            root,
            Some(&format!("assets/indexes/{asset_id}.json")),
        )?;
        let (assets, _) = ensure_json_download_with_source_and_control_resolved(
            state.client(),
            &index,
            source,
            Some(&state.control),
            resolver,
            |value| {
                let objects = value["objects"].as_object().ok_or("资源索引无效")?;
                for object in objects.values() {
                    if !object["hash"].as_str().is_some_and(valid_sha1) {
                        return Err("资源哈希无效".into());
                    }
                }
                Ok(())
            },
        )
        .await?;
        for (_, object) in assets["objects"].as_object().ok_or("资源索引无效")? {
            let hash = object["hash"]
                .as_str()
                .ok_or("资源缺少 SHA-1")?
                .to_ascii_lowercase();
            if !valid_sha1(&hash) {
                return Err("资源哈希无效".into());
            }
            let prefix = &hash[..2];
            let file = Download {
                path: safe_join(root, &format!("assets/objects/{prefix}/{hash}"))?,
                url: format!("https://resources.download.minecraft.net/{prefix}/{hash}"),
                sha1: hash,
                size: object["size"].as_u64(),
            };
            files.insert(file.path.clone(), (file, None));
        }
    }
    let files: Vec<_> = files.into_values().collect();
    let reused_bytes = if public_valid { client.size.unwrap_or(0) } else { 0 };
    let total = files.len() + usize::from(public_valid);
    let total_bytes = files.iter().filter_map(|(file, _)| file.size).sum::<u64>() + reused_bytes;
    let completed = AtomicUsize::new(usize::from(public_valid));
    let downloaded = AtomicUsize::new(0);
    let completed_bytes = AtomicU64::new(reused_bytes);
    progress_optional(
        app,
        state,
        id,
        "download",
        0,
        total,
        0,
        total_bytes,
        format!("检查并下载 {total} 个文件"),
    );
    stream::iter(files.into_iter().map(|(file, sidecar)| {
        let completed = &completed;
        let downloaded = &downloaded;
        let completed_bytes = &completed_bytes;
        async move {
            let was_downloaded = ensure_download_with_policy(
                state.client(),
                state.mirror_client().map(Some),
                &file,
                source,
                DownloadPolicy::Foreground(&state.control),
                resolver,
                Some(&state.data_dir),
                false,
                part_store_for(state, &file).as_ref(),
            )
            .await?;
            cache_verified_library(sidecar.as_deref(), &file.sha1).await;
            if was_downloaded {
                downloaded.fetch_add(1, Ordering::Relaxed);
            }
            let done = completed.fetch_add(1, Ordering::Relaxed) + 1;
            let bytes = completed_bytes.fetch_add(file.size.unwrap_or(0), Ordering::Relaxed)
                + file.size.unwrap_or(0);
            let report = if emit_complete {
                done == 1 || done % 10 == 0 || done == total
            } else {
                // A launch reports 100% only on its final `complete` stage,
                // after Java is ready.
                done < total && (done == 1 || done % 10 == 0)
            };
            if report {
                progress_optional(
                    app,
                    state,
                    id,
                    "download",
                    done,
                    total,
                    bytes,
                    total_bytes,
                    format!("已校验 {done}/{total} 个文件"),
                );
            }
            Ok::<_, String>(())
        }
    }))
    .buffer_unordered(config.download_concurrency.clamp(1, 16))
    .try_collect::<Vec<_>>()
    .await?;
    state.control.checkpoint().await?;
    let private_base = !public_valid && prepare_client_alias(state, root, &client_id, &client).await?;
    let private = if client_id == id {
        private_base
    } else {
        prepare_client_alias(state, root, id, &client).await?
    };
    metadata["_launcherPrivateClient"] = private.into();
    metadata["_launcherClientId"] = id.into();
    let count = downloaded.load(Ordering::Relaxed);
    let completion = InstallCompletion {
        total,
        total_bytes,
        downloaded: count,
    };
    if emit_complete {
        report_install_complete(app, state, id, &completion);
    }
    Ok((
        InstallResult {
            version_id: id.into(),
            downloaded: count,
            reused: total - count,
        },
        metadata,
        completion,
    ))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod managed_runtime_path_tests;
