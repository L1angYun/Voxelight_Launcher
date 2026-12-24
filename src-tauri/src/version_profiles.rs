//! The profile of a version together with what it inherits, read from disk or fetched and checked.

use crate::{
    game_libraries::client_jar_path,
    manifests::{cache_manifest, cache_verified_profile, cached_catalog, check_publisher_digest, fetch_manifest_candidate, manifest_digest, manifest_version, manifest_with_resolver, parse_official_metadata, profile_ownership_manifests, read_cached_manifests, read_cached_manifests_sync, read_cached_manifests_with_origin, read_version_profile, record_active_data_dir, verified_cached_profile_with_manifests, verified_profile_path, verify_bytes_against_manifests},
    merged_profile::{merge_chain, required_java_major, supported_main_class, valid_main_class},
    metadata_fetch::fetch_bytes_candidates_resolved,
    sources::{MANIFEST_URL, download_url_candidates, identity_url, parse_json, validate_advertised_versions, validate_manifest},
    state::LauncherState,
    storage::{VERSION_PROFILE_TOO_LARGE, read_local_profile, safe_join, validate_id},
};
use serde_json::Value;
use std::{collections::HashSet, fs, path::Path};
use tokio::io::AsyncWriteExt;

#[cfg(test)]
pub(crate) fn resolve_local_metadata(root: &Path, id: &str) -> Result<Value, String> {
    resolve_local_chain(root, id, None, &[]).map_err(LocalResolveError::into_message)
}

/// The Java major that starting `id` from `root` would choose from local
/// profiles, using the same rule as `java_constraint`. `None` means no readable
/// profile is known here, so the runtime sweep must keep every runtime rather
/// than guess.
pub(crate) fn local_profile_java_major(
    root: &Path,
    id: &str,
    data_dir: Option<&Path>,
    source: &str,
) -> Option<u32> {
    let manifests = data_dir
        .map(|dir| read_cached_manifests_sync(dir, source))
        .unwrap_or_default();
    let metadata = resolve_local_chain(root, id, data_dir, &manifests).ok()?;
    Some(required_java_major(&metadata))
}

/// Why the local resolver could not build a version's metadata. The scan must
/// tell an absent inherited base (repairable: launch preparation installs an
/// official base) from a profile it cannot read or trust.
#[derive(Debug)]
pub(crate) enum LocalResolveError {
    /// The profile of a version the scanned folder inherits does not exist.
    BaseMissing(String),
    Other(String),
}

impl LocalResolveError {
    #[cfg(test)]
    fn into_message(self) -> String {
        match self {
            Self::BaseMissing(base) => format!("缺少继承版本 {base}，请先安装原版"),
            Self::Other(message) => message,
        }
    }
}

impl From<String> for LocalResolveError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for LocalResolveError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

pub(crate) struct LocalResolution {
    pub(crate) metadata: Value,
    pub(crate) unverified_official: bool,
    pub(crate) loader: String,
    pub(crate) loader_version: String,
    pub(crate) effective_loader: Option<(String, String, bool)>,
}

pub(crate) fn resolve_local_chain(
    root: &Path,
    id: &str,
    data_dir: Option<&Path>,
    manifests: &[Value],
) -> Result<Value, LocalResolveError> {
    resolve_local_chain_owned(root, id, data_dir, manifests, None)
        .map(|resolution| resolution.metadata)
}

pub(crate) fn resolve_local_chain_owned(
    root: &Path,
    id: &str,
    data_dir: Option<&Path>,
    manifests: &[Value],
    owned_profiles: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<LocalResolution, LocalResolveError> {
    let mut chain = Vec::new();
    let mut minecraft = None;
    let mut visited = HashSet::new();
    let mut current = id.to_owned();
    let mut loader = None;
    let mut build = None;
    let mut parent_loader = None;
    let mut parent_build = None;
    let mut own_loader = None;
    let mut has_parent = false;
    let mut first = true;
    let mut unverified_official = false;
    loop {
        validate_id(&current)?;
        if chain.len() >= 16 || !visited.insert(current.clone()) {
            return Err("版本继承循环或超过 16 层".into());
        }
        let path = safe_join(root, &format!("versions/{current}/{current}.json"))?;
        let local_bytes = read_local_profile(&path, &current);
        let owned = owned_profiles.is_some_and(|owned| {
            local_bytes.as_deref().is_ok_and(|bytes| {
                crate::instance_records::profile_hash_matches(owned, &path, bytes)
            })
        });
        if matches!(&local_bytes, Err(error) if error == VERSION_PROFILE_TOO_LARGE) {
            return Err(VERSION_PROFILE_TOO_LARGE.into());
        }
        let local = local_bytes
            .as_deref()
            .ok()
            .and_then(|bytes| parse_json(bytes).ok())
            .map(crate::merged_profile::normalized);
        // An official vanilla id listed in an allowed manifest is always a
        // terminal vanilla profile; ignore any local inheritsFrom/jar fields.
        let listed_in_manifest = manifests
            .iter()
            .any(|manifest| manifest_version(manifest, &current).is_ok());
        let parent = if listed_in_manifest {
            None
        } else {
            local
                .as_ref()
                .and_then(|metadata| crate::merged_profile::parent(metadata, &current))
                .map(str::to_owned)
        };
        if parent.is_none() {
            if let Some(verified) = local_bytes
                .as_deref()
                .ok()
                .and_then(|bytes| verify_bytes_against_manifests(bytes, &current, manifests))
                .or_else(|| {
                    data_dir.and_then(|dir| {
                        verified_cached_profile_with_manifests(dir, &current, manifests)
                    })
                })
            {
                chain.push(verified);
                break;
            }
            // Scanning can describe a broken official profile. A shortcut
            // must not rely on its unverified features.
            unverified_official = listed_in_manifest;
        }
        let metadata = match local {
            Some(metadata) => metadata,
            None => {
                // Only an inherited version can be "missing": the scanned
                // folder's own profile was just found.
                if !chain.is_empty()
                    && matches!(
                        fs::symlink_metadata(&path),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound
                    )
                {
                    return Err(LocalResolveError::BaseMissing(current));
                }
                parse_json(&local_bytes?)?
            }
        };
        if metadata["id"].as_str() != Some(current.as_str())
            && (listed_in_manifest || !local_profile_matches(&metadata, root, &current)
                || metadata["id"].as_str().is_some_and(|id| manifests.iter().any(|m| manifest_version(m, id).is_ok())))
        {
            return Err(format!("版本目录与元数据 ID 不匹配：{current}").into());
        }
        if parent.is_none() && !listed_in_manifest {
            minecraft = crate::merged_profile::minecraft_version(&metadata);
        }
        if parent.is_none() && minecraft.is_none() && !supported_main_class(&metadata) {
            // Only a version that would be refused pays for opening its JAR.
            if !listed_in_manifest {
                minecraft = crate::merged_profile::client_version(
                    &metadata,
                    &client_jar_path(root, &current, false)?,
                );
            }
            let trusted_owned = parent.is_none()
                && !listed_in_manifest
                && owned
                && crate::merged_profile::is_complete(&metadata)
                && local_profile_matches(&metadata, root, &current)
                && valid_main_class(&metadata);
            if minecraft.is_none() && !trusted_owned {
                return Err("独立第三方版本缺少可验证的原版继承关系".into());
            }
        }
        if !listed_in_manifest {
            if first {
                own_loader = crate::version_context::profile_loader(&metadata);
                has_parent = parent.is_some();
            }
            crate::version_context::apply_profile_loader(&metadata, &mut loader, &mut build);
            if !first {
                crate::version_context::apply_profile_loader(&metadata, &mut parent_loader, &mut parent_build);
            }
        }
        first = false;
        chain.push(metadata);
        if let Some(parent) = parent {
            current = parent;
        } else {
            break;
        }
    }
    let metadata = merge_chain(chain, minecraft)?;
    let base = metadata["_launcherBaseId"].as_str().unwrap_or(id).to_owned();
    let strip = |build: Option<String>| {
        let build = build.unwrap_or_default();
        build.strip_prefix(&format!("{base}-")).unwrap_or(&build).to_owned()
    };
    let loader = loader.unwrap_or_else(|| "vanilla".into());
    let loader_version = strip(build);
    let effective_loader = if has_parent {
        let parent_loader = parent_loader.unwrap_or_else(|| "vanilla".into());
        let parent_build = strip(parent_build);
        match own_loader {
            Some((kind, version)) => {
                let version = version.strip_prefix(&format!("{base}-")).unwrap_or(&version).to_owned();
                if parent_loader == "vanilla" && !version.is_empty() {
                    Some((kind.to_owned(), version, true))
                } else if kind != parent_loader || (!version.is_empty() && version != parent_build) {
                    None
                } else {
                    Some((parent_loader, parent_build, false))
                }
            }
            None => Some((parent_loader, parent_build, false)),
        }
    } else {
        None
    };
    Ok(LocalResolution { metadata, unverified_official, loader, loader_version, effective_loader })
}

pub(crate) fn local_profile_matches(profile: &Value, root: &Path, folder: &str) -> bool {
    profile["id"].as_str().is_some_and(|id| crate::models::same_version_folder(root, id, folder))
}

pub(crate) async fn resolve_metadata(
    state: &LauncherState,
    id: &str,
    root: &Path,
) -> Result<Value, String> {
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    resolve_metadata_with_source(state, id, root, &source).await
}

pub(crate) async fn resolve_metadata_with_source(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
) -> Result<Value, String> {
    resolve_metadata_resolved(state, id, root, source, &identity_url).await
}

pub(crate) async fn resolve_metadata_resolved(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    resolve_metadata_at_roots(state, id, root, None, source, resolver).await
}

pub(crate) async fn is_official_id_in_allowed_manifests(
    state: &LauncherState,
    id: &str,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
    prefetched: &mut Option<Vec<(bool, Vec<u8>, Value)>>,
) -> Result<bool, String> {
    let cached = read_cached_manifests(state, source).await?;
    if cached
        .iter()
        .any(|manifest| manifest_version(manifest, id).is_ok())
    {
        return Ok(true);
    }
    if cached.iter().any(|manifest| validate_advertised_versions(manifest).is_ok()) {
        return Ok(false);
    }
    if prefetched.is_none() {
        let mut fetched = Vec::new();
        for candidate in download_url_candidates(MANIFEST_URL, source)? {
            let Ok(bytes) = fetch_manifest_candidate(state, &candidate, resolver, control).await? else {
                continue;
            };
            let Ok(manifest) = parse_json(&bytes) else {
                crate::source_select::invalid_manifest(state, candidate.mirror);
                continue;
            };
            let valid = validate_manifest(&manifest).is_ok();
            if !valid {
                crate::source_select::invalid_manifest(state, candidate.mirror);
                if candidate.mirror {
                    continue;
                }
            }
            // Keep publisher hashes for the terminal parent even if another entry is malformed.
            let listed = valid && manifest_version(&manifest, id).is_ok();
            fetched.push((candidate.mirror, bytes, manifest));
            if listed {
                break;
            }
        }
        *prefetched = Some(fetched);
    }
    Ok(prefetched.as_deref().is_some_and(|list| {
        list.iter()
            .any(|(_, _, manifest)| manifest_digest(manifest, id).is_some())
    }))
}

pub(crate) async fn resolve_metadata_at_roots(
    state: &LauncherState,
    id: &str,
    root: &Path,
    preview_cache: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    let mut chain = Vec::new();
    let mut visited = HashSet::new();
    let mut current = id.to_owned();
    let mut minecraft = None;
    let mut prefetched_manifests: Option<Vec<(bool, Vec<u8>, Value)>> = None;
    let owned_profiles = state
        .snapshot()
        .map(|data| data.owned_profiles)
        .unwrap_or_default();
    loop {
        validate_id(&current)?;
        if chain.len() >= 16 || !visited.insert(current.clone()) {
            return Err("版本继承循环或超过 16 层".into());
        }
        let path = safe_join(root, &format!("versions/{current}/{current}.json"))?;
        let bytes = read_version_profile(&path).await?;
        let local = match bytes.as_deref().map(parse_json) {
            Some(Ok(metadata)) => Some(crate::merged_profile::normalized(metadata)),
            Some(Err(_)) if known_loader_profile(state, &current)? => {
                return Err(format!(
                    "{}{current}",
                    crate::errors::LOADER_REINSTALL_PREFIX
                ));
            }
            // A corrupt vanilla profile is classified only against the verified
            // metadata at the terminal owner, and must not be replaced by name alone.
            Some(Err(_)) | None => None,
        };
        // A case rename must never turn a publisher id into a custom loader.
        if let Some(declared) = local.as_ref().and_then(|profile| profile["id"].as_str())
            .filter(|id| *id != current && crate::models::same_version_folder(root, id, &current))
        {
            if is_official_id_in_allowed_manifests(
                state, declared, source, resolver, preview_cache.is_none().then_some(&state.control),
                &mut prefetched_manifests,
            ).await? {
                return Err(format!("版本目录与元数据 ID 不匹配：{current}"));
            }
        }
        let local_parent = local
            .as_ref()
            .and_then(|metadata| crate::merged_profile::parent(metadata, &current))
            .map(str::to_owned);
        // Never allow a tampered vanilla JSON (adding inheritsFrom/jar) to pose
        // as a loader child and inject arguments, mainClass, logging, or libraries.
        let names_parent = local_parent.is_some();
        let parent = match local_parent {
            Some(parent)
                if !is_official_id_in_allowed_manifests(
                    state,
                    &current,
                    source,
                    resolver,
                    preview_cache.is_none().then_some(&state.control),
                    &mut prefetched_manifests,
                )
                .await? =>
            {
                Some(parent)
            }
            _ => None,
        };
        // A recorded hash never stands in for Mojang's: an id listed in an
        // allowed manifest is always verified against its manifest entry, so a
        // profile Voxelight once wrote over an official one is replaced, not
        // trusted. A refused parent above already proved the id is listed.
        let trusted_owned = parent.is_none()
            && !names_parent
            && bytes.as_deref().is_some_and(|bytes| {
                crate::instance_records::profile_hash_matches(&owned_profiles, &path, bytes)
            })
            && !read_cached_manifests(state, source)
                .await?
                .iter()
                .chain(prefetched_manifests.iter().flatten().map(|(_, _, manifest)| manifest))
                .any(|manifest| manifest_version(manifest, &current).is_ok());
        if let Some(parent) = parent {
            let metadata = local.ok_or("继承元数据丢失")?;
            if !local_profile_matches(&metadata, root, &current)
                || (metadata.get("mainClass").is_some() && !valid_main_class(&metadata))
            {
                if known_loader_profile(state, &current)? {
                    return Err(format!(
                        "{}{current}",
                        crate::errors::LOADER_REINSTALL_PREFIX
                    ));
                }
                return Err("第三方版本 ID 或主类格式无效".into());
            }
            chain.push(metadata);
            current = parent;
        } else if let Some((profile, base)) = complete_profile(
            state,
            local.clone().filter(|_| !names_parent),
            root,
            &current,
            source,
            resolver,
            preview_cache.is_none().then_some(&state.control),
            &mut prefetched_manifests,
        )
        .await
        // A copy we wrote starts as it is when nothing says what it contains.
        .or_else(|error| if trusted_owned { Ok(None) } else { Err(error) })?
        {
            // The folder belongs to another launcher and has no vanilla
            // version beside it, so Mojang's profile of the version it
            // contains is kept in the launcher's own cache.
            let cache = match preview_cache {
                Some(cache) => cache.to_path_buf(),
                None => safe_join(&state.data_dir, "verified-profiles")?,
            };
            let official = official_metadata_at_paths_with_prefetched(
                state,
                &base,
                &cache,
                Some(root),
                source,
                resolver,
                prefetched_manifests.as_deref(),
                preview_cache.is_none().then_some(current.as_str()),
            )
            .await?;
            chain.push(crate::merged_profile::with_official(profile, &official));
            minecraft = Some(base);
            break;
        } else if trusted_owned {
            // Voxelight wrote this profile itself (its hash is recorded), so a
            // named instance profile is trusted without a Mojang manifest entry.
            let metadata = local.ok_or("实例版本配置缺失")?;
            if !local_profile_matches(&metadata, root, &current)
                || (metadata.get("mainClass").is_some() && !valid_main_class(&metadata))
            {
                return Err("实例版本配置无效".into());
            }
            minecraft = crate::merged_profile::minecraft_version(&metadata);
            chain.push(crate::merged_profile::with_newest_libraries(metadata));
            break;
        } else {
            // A mod loader's JSON is custom metadata; only this terminal parent is
            // fetched/checked against the vanilla manifest and its entry SHA-1.
            let leaf = if let Some(cache) = preview_cache {
                official_metadata_at_paths_with_prefetched(
                    state,
                    &current,
                    cache,
                    Some(root),
                    source,
                    resolver,
                    prefetched_manifests.as_deref(),
                    None,
                )
                .await?
            } else {
                official_metadata_at_paths_with_prefetched(
                    state,
                    &current,
                    root,
                    None,
                    source,
                    resolver,
                    prefetched_manifests.as_deref(),
                    None,
                )
                .await?
            };
            chain.push(leaf);
            break;
        }
    }
    merge_chain(chain, minecraft)
}

/// A complete profile that is launched as it is, with the Minecraft version it
/// contains. An id in Mojang's list never counts as one: that profile is
/// always verified against the list instead.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn complete_profile(
    state: &LauncherState,
    local: Option<Value>,
    root: &Path,
    id: &str,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    control: Option<&crate::downloads::DownloadControl>,
    prefetched: &mut Option<Vec<(bool, Vec<u8>, Value)>>,
) -> Result<Option<(Value, String)>, String> {
    let Some(profile) = local.filter(|profile| {
        crate::merged_profile::is_complete(profile)
            && local_profile_matches(profile, root, id)
            && valid_main_class(profile)
    }) else {
        return Ok(None);
    };
    if is_official_id_in_allowed_manifests(state, id, source, resolver, control, prefetched).await? {
        return Ok(None);
    }
    let client = client_jar_path(root, id, false)?;
    tokio::task::spawn_blocking(move || {
        let base = crate::merged_profile::minecraft_version(&profile)
            .or_else(|| crate::merged_profile::client_version(&profile, &client));
        base.map(|base| (profile, base))
    })
    .await
    .map_err(|error| error.to_string())
}

/// Resolve only the verified base needed for a character preview. Installed
/// profiles can name their parent, but only the launcher-owned cache may be
/// written here; the game tree may simultaneously be in use by an install.
pub(crate) async fn resolve_preview_metadata(
    state: &LauncherState,
    id: Option<&str>,
    installed: &Path,
    cache: &Path,
    source: &str,
) -> Result<(String, Value), String> {
    let initial = match id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => id.to_owned(),
        None => {
            // The passive preview can reuse a valid cached latest pointer.
            // Refresh fetches on cold start, while ordinary version listing
            // retains its existing online refresh policy.
            let manifest = match cached_catalog(state, source).await? {
                Some(manifest) => manifest,
                None => manifest_with_resolver(state, source, &identity_url).await?,
            };
            manifest["latest"]["release"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or("官方版本清单缺少 latest.release")?
                .to_owned()
        }
    };
    let metadata =
        resolve_metadata_at_roots(state, &initial, installed, Some(cache), source, &identity_url)
            .await?;
    let base_id = metadata["_launcherBaseId"].as_str().ok_or("角色预览缺少原版版本 ID")?.to_owned();
    Ok((base_id, metadata))
}

pub(crate) fn known_loader_profile(state: &LauncherState, id: &str) -> Result<bool, String> {
    if state.snapshot()?.instances.iter().any(|instance| {
        instance.version_id == id
            && (!instance.loader_version.is_empty()
                || matches!(
                    instance.loader.as_str(),
                    "fabric" | "quilt" | "forge" | "neoforge" | "optifine"
                ))
    }) {
        return Ok(true);
    }
    let id = id.to_ascii_lowercase();
    Ok(id.starts_with("fabric-loader-")
        || id.starts_with("quilt-loader-")
        || id.starts_with("fabric-")
        || id.starts_with("quilt-")
        || id.contains("-fabric-")
        || id.contains("-fabric ")
        || id.ends_with("-fabric")
        || id.contains("-quilt-")
        || id.contains("-quilt ")
        || id.ends_with("-quilt")
        || id.contains("-forge-")
        || id.contains("-forge ")
        || id.contains("-forge_")
        || id.contains("-neoforge-")
        || id.contains("-neoforge ")
        || id.contains("-neoforge_")
        || id.contains("-optifine")
        || id.contains("_optifine")
        || id.starts_with("forge-")
        || id.starts_with("neoforge-"))
}

/// A mirrored manifest is not independent official endorsement: both its entry hashes and
/// the files checked against them share the mirror's chain of trust.
pub(crate) async fn official_metadata(
    state: &LauncherState,
    id: &str,
    root: &Path,
) -> Result<Value, String> {
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    official_metadata_with_source(state, id, root, &source).await
}

pub(crate) async fn official_metadata_with_source(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
) -> Result<Value, String> {
    official_metadata_with_resolver(state, id, root, source, &identity_url).await
}

pub(crate) async fn official_metadata_with_resolver(
    state: &LauncherState,
    id: &str,
    root: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    official_metadata_at_paths(state, id, root, None, source, resolver).await
}

pub(crate) async fn official_metadata_at_paths(
    state: &LauncherState,
    id: &str,
    root: &Path,
    read_only_installed: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    official_metadata_at_paths_with_prefetched(
        state,
        id,
        root,
        read_only_installed,
        source,
        resolver,
        None,
        None,
    )
    .await
}

/// `needed_by` is the complete profile of another launcher that contains this
/// version: the player knows that name, not the one of the official profile.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn official_metadata_at_paths_with_prefetched(
    state: &LauncherState,
    id: &str,
    root: &Path,
    read_only_installed: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
    prefetched: Option<&[(bool, Vec<u8>, Value)]>,
    needed_by: Option<&str>,
) -> Result<Value, String> {
    validate_id(id)?;
    if read_only_installed.is_none() {
        crate::instance_guards::require_version_available(state, root, id)?;
    }
    record_active_data_dir(&state.data_dir);
    let relative = format!("versions/{id}/{id}.json");
    let local_path = safe_join(root, &relative)?;
    let control = (read_only_installed.is_none() || needed_by.is_some()).then_some(&state.control);
    let installed_path = read_only_installed
        .map(|root| safe_join(root, &relative))
        .transpose()?;
    let verified_cache_path = verified_profile_path(&state.data_dir, id)?;
    let local_bytes = read_version_profile(&local_path).await?;
    let installed_bytes = match installed_path.as_ref() {
        // A vanilla sibling is optional for a complete version.
        Some(path) if needed_by.is_some() => read_version_profile(path).await.ok().flatten(),
        Some(path) => read_version_profile(path).await?,
        None => None,
    };
    let verified_cache_bytes = read_version_profile(&verified_cache_path)
        .await
        .ok()
        .flatten();
    let has_unverified_valid_local = needed_by.is_some() || local_bytes
        .as_deref()
        .is_some_and(is_valid_profile_json)
        || installed_bytes
            .as_deref()
            .is_some_and(is_valid_profile_json);
    // Offline checksums must come from a manifest origin allowed by the current source.
    let (mut cached_manifests, publisher) = read_cached_manifests_with_origin(state, source).await?;
    let disk_digest = publisher.and_then(|index| manifest_digest(&cached_manifests[index], id));
    let mut publisher_digest = prefetched.into_iter().flatten()
        .filter(|(mirror, _, manifest)| !*mirror && (disk_digest.is_none() || validate_manifest(manifest).is_ok()))
        .find_map(|(_, _, manifest)| manifest_digest(manifest, id))
        .or(disk_digest)
        .map(str::to_owned);
    if let Some(hash) = publisher_digest.as_deref() {
        cached_manifests.retain(|manifest| manifest_digest(manifest, id).is_some_and(|sha| hash.eq_ignore_ascii_case(sha)));
    }
    for bytes in local_bytes.iter().chain(installed_bytes.iter()) {
        if let Some(metadata) = verify_bytes_against_manifests(bytes, id, &cached_manifests) {
            if needed_by.is_some() {
                keep_for_later_starts(state, id, bytes).await;
            }
            return Ok(metadata);
        }
    }
    if let Some(cached_bytes) = verified_cache_bytes.as_deref() {
        if let Some(metadata) = verify_bytes_against_manifests(cached_bytes, id, &cached_manifests)
        {
            let ownership_manifests = profile_ownership_manifests(state).await;
            let _ = publish_official_profile(id, &local_path, cached_bytes, &ownership_manifests)
                .await?;
            return Ok(metadata);
        }
    }
    let candidates = download_url_candidates(MANIFEST_URL, source)?;
    // Refreshing a manifest may replace the only record of an older verified
    // profile. Preserve that evidence before changing the cache.
    let ownership_manifests = profile_ownership_manifests(state).await;
    let mut errors = Vec::new();
    let mut profile_conflict = None;
    let mut any_manifest_fetched = false;
    let mut any_manifest_had_id = false;
    let mut saw_metadata_validation_error = false;
    for candidate in candidates {
        if let Some(control) = control {
            control.checkpoint().await?;
        }
        let (manifest_bytes, manifest) = if let Some((_, bytes, value)) = prefetched
            .and_then(|list| list.iter().find(|(mirror, _, _)| *mirror == candidate.mirror))
        {
            (bytes.clone(), value.clone())
        } else {
            let bytes = match fetch_manifest_candidate(state, &candidate, resolver, control).await? {
                Ok(bytes) => bytes,
                Err(error) => {
                    errors.push(format!("{}：{error}", candidate.url));
                    continue;
                }
            };
            let value = match parse_json(&bytes) {
                Ok(value) => value,
                Err(error) => {
                    crate::source_select::invalid_manifest(state, candidate.mirror);
                    errors.push(format!("{}：{error}", candidate.url));
                    continue;
                }
            };
            (bytes, value)
        };
        // Only a fully validated publisher response can supersede a disk pin.
        // A malformed response can still pin a digest before mirror fallback.
        let validation = validate_manifest(&manifest);
        if let Some(digest) = manifest_digest(&manifest, id) {
            if !candidate.mirror && validation.is_ok() {
                publisher_digest = Some(digest.to_owned());
            } else if let Err(error) = check_publisher_digest(&mut publisher_digest, candidate.mirror, digest) {
                saw_metadata_validation_error = true;
                errors.push(format!("{}：{error}", candidate.url));
                continue;
            }
        }
        if let Err(error) = validation {
            crate::source_select::invalid_manifest(state, candidate.mirror);
            errors.push(format!("{}：{error}", candidate.url));
            continue;
        }
        any_manifest_fetched = true;
        cache_manifest(state, &manifest_bytes, candidate.mirror).await;
        let version = match manifest_version(&manifest, id) {
            Ok(version) => version,
            Err(error) => {
                errors.push(format!("{}：{error}", candidate.url));
                continue;
            }
        };
        any_manifest_had_id = true;
        let url = version["url"]
            .as_str()
            .ok_or("版本元数据 URL 缺失")?
            .to_owned();
        let expected = version["sha1"]
            .as_str()
            .ok_or("官方版本清单缺少 SHA-1")?
            .to_owned();
        for bytes in local_bytes.iter().chain(installed_bytes.iter()) {
            if let Ok(metadata) = parse_official_metadata(bytes, id, &expected) {
                if needed_by.is_some() {
                    keep_for_later_starts(state, id, bytes).await;
                }
                return Ok(metadata);
            }
        }
        if let Some(cached_bytes) = verified_cache_bytes.as_deref() {
            if let Ok(metadata) = parse_official_metadata(cached_bytes, id, &expected) {
                match publish_official_profile(
                    id,
                    &local_path,
                    cached_bytes,
                    &ownership_manifests,
                )
                .await
                {
                    Ok(PublishOutcome::Published | PublishOutcome::PreservedUnverified) => {
                        return Ok(metadata);
                    }
                    Err(error)
                        if error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX) =>
                    {
                        profile_conflict = Some(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        match fetch_bytes_candidates_resolved(
            state.client()?,
            &url,
            8 * 1024 * 1024,
            source,
            resolver,
            control,
            |bytes| parse_official_metadata(bytes, id, &expected),
        )
        .await
        {
            Ok((bytes, metadata, _)) => {
                match publish_official_profile(id, &local_path, &bytes, &ownership_manifests).await
                {
                    Ok(PublishOutcome::Published) => {}
                    Ok(PublishOutcome::PreservedUnverified) => {
                        cache_verified_profile(state, id, &bytes).await?;
                    }
                    // A concurrent modification conflict during update stops replacement.
                    Err(error)
                        if error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX) =>
                    {
                        profile_conflict = Some(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
                return Ok(metadata);
            }
            Err(error) => {
                if error == crate::downloads::CANCELLED {
                    return Err(error);
                }
                if error.contains("SHA-1")
                    || error.contains("版本元数据无效")
                    || error.contains("官方 Java 原版版本")
                {
                    saw_metadata_validation_error = true;
                }
                errors.push(format!("{} 的版本链：{error}", candidate.url));
            }
        }
    }
    if let Some(conflict) = profile_conflict {
        return Err(conflict);
    }
    // Use the offline-unverified code only when offline with no cached allowed
    // manifest, when a cached allowed manifest lists the id, or when an online
    // manifest listed the id but the metadata transfer failed without a
    // checksum/schema rejection. Unlisted standalone ids keep existing errors.
    let offline_needs_network = (!any_manifest_fetched
        && (cached_manifests.is_empty()
            || cached_manifests
                .iter()
                .any(|manifest| manifest_version(manifest, id).is_ok())))
        || any_manifest_had_id;
    if has_unverified_valid_local && offline_needs_network && !saw_metadata_validation_error {
        return Err(format!(
            "{}{}",
            crate::errors::PROFILE_OFFLINE_UNVERIFIED_PREFIX,
            needed_by.unwrap_or(id)
        ));
    }
    Err(format!("原版元数据候选均失败：{}", errors.join("；")))
}

pub(crate) fn previously_verified_profile(manifests: &[Value], id: &str, previous: &[u8]) -> bool {
    // This identifies a cache that we may safely quarantine on a source switch.
    // It never authenticates new data: the caller has already checked the new
    // bytes against the manifest from the currently allowed source.
    manifests.iter().any(|manifest| {
        manifest_version(manifest, id).is_ok_and(|entry| {
            parse_official_metadata(previous, id, entry["sha1"].as_str().unwrap_or("")).is_ok()
        })
    })
}

pub(crate) fn is_valid_profile_json(bytes: &[u8]) -> bool {
    // Only validate syntax here. Valid custom files may have numbers or
    // nesting that the Value parser cannot represent. They are still user
    // content, not corrupt bytes that we can move aside.
    std::str::from_utf8(bytes).is_ok()
        && serde_json::from_slice::<serde::de::IgnoredAny>(bytes).is_ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PublishOutcome {
    Published,
    PreservedUnverified,
}

/// A complete version can find its official profile in a vanilla version beside
/// it. That folder may be deleted later, so the verified bytes are kept. The
/// start goes on without them; the next one then asks Mojang again.
pub(crate) async fn keep_for_later_starts(state: &LauncherState, id: &str, verified: &[u8]) {
    if let Err(error) = cache_verified_profile(state, id, verified).await {
        eprintln!("[voxelight/minecraft] cannot keep the verified profile of {id}: {error}");
    }
}

pub(crate) async fn publish_official_profile(
    id: &str,
    path: &Path,
    verified: &[u8],
    ownership_manifests: &[Value],
) -> Result<PublishOutcome, String> {
    let previous = read_version_profile(path).await?;
    if previous.as_deref() == Some(verified) {
        return Ok(PublishOutcome::Published);
    }
    // The caller verified both this ID's manifest entry and the response's
    // SHA-1. Broken data keeps its original bytes in quarantine. Valid JSON
    // may belong to another launcher or a user customization, so leave it
    // untouched and let the caller keep a verified copy in launcher data.
    let corrupt = previous.as_deref().is_some_and(|bytes| !is_valid_profile_json(bytes));
    if let Some(previous) = previous.as_deref() {
        if !corrupt && !previously_verified_profile(ownership_manifests, id, previous) {
            return Ok(PublishOutcome::PreservedUnverified);
        }
    }
    tokio::fs::create_dir_all(path.parent().ok_or("版本目录无效")?)
        .await
        .map_err(|e| e.to_string())?;

    // Reserve our staging/quarantine name exclusively on the same volume.
    // Nothing from the old profile is removed until the replacement is ready.
    let tag = if corrupt { "corrupt" } else { "previous" };
    let transaction = path.with_extension(format!("json.{tag}-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir(&transaction)
        .await
        .map_err(|error| format!("无法创建版本元数据隔离目录：{error}"))?;
    let staged = transaction.join("verified.json");
    let original = transaction.join("original.json");
    let mut has_original = false;
    let outcome = async {
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged)
            .await
            .map_err(|error| error.to_string())?;
        file.write_all(verified)
            .await
            .map_err(|error| error.to_string())?;
        file.sync_all().await.map_err(|error| error.to_string())?;
        drop(file);
        if let Some(previous) = previous.as_deref() {
            let current = read_version_profile(path).await?;
            if current.as_deref() == Some(verified) {
                return Ok(PublishOutcome::Published); // a concurrent resolver already published it
            }
            if current.as_deref().is_some_and(|bytes| bytes != previous) {
                return Err(format!("{}{id}", crate::errors::PROFILE_CONFLICT_PREFIX));
            }
            if current.is_some() {
                // The destination lives in a freshly reserved private directory.
                tokio::fs::rename(path, &original)
                    .await
                    .map_err(|error| error.to_string())?;
                has_original = true;
                if read_version_profile(&original).await?.as_deref() != Some(previous) {
                    return Err(format!("{}{id}", crate::errors::PROFILE_CONFLICT_PREFIX));
                }
            }
        }
        if let Err(error) = move_profile_to_vacant_path(&staged, path).await {
            if read_version_profile(path).await?.as_deref() != Some(verified) {
                return Err(format!("发布版本元数据失败（不会覆盖已存在文件）：{error}"));
            }
        }
        Ok(PublishOutcome::Published)
    }
    .await;
    let _ = tokio::fs::remove_file(&staged).await;
    if outcome.is_err()
        && has_original
        && move_profile_to_vacant_path(&original, path).await.is_ok()
    {
        has_original = false;
    }
    if !has_original {
        let _ = tokio::fs::remove_dir(&transaction).await;
    }
    outcome.map_err(|error| {
        if has_original {
            if error.starts_with(crate::errors::PROFILE_CONFLICT_PREFIX) {
                format!("{error}\n原有版本元数据保存在 {}", original.display())
            } else {
                format!("{error}；原有版本元数据保存在 {}", original.display())
            }
        } else {
            error
        }
    })
}

#[cfg(windows)]
pub(crate) async fn move_profile_to_vacant_path(from: &Path, to: &Path) -> std::io::Result<()> {
    let from = from.to_path_buf();
    let to = to.to_path_buf();
    tokio::task::spawn_blocking(move || {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn MoveFileW(existing: *const u16, new: *const u16) -> i32;
        }
        let to_parent = to.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
        let to_filename = to.file_name().ok_or(std::io::ErrorKind::InvalidInput)?;
        let from = fs::canonicalize(from)?;
        let to = fs::canonicalize(to_parent)?.join(to_filename);
        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        // Both owned buffers are nul terminated and valid throughout the call.
        // MoveFileW without replacement support also works on Windows volumes
        // that do not support hard links (for example a removable drive).
        if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })
    .await
    .map_err(std::io::Error::other)?
}

#[cfg(not(windows))]
pub(crate) async fn move_profile_to_vacant_path(from: &Path, to: &Path) -> std::io::Result<()> {
    tokio::fs::hard_link(from, to).await?;
    tokio::fs::remove_file(from).await
}
