//! The versions a game folder holds, with what is wrong with the ones that cannot start.

use crate::{
    manifests::{read_cached_manifests_sync, scan_data_dir},
    merged_profile::{required_java_major, valid_main_class},
    models::{Config, InstalledVersion},
    storage::{safe_join, validate_id},
    version_profiles::{LocalResolution, LocalResolveError, resolve_local_chain_owned},
};
use serde_json::{Value, json};
use std::{fs, path::Path};

pub fn scan_versions(config: &Config) -> Vec<InstalledVersion> {
    scan_versions_with_data_dir(config, scan_data_dir().as_deref())
}

pub(crate) fn scan_versions_with_data_dir(config: &Config, data_dir: Option<&Path>) -> Vec<InstalledVersion> {
    let Ok(root) = crate::storage::configured_game_root(Path::new(&config.game_directory)) else {
        return vec![];
    };
    scan_versions_at_root(&root, &config.download_source, data_dir)
}

/// Scan one already verified game root. Read-only: it only enumerates
/// `versions/*` and reads profile JSON, never following a link out of the root.
pub(crate) fn scan_versions_at_root(
    root: &Path,
    download_source: &str,
    data_dir: Option<&Path>,
) -> Vec<InstalledVersion> {
    let manifests = data_dir
        .map(|dir| read_cached_manifests_sync(dir, download_source))
        .unwrap_or_default();
    scan_versions_at_root_with_manifests(root, data_dir, manifests, None)
}

pub(crate) fn scan_versions_at_root_with_owned(
    root: &Path,
    source: &str,
    data_dir: Option<&Path>,
    owned_profiles: Option<&std::collections::BTreeMap<String, String>>,
) -> Vec<InstalledVersion> {
    let manifests = data_dir
        .map(|dir| read_cached_manifests_sync(dir, source))
        .unwrap_or_default();
    scan_versions_at_root_with_manifests(root, data_dir, manifests, owned_profiles)
}

pub(crate) fn scan_versions_at_root_with_manifests(
    root: &Path,
    data_dir: Option<&Path>,
    manifests: Vec<Value>,
    owned_profiles: Option<&std::collections::BTreeMap<String, String>>,
) -> Vec<InstalledVersion> {
    #[cfg(test)]
    SCAN_PATHS
        .lock()
        .expect("scan path list")
        .push(root.to_path_buf());
    let Ok(versions) = safe_join(root, "versions") else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(versions) else {
        return vec![];
    };
    let mut result = Vec::new();
    let mut walked = 0_usize;
    for entry in entries.flatten() {
        walked += 1;
        // A version list is bounded; a runaway folder must not stall startup.
        if walked > 20_000 {
            break;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        if validate_id(&id).is_err() {
            continue;
        }
        let Ok(path) = safe_join(root, &format!("versions/{id}/{id}.json")) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let resolved = resolve_local_chain_owned(root, &id, data_dir, &manifests, owned_profiles);
        let (metadata, has_client, reason, reason_code, java_major, loader, loader_version, effective_loader) = match resolved {
            Ok(resolution) => {
                let LocalResolution { metadata, loader, loader_version, effective_loader, .. } = resolution;
                let client_id = metadata["_launcherClientId"].as_str().unwrap_or(&id).to_owned();
                let installed = safe_join(root, &format!("versions/{client_id}/{client_id}.jar"))
                    .is_ok_and(|p| p.is_file());
                let (reason, reason_code) = if !valid_main_class(&metadata) {
                    (
                        Some("版本主类格式无效".into()),
                        Some("invalidMainClass".to_owned()),
                    )
                } else if !installed {
                    (
                        Some("继承的原版客户端尚未安装完成；请安装或修复版本".into()),
                        Some(scan_missing_base_code(&id, &client_id).to_owned()),
                    )
                } else {
                    (None, None)
                };
                let java_major = Some(required_java_major(&metadata));
                (metadata, installed, reason, reason_code, java_major, loader, loader_version, effective_loader)
            }
            // A PCL or HMCL instance whose vanilla base folder is absent (a
            // shared or freshly downloaded .minecraft, or a deleted base).
            // Launch preparation installs an official base, so this is the
            // repairable state, never an unreadable profile.
            Err(LocalResolveError::BaseMissing(base)) => {
                (
                    json!({}),
                    false,
                    Some(format!("缺少继承版本 {base}，请先安装原版")),
                    Some("baseMissing".to_owned()),
                    None,
                    "vanilla".into(),
                    String::new(),
                    None,
                )
            }
            Err(LocalResolveError::Other(error)) => {
                let code = scan_error_code(&error);
                (
                    json!({}),
                    false,
                    Some(error),
                    Some(code.to_owned()),
                    None,
                    "vanilla".into(),
                    String::new(),
                    None,
                )
            }
        };
        result.push(InstalledVersion {
            id,
            version_type: metadata["type"].as_str().unwrap_or("custom").into(),
            installed: has_client,
            launchable: reason.is_none(),
            reason,
            reason_code,
            java_major,
            loader,
            loader_version,
            effective_loader,
        });
    }
    result.sort_by(|a, b| b.id.cmp(&a.id));
    result
}

/// Test-only record of `versions/` folders scanned, so bootstrap can be checked
/// to scan each configured folder exactly once. Paths keep tests that run in
/// parallel from counting each other.
#[cfg(test)]
pub(crate) static SCAN_PATHS: std::sync::Mutex<Vec<std::path::PathBuf>> =
    std::sync::Mutex::new(Vec::new());

/// A stable code for a version folder that exists but cannot launch. The UI
/// translates it and keeps the folder listed; it is not "missing".
pub(crate) fn scan_error_code(error: &str) -> &'static str {
    if error.starts_with(crate::errors::LOADER_REINSTALL_PREFIX) {
        "loaderDamaged"
    } else if error.contains("请先安装目标 Minecraft 版本")
        || error.contains("缺少已校验的原版版本元数据")
        || error.contains("继承的原版客户端")
        || error.contains("继承元数据")
    {
        "baseMissing"
    } else if error.contains("主类") {
        "invalidMainClass"
    } else {
        "metadataInvalid"
    }
}

/// Whether the missing client belongs to the scanned folder itself or to the
/// base it inherits. Both keep the folder, but the interface says which file
/// to repair. The merged metadata no longer has `inheritsFrom`; the client id
/// the resolver chose says whose jar it is.
pub(crate) fn scan_missing_base_code(id: &str, client_id: &str) -> &'static str {
    if client_id == id {
        "clientJarMissing"
    } else {
        "baseMissing"
    }
}
