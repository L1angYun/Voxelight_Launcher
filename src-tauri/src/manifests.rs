//! The list of official versions, its cache, and which profiles its hashes vouch for.

use crate::{
    merged_profile::supported_main_class, metadata_fetch::fetch_metadata_candidate,
    models::{Instance, Persisted},
    sources::{MANIFEST_URL, MAX_MANIFEST_BYTES, METADATA_TOO_LARGE, UrlCandidate, download_url_candidates, identity_url, parse_json, parse_manifest, parse_manifest_json, valid_sha1, validate_advertised_versions, validate_manifest_entries},
    state::LauncherState,
    storage::{VERSION_PROFILE_BYTES, VERSION_PROFILE_TOO_LARGE, read_local_profile, safe_join, validate_id},
};
use serde_json::Value;
use sha1::Sha1;
use std::{collections::HashMap, fs, path::{Path, PathBuf}};
use sha2::Digest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[cfg(not(test))]
pub(crate) static ACTIVE_DATA_DIR: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

#[cfg(test)]
thread_local! {
    static TEST_ACTIVE_DATA_DIR: std::sync::RwLock<Option<PathBuf>> = const { std::sync::RwLock::new(None) };
}

pub(crate) fn record_data_dir_in(lock: &std::sync::RwLock<Option<PathBuf>>, dir: &Path) {
    if let Ok(guard) = lock.read() {
        if guard.as_deref() == Some(dir) {
            return;
        }
    }
    if let Ok(mut guard) = lock.write() {
        *guard = Some(dir.to_path_buf());
    }
}

pub(crate) fn scan_data_dir_from(
    lock: &std::sync::RwLock<Option<PathBuf>>,
    fallback: impl FnOnce() -> Option<PathBuf>,
) -> Option<PathBuf> {
    let recorded = lock.read().ok().and_then(|guard| guard.clone());
    recorded.or_else(fallback)
}

pub(crate) fn record_active_data_dir(dir: &Path) {
    #[cfg(not(test))]
    record_data_dir_in(&ACTIVE_DATA_DIR, dir);
    #[cfg(test)]
    TEST_ACTIVE_DATA_DIR.with(|lock| record_data_dir_in(lock, dir));
}

pub(crate) fn scan_data_dir() -> Option<PathBuf> {
    #[cfg(not(test))]
    {
        scan_data_dir_from(&ACTIVE_DATA_DIR, || crate::storage::data_directory().ok())
    }
    #[cfg(test)]
    {
        TEST_ACTIVE_DATA_DIR.with(|lock| scan_data_dir_from(lock, || None))
    }
}

#[cfg(test)]
pub(crate) fn clear_test_active_data_dir() {
    TEST_ACTIVE_DATA_DIR.with(|lock| {
        if let Ok(mut guard) = lock.write() {
            *guard = None;
        }
    });
}

pub(crate) fn verified_profile_path(data_dir: &Path, id: &str) -> Result<PathBuf, String> {
    validate_id(id)?;
    safe_join(data_dir, &format!("verified-profiles/versions/{id}/{id}.json"))
}

pub(crate) async fn cache_verified_profile(state: &LauncherState, id: &str, bytes: &[u8]) -> Result<(), String> {
    let path = verified_profile_path(&state.data_dir, id)?;
    if read_version_profile(&path).await.ok().flatten().as_deref() == Some(bytes) {
        return Ok(());
    }
    let parent = path.parent().ok_or("已校验版本缓存目录无效")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|error| format!("无法创建已校验版本缓存目录：{error}"))?;
    let temp = path.with_extension(format!("json-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .await
        .map_err(|error| format!("无法写入已校验版本缓存：{error}"))?;
    file.write_all(bytes)
        .await
        .map_err(|error| format!("无法写入已校验版本缓存：{error}"))?;
    file.sync_all()
        .await
        .map_err(|error| format!("无法同步已校验版本缓存：{error}"))?;
    drop(file);
    if let Err(error) = tokio::fs::rename(&temp, &path).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(format!("无法保存已校验版本缓存：{error}"));
    }
    Ok(())
}

pub(crate) fn read_manifest_cache_sync(data_dir: &Path, name: &str) -> Option<Value> {
    use std::io::Read;
    let file = fs::File::open(data_dir.join(name)).ok()?;
    if file.metadata().ok()?.len() > MAX_MANIFEST_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    if name != manifest_cache_file(false) {
        return parse_manifest(&bytes).ok();
    }
    // Older Mojang caches can pin valid hashes even when an advertised
    // version is missing. Preserve the original schema checks for these pins.
    let value = parse_manifest_json(&bytes).ok()?;
    value["latest"]["release"].as_str()?;
    value["latest"]["snapshot"].as_str()?;
    validate_manifest_entries(&value).ok()?;
    Some(value)
}

pub(crate) fn read_cached_manifests_sync(data_dir: &Path, source: &str) -> Vec<Value> {
    let Ok(candidates) = download_url_candidates(MANIFEST_URL, source) else {
        return Vec::new();
    };
    let mut files = candidates
        .into_iter()
        .map(|candidate| manifest_cache_file(candidate.mirror))
        .collect::<Vec<_>>();
    if source != "official" {
        // Legacy caches have unknown origin and cannot establish an official hash chain.
        files.push("official-version-manifest.json");
    }
    let mut publisher = None;
    let mut manifests = Vec::new();
    for file in files {
        if let Some(value) = read_manifest_cache_sync(data_dir, file) {
            if file == manifest_cache_file(false) {
                publisher = Some(manifests.len());
            }
            manifests.push(value);
        }
    }
    prefer_cached_publisher(&mut manifests, publisher);
    manifests
}

/// Official Minecraft ids already known from the local manifest cache. Used to
/// refuse an instance folder named exactly like another official version: its
/// own profile would stop the inheritance chain at the wrong Minecraft version.
pub(crate) fn cached_official_version_ids(
    state: &LauncherState,
    source: &str,
) -> std::collections::HashSet<String> {
    read_cached_manifests_sync(&state.data_dir, source)
        .iter()
        .filter_map(|manifest| manifest["versions"].as_array())
        .flatten()
        .filter_map(|version| version["id"].as_str())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn check_publisher_digest(pinned: &mut Option<String>, mirror: bool, digest: &str) -> Result<(), String> {
    if pinned.as_ref().is_some_and(|hash| !hash.eq_ignore_ascii_case(digest)) {
        return Err("SHA-1 或文件大小校验失败".into());
    }
    if !mirror {
        *pinned = Some(digest.to_owned());
    }
    Ok(())
}

pub(crate) fn manifest_digest<'a>(manifest: &'a Value, id: &str) -> Option<&'a str> {
    manifest_version(manifest, id).ok()?["sha1"].as_str().filter(|hash| valid_sha1(hash))
}

pub(crate) fn verify_bytes_against_manifests(bytes: &[u8], id: &str, manifests: &[Value]) -> Option<Value> {
    for manifest in manifests {
        if let Ok(version) = manifest_version(manifest, id) {
            if let Ok(metadata) =
                parse_official_metadata(bytes, id, version["sha1"].as_str().unwrap_or(""))
            {
                return Some(metadata);
            }
        }
    }
    None
}

pub(crate) fn verified_cached_profile_with_manifests(
    data_dir: &Path,
    id: &str,
    manifests: &[Value],
) -> Option<Value> {
    let path = verified_profile_path(data_dir, id).ok()?;
    let bytes = read_local_profile(&path, id).ok()?;
    verify_bytes_against_manifests(&bytes, id, manifests)
}

/// The verified official metadata for a manifest-listed version: the local
/// profile when its bytes match the manifest, otherwise launcher's verified
/// copy. Synchronous callers use the same authority as launch.
pub(crate) fn sync_official_profile(
    root: &Path,
    id: &str,
    manifests: &[Value],
    data_dir: Option<&Path>,
) -> Option<Value> {
    if let Ok(path) = safe_join(root, &format!("versions/{id}/{id}.json")) {
        if let Ok(bytes) = read_local_profile(&path, id) {
            if let Some(metadata) = verify_bytes_against_manifests(&bytes, id, manifests) {
                return Some(metadata);
            }
        }
    }
    data_dir.and_then(|dir| verified_cached_profile_with_manifests(dir, id, manifests))
}

/// Returns the exact SHA-1-verified official vanilla JSON bytes for `id` from
/// `.minecraft/versions/<id>/<id>.json` (when verified in place) or Voxelight's
/// own verified copy in `state.data_dir` (when the local file was left alone).
pub(crate) async fn verified_profile_bytes(
    state: &LauncherState,
    root: &Path,
    id: &str,
) -> Result<Vec<u8>, String> {
    validate_id(id)?;
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    let manifests = read_cached_manifests(state, &source).await?;
    let local_path = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    let verified_path = verified_profile_path(&state.data_dir, id)?;
    for path in [&local_path, &verified_path] {
        let Ok(Some(bytes)) = read_version_profile(path).await else {
            continue;
        };
        if verify_bytes_against_manifests(&bytes, id, &manifests).is_some() {
            return Ok(bytes);
        }
    }
    Err(format!("缺少已校验的原版版本元数据文件：{id}"))
}

pub(crate) fn manifest_cache_file(mirror: bool) -> &'static str {
    if mirror {
        "version-manifest-bmclapi.json"
    } else {
        "version-manifest-mojang.json"
    }
}

pub(crate) async fn read_manifest_cache(state: &LauncherState, file: &str) -> Option<Value> {
    let directory = state.data_dir.clone();
    let file = file.to_owned();
    tokio::task::spawn_blocking(move || read_manifest_cache_sync(&directory, &file)).await.ok()?
}

pub(crate) async fn profile_ownership_manifests(state: &LauncherState) -> Vec<Value> {
    let mut manifests = Vec::new();
    for file in [manifest_cache_file(false), manifest_cache_file(true)] {
        if let Some(manifest) = read_manifest_cache(state, file).await {
            manifests.push(manifest);
        }
    }
    manifests
}

pub(crate) async fn cache_manifest(state: &LauncherState, bytes: &[u8], mirror: bool) {
    let cache = state.data_dir.join(manifest_cache_file(mirror));
    let temp = state
        .data_dir
        .join(format!("manifest-{}.tmp", uuid::Uuid::new_v4()));
    if tokio::fs::write(&temp, bytes).await.is_ok() {
        if tokio::fs::rename(&temp, cache).await.is_err() {
            let _ = tokio::fs::remove_file(temp).await;
        }
    }
}

// Older caches can contain two different hashes for the same version.
pub(crate) fn prefer_cached_publisher(manifests: &mut [Value], publisher: Option<usize>) {
    let Some(index) = publisher else { return };
    let (before, rest) = manifests.split_at_mut(index);
    let (official, after) = rest.split_first_mut().unwrap();
    let hashes: HashMap<_, _> = official["versions"].as_array().into_iter().flatten()
        .filter_map(|entry| Some((entry["id"].as_str()?, entry["sha1"].as_str()?))).collect();
    for manifest in before.iter_mut().chain(after) {
        if let Some(entries) = manifest.get_mut("versions").and_then(Value::as_array_mut) {
            entries.retain(|entry| {
                let Some(hash) = entry["id"].as_str().and_then(|id| hashes.get(id)) else { return true };
                entry["sha1"].as_str().is_some_and(|sha| hash.eq_ignore_ascii_case(sha))
            });
        }
    }
}

pub(crate) async fn read_cached_manifests(state: &LauncherState, source: &str) -> Result<Vec<Value>, String> {
    read_cached_manifests_with_origin(state, source).await.map(|(manifests, _)| manifests)
}

pub(crate) async fn cached_catalog(state: &LauncherState, source: &str) -> Result<Option<Value>, String> {
    // A publisher cache usable for pins or a mirror filtered by those pins
    // can lack a selectable latest version.
    Ok(read_cached_manifests(state, source).await?.into_iter()
        .find(|manifest| validate_advertised_versions(manifest).is_ok()))
}

pub(crate) async fn read_cached_manifests_with_origin(state: &LauncherState, source: &str) -> Result<(Vec<Value>, Option<usize>), String> {
    let mut files = download_url_candidates(MANIFEST_URL, source)?
        .into_iter()
        .map(|candidate| manifest_cache_file(candidate.mirror))
        .collect::<Vec<_>>();
    if source != "official" {
        // Legacy caches have unknown origin and cannot establish an official hash chain.
        files.push("official-version-manifest.json");
    }
    let mut manifests = Vec::new();
    let mut publisher = None;
    for file in files {
        if let Some(value) = read_manifest_cache(state, file).await {
            if file == manifest_cache_file(false) {
                publisher = Some(manifests.len());
            }
            manifests.push(value);
        }
    }
    prefer_cached_publisher(&mut manifests, publisher);
    Ok((manifests, publisher))
}

/// An oversized manifest fails validation before there is any JSON to
/// parse. An ordinary network failure leaves the probe verdict intact.
pub(crate) async fn fetch_manifest_candidate(
    state: &LauncherState,
    candidate: &UrlCandidate,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
) -> Result<Result<Vec<u8>, String>, String> {
    let result = fetch_metadata_candidate(state.client()?, &candidate.url, MAX_MANIFEST_BYTES, resolver, control).await?;
    if matches!(&result, Err(error) if error == METADATA_TOO_LARGE) {
        crate::source_select::invalid_manifest(state, candidate.mirror);
    }
    Ok(result)
}

pub(crate) async fn manifest_with_resolver(
    state: &LauncherState,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    let mut errors = Vec::new();
    for candidate in download_url_candidates(MANIFEST_URL, source)? {
        let result = match fetch_manifest_candidate(state, &candidate, resolver, None).await {
            Ok(result) => result,
            // Without a usable client no origin can answer, but the cache still can.
            Err(error) => return cached_catalog(state, source).await?.ok_or(error),
        };
        let error = match result {
            Ok(bytes) => match parse_manifest(&bytes) {
                Ok(value) => {
                    cache_manifest(state, &bytes, candidate.mirror).await;
                    return Ok(value);
                }
                Err(error) => {
                    crate::source_select::invalid_manifest(state, candidate.mirror);
                    error
                }
            },
            Err(error) => error,
        };
        errors.push(format!("{}：{error}", candidate.url));
    }
    cached_catalog(state, source).await?
        .ok_or_else(|| format!("元数据候选均失败：{}", errors.join("；")))
}

pub async fn manifest(state: &LauncherState) -> Result<Value, String> {
    let source = crate::source_select::passive_download_source(state, &state.snapshot()?.config.download_source).await?;
    manifest_with_resolver(state, &source, &identity_url).await
}

pub(crate) fn manifest_version<'a>(manifest: &'a Value, id: &str) -> Result<&'a Value, String> {
    manifest["versions"]
        .as_array()
        .and_then(|versions| versions.iter().find(|v| v["id"].as_str() == Some(id)))
        .ok_or("此版本不在 Mojang 官方原版清单中；第三方安装器暂未迁移".into())
}

pub(crate) fn parse_official_metadata(bytes: &[u8], id: &str, expected: &str) -> Result<Value, String> {
    if !valid_sha1(expected)
        || format!("{:x}", Sha1::digest(bytes)) != expected.to_ascii_lowercase()
    {
        return Err("版本元数据 SHA-1 校验失败".into());
    }
    let metadata = parse_json(bytes)?;
    if metadata["id"].as_str() != Some(id)
        || metadata.get("inheritsFrom").is_some()
        || !supported_main_class(&metadata)
    {
        return Err("当前 Rust 核心只支持官方 Java 原版版本".into());
    }
    Ok(metadata)
}

pub(crate) async fn read_version_profile(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let file = match tokio::fs::File::open(path).await {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取版本元数据失败：{error}")),
    };
    let metadata = file.metadata().await.map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    let mut bytes = Vec::new();
    file.take(VERSION_PROFILE_BYTES + 1)
        .read_to_end(&mut bytes).await
        .map_err(|error| format!("读取版本元数据失败：{error}"))?;
    if bytes.len() as u64 > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    Ok(Some(bytes))
}

/// The game folder whose `versions/` holds this instance's profile. A managed
/// legacy record lives under the active folder; a version instance belongs to
/// the folder it was scanned from.
pub(crate) fn metadata_root(data: &Persisted, instance: Option<&Instance>) -> Result<PathBuf, String> {
    match instance.filter(|instance| !instance.game_folder.trim().is_empty()) {
        Some(instance) => crate::storage::configured_game_root(Path::new(&instance.game_folder)),
        None => crate::storage::configured_game_root(Path::new(&data.config.game_directory)),
    }
}
