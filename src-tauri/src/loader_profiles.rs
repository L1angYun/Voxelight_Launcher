//! Writing the version file of a loader and checking one that is there.

use crate::{
    merged_profile::version_numbers, state::LauncherState,
    storage::{safe_join, validate_id},
    verified_downloads::Download,
};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::Digest;
use std::{fs, io::Read, path::Path};
use tauri::AppHandle;

pub(crate) fn set_library_artifact(library: &mut Value, artifact: Value) -> Result<(), String> {
    let downloads = library.as_object_mut().ok_or("依赖列表无效")?
        .entry("downloads").or_insert_with(|| json!({}));
    downloads.as_object_mut().ok_or("依赖列表无效")?.insert("artifact".into(), artifact);
    Ok(())
}

pub(crate) fn applicable_library_count(profile: &Value) -> usize {
    profile["libraries"].as_array().map_or(0, |libraries| {
        libraries.iter().filter(|library| crate::merged_profile::rules_allow(library.get("rules"))).count()
    })
}

/// Keep sidecar checksums in new profiles so offline launches can verify the libraries.
pub(crate) async fn prepare_profile(
    state: &LauncherState,
    profile: &mut Value,
    libraries: &Path,
    existing_libraries: Option<&Path>,
    mut done: usize,
    total: usize,
    progress: &LibraryProgress<'_>,
) -> Result<Vec<Download>, String> {
    let mut verified = Vec::new();
    let id = profile["id"]
        .as_str()
        .ok_or("加载器配置缺少 ID")?
        .to_owned();
    let values = profile.get_mut("libraries")
        .and_then(Value::as_array_mut)
        .ok_or("加载器配置缺少依赖库数组")?;
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    for library in values {
        state.control.checkpoint().await?;
        if !crate::merged_profile::rules_allow(library.get("rules")) {
            continue;
        }
        let artifact = crate::game_libraries::resolve_library_download(
            state, library, libraries, existing_libraries, "official", &crate::sources::identity_url,
        ).await?;
        let native = crate::game_libraries::native_download(library, libraries)?.map(|file| (file, None));
        for (ordinary, download) in [(true, artifact), (false, native)] {
            let Some((download, sidecar)) = download else { continue };
            let relative = download.path.strip_prefix(libraries)
                .map_err(|_| "加载器依赖路径越界")?
                .to_string_lossy()
                .replace('\\', "/");
            // Only a retained profile can rely on extra libraries outside the stage.
            if let Some(cache) = existing_libraries.filter(|_| !download.path.exists()) {
                let cached = Download { path: safe_join(cache, &relative)?, ..download.clone() };
                if crate::verified_downloads::file_valid(&cached).await? {
                    crate::game_libraries::cache_verified_library(sidecar.as_deref(), &download.sha1).await;
                    continue;
                }
            }
            crate::verified_downloads::ensure_loader_download(state, &download, &source, Some(&state.control)).await?;
            if ordinary {
                crate::game_libraries::cache_verified_library(sidecar.as_deref(), &download.sha1).await;
                let size = fs::metadata(&download.path).map_err(|e| e.to_string())?.len();
                set_library_artifact(library, json!({
                    "path":relative,"url":download.url,"sha1":download.sha1,"size":size
                }))?;
            }
            verified.push(download);
        }
        done += 1;
        progress(&id, done, total);
    }
    Ok(verified)
}

pub(crate) type LibraryProgress<'a> = dyn Fn(&str, usize, usize) + Send + Sync + 'a;

/// Reports library verification as the install's progress in the window.
pub(crate) fn library_progress<'a>(
    app: &'a AppHandle,
    state: &'a LauncherState,
) -> impl Fn(&str, usize, usize) + Send + Sync + 'a {
    move |id, done, total| {
        crate::launcher_log::progress(
            app,
            state,
            id,
            "loader-libraries",
            done,
            total,
            0,
            0,
            format!("验证加载器依赖 {done}/{total}"),
        )
    }
}

pub(crate) fn compatible_loader_profile(existing: &Value, profile: &Value) -> bool {
    let Some(game) = profile["inheritsFrom"].as_str() else { return false };
    if existing["id"] != profile["id"] || existing["mainClass"] != profile["mainClass"]
        || validate_profile(existing, game).is_err()
    {
        return false;
    }

    let metadata = &profile["launcherMetadata"];
    let Some(version) = metadata["loaderVersion"].as_str() else { return false };
    let coordinate = match metadata["loader"].as_str() {
        Some("fabric") => format!("net.fabricmc:fabric-loader:{version}"),
        Some("quilt") => format!("org.quiltmc:quilt-loader:{version}"),
        Some("forge") => format!("net.minecraftforge:forge:{game}-{version}"),
        Some("neoforge") if game == "1.20.1" => format!("net.neoforged:forge:{game}-{version}"),
        Some("neoforge") => format!("net.neoforged:neoforge:{version}"),
        Some("optifine") => format!("optifine:OptiFine:{game}_{version}"),
        _ => return false,
    };
    let Some(libraries) = existing["libraries"].as_array() else { return false };
    if metadata["loader"] == "forge" {
        // Old Forge publishes neither the unclassified jar nor its .sha1 file.
        let embedded = profile["libraries"].as_array().and_then(|entries| entries.iter().find(|entry| {
            entry["name"] == coordinate && entry["downloads"]["artifact"]["url"] == ""
        }));
        if let Some(entry) = embedded {
            let Some(hash) = entry["downloads"]["artifact"]["sha1"].as_str() else { return false };
            return libraries.iter().any(|library| library["name"] == coordinate
                && library["downloads"]["artifact"]["size"] == entry["downloads"]["artifact"]["size"]
                && library["downloads"]["artifact"]["sha1"].as_str().is_some_and(|sha1| sha1.eq_ignore_ascii_case(hash)));
        }
    }
    libraries.iter().any(|library| {
        let Some(name) = library["name"].as_str() else { return false };
        let name = name.strip_suffix("@jar").unwrap_or(name);
        matches!(name.strip_prefix(coordinate.as_str()), Some("" | ":client" | ":universal"))
    })
}

pub(crate) fn existing_loader_profile(root: &Path, profile: &Value) -> Result<Option<Value>, String> {
    let id = profile["id"].as_str().ok_or("加载器版本 ID 缺失")?;
    Ok(loader_destination(root, id)?.filter(|existing| compatible_loader_profile(existing, profile)))
}

// The installer supplies the final id, so check again at publication.
pub(crate) fn loader_destination(root: &Path, id: &str) -> Result<Option<Value>, String> {
    validate_id(id)?;
    let path = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    if !path.is_file() {
        return Ok(None);
    }
    // Oversized or broken profiles must remain repairable by reinstalling.
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Ok(None);
    }
    let existing = crate::sources::parse_json(&bytes).ok().map(crate::merged_profile::normalized);
    if existing.as_ref().is_some_and(crate::merged_profile::is_complete) {
        return Err(format!("{}{id}", crate::errors::PROFILE_CONFLICT_PREFIX));
    }
    Ok(existing)
}

pub(crate) fn check_loader_destination(root: &Path, loader: &str, game: &str, build: &str) -> Result<(), String> {
    let id = match loader {
        "fabric" | "quilt" => format!("{loader}-loader-{build}-{game}"),
        "optifine" => format!("{game}-OptiFine_{build}"),
        "neoforge" if game != "1.20.1" => format!("neoforge-{build}"),
        "forge" | "neoforge" => {
            if loader == "forge" && version_numbers(game) < vec![1, 13] {
                // Legacy Forge installers choose their exact version id. It is
                // checked once the installer declares it, and again at publication.
                return Ok(());
            }
            format!("{game}-forge-{build}")
        }
        _ => return Ok(()),
    };
    loader_destination(root, &id).map(|_| ())
}

pub(crate) fn check_declared_loader_destination(root: &Path, profile: &Value) -> Result<(), String> {
    let id = profile["id"].as_str().ok_or("加载器版本 ID 缺失")?;
    loader_destination(root, id).map(|_| ())
}

pub(crate) async fn prepare_loader_profiles(
    state: &LauncherState,
    root: &Path,
    stage: Option<&Path>,
    profile: &mut Value,
    progress: &LibraryProgress<'_>,
) -> Result<Vec<Download>, String> {
    let libraries = safe_join(stage.unwrap_or(root), "libraries")?;
    let existing = existing_loader_profile(root, profile)?;
    // Both profiles report to the same loader-libraries stage.
    let first = applicable_library_count(profile);
    let total = first + existing.as_ref().map_or(0, applicable_library_count);
    let mut verified = prepare_profile(state, profile, &libraries, None, 0, total, progress).await?;
    if let Some(mut existing) = existing {
        let live = safe_join(root, "libraries")?;
        verified.extend(prepare_profile(
            state, &mut existing, &libraries, stage.map(|_| live.as_path()), first, total, progress,
        ).await?);
    }
    Ok(verified)
}

/// Publish a loader profile at `versions/<id>/<id>.json`. A profile it
/// replaces (possibly another launcher's) is kept in the launcher's data
/// folder, never as a `.json.backup-*` beside the live profile.
pub(crate) fn write_profile(state: &LauncherState, root: &Path, profile: &Value) -> Result<String, String> {
    publish_profile(state, root, &plan_profile(state, root, profile)?)
}

/// Capture the exact bytes that will become the commit point. A compatible
/// profile may keep its custom arguments or need no write at all.
pub(crate) struct ProfilePlan {
    pub(crate) id: String,
    pub(crate) original: Option<String>,
    pub(crate) bytes: Option<Vec<u8>>,
}

pub(crate) fn profile_hash(root: &Path, id: &str) -> Result<Option<String>, String> {
    validate_id(id)?;
    let path = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    if !path.try_exists().map_err(|e| e.to_string())? {
        return Ok(None);
    }
    crate::storage::sha256(&path).map(Some)
}

pub(crate) fn plan_profile(state: &LauncherState, root: &Path, profile: &Value) -> Result<ProfilePlan, String> {
    let id = profile["id"].as_str().ok_or("加载器版本 ID 缺失")?;
    validate_id(id)?;
    crate::instance_guards::require_version_available(state, root, id)?;
    let destination = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    let mut plan = ProfilePlan { id: id.into(), original: profile_hash(root, id)?, bytes: None };
    let mut repaired = None;
    if plan.original.is_some() {
        if let Some(mut existing) = existing_loader_profile(root, profile)? {
            if profile["launcherMetadata"]["loader"] != "optifine" {
                return Ok(plan);
            }
            // Only generated entries must follow the files just published.
            let libraries = existing["libraries"].as_array_mut().ok_or("依赖列表无效")?;
            let mut changed = false;
            for generated in profile["libraries"].as_array().into_iter().flatten() {
                let artifact = &generated["downloads"]["artifact"];
                if artifact["url"] != "" {
                    continue;
                }
                let key = crate::merged_profile::library_key(generated);
                let mut found = false;
                for library in libraries.iter_mut().filter(|entry| crate::merged_profile::library_key(entry) == key) {
                    found = true;
                    if library["name"] != generated["name"] {
                        library["name"] = generated["name"].clone();
                        changed = true;
                    }
                    let saved = &mut library["downloads"]["artifact"];
                    for field in ["path", "sha1", "size", "url"] {
                        if saved[field] != artifact[field] {
                            saved[field] = artifact[field].clone();
                            changed = true;
                        }
                    }
                }
                if !found {
                    libraries.push(generated.clone());
                    changed = true;
                }
            }
            if !changed {
                return Ok(plan);
            }
            repaired = Some(existing);
        } else {
            let data = state.snapshot()?;
            // Reuse and compatible artifact repairs preserve the parent.
            // An incompatible replacement could strand a parked descendant.
            let pending = crate::instance_guards::pending_version_profiles(state, &data, root)?;
            if !pending.is_empty() {
                let parked: Vec<_> = pending.iter().map(|(name, _)| name.clone()).collect();
                let affected = crate::instance_records::version_dependants_including(root, id, pending)?;
                if affected.iter().any(|name| parked.contains(name)) {
                    return Err(crate::errors::RESTORE_PENDING.into());
                }
            }
            // Ownership is keyed by path. A rediscovered pack can have
            // moved to another game root with its receipt still intact.
            let registered = data.instances.iter().any(|record| {
                crate::models::matches_version_folder(record, &root.to_string_lossy(), id)
            });
            if registered && (data.owned_profiles.contains_key(&crate::loader_switch::owned_profile_key(&destination))
                || destination.with_file_name(crate::pack_lock::LOCK).try_exists().map_err(|e| e.to_string())?)
            {
                return Err(format!("{}{id}", crate::errors::PROFILE_CONFLICT_PREFIX));
            }
        }
    }
    plan.bytes = Some(serde_json::to_vec_pretty(repaired.as_ref().unwrap_or(profile)).map_err(|e| e.to_string())?);
    Ok(plan)
}

pub(crate) fn publish_profile(state: &LauncherState, root: &Path, plan: &ProfilePlan) -> Result<String, String> {
    use std::io::Write;
    let id = &plan.id;
    crate::instance_guards::require_version_available(state, root, id)?;
    let destination = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    let check = || {
        if profile_hash(root, id)? != plan.original {
            return Err(crate::errors::STORAGE_STATE_CHANGED.to_owned());
        }
        Ok(())
    };
    check()?;
    let Some(bytes) = &plan.bytes else { return Ok(id.clone()) };
    fs::create_dir_all(destination.parent().ok_or("版本路径无效")?).map_err(|e| e.to_string())?;
    if plan.original.is_some() {
        crate::instance_profiles::keep_profile_backup(
            &state.data_dir,
            id,
            &uuid::Uuid::new_v4().to_string(),
            &destination,
        )
        .map_err(|e| format!("备份现有加载器配置失败：{e}"))?;
    }
    let temporary = destination.with_extension(format!("json-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::File::create_new(&temporary).map_err(|e| e.to_string())?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.map_err(|e| e.to_string()).and_then(|()| {
        check()?;
        if plan.original.is_some() {
            fs::rename(&temporary, &destination)
        } else {
            crate::storage::publish_archive_file(&temporary, &destination)
        }.map_err(|e| e.to_string())
    });
    if let Err(error) = result {
        let _ = fs::remove_file(temporary);
        return Err(error);
    }
    Ok(id.clone())
}

pub(crate) fn validate_profile(profile: &Value, game_version: &str) -> Result<(), String> {
    validate_id(profile["id"].as_str().ok_or("加载器 profile 缺少 ID")?)?;
    if profile["inheritsFrom"].as_str() != Some(game_version) {
        return Err("加载器 profile 的原版依赖与所选版本不一致".into());
    }
    let main_class = profile["mainClass"]
        .as_str()
        .ok_or("加载器 profile 缺少主类")?;
    if main_class.is_empty()
        || main_class
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || "._$".contains(c)))
    {
        return Err("加载器主类格式无效".into());
    }
    let libraries = profile["libraries"].as_array().ok_or("加载器未提供依赖列表")?;
    for library in libraries {
        if !library.is_object()
            || library.get("name").is_some_and(|name| !name.is_string())
            || (library["name"].as_str().unwrap_or("").is_empty()
                && library["downloads"]["artifact"]["path"].as_str().unwrap_or("").is_empty())
            || library.get("natives").is_some_and(|value| !value.is_object())
        {
            return Err("依赖列表无效".into());
        }
        if let Some(downloads) = library.get("downloads") {
            let downloads = downloads.as_object().ok_or("依赖列表无效")?;
            if downloads.get("artifact").is_some_and(|artifact| !artifact.is_object())
                || downloads.get("classifiers").is_some_and(|entries| {
                    !entries.as_object().is_some_and(|entries| entries.values().all(Value::is_object))
                })
            {
                return Err("依赖列表无效".into());
            }
        }
    }
    Ok(())
}

pub(crate) async fn controlled_loader_fetch<T>(
    control: &crate::downloads::DownloadControl,
    request: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    control.checkpoint().await?;
    crate::download_io::cancellable(Some(control), request).await?
}

pub(crate) fn sha1_file(path: &Path) -> Result<String, String> {
    let mut input = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha1::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// A library produced by the loader installer itself. An empty URL is the
/// generated-file marker: prepare_profile verifies the existing SHA-1 and size
/// and must not try to fetch a sidecar or file for it.
pub(crate) fn generated_artifact(path: &Path, libraries: &Path) -> Result<Value, String> {
    let relative = path
        .strip_prefix(libraries)
        .map_err(|_| "加载器生成文件不在暂存依赖目录中")?
        .to_string_lossy()
        .replace('\\', "/");
    if relative.is_empty() {
        return Err("加载器生成文件路径无效".into());
    }
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size == 0 {
        return Err("加载器生成文件为空".into());
    }
    Ok(json!({
        "path": relative,
        "sha1": sha1_file(path)?,
        "size": size,
        "url": ""
    }))
}
