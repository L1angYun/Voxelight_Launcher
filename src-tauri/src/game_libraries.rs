//! The libraries a version profile names: their paths, addresses and natives.

use crate::{
    metadata_fetch::fetch_bytes_candidates_resolved,
    sources::{trusted_url, valid_sha1},
    state::LauncherState,
    storage::{safe_join, validate_id},
    verified_downloads::{Download, download_from, file_valid},
};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::Digest;
use std::{fs, path::{Path, PathBuf}};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) fn classpath_artifact_path(library: &Value) -> Result<Option<String>, String> {
    if let Some(path) = library["downloads"]["artifact"]["path"].as_str() {
        Ok(Some(path.to_owned()))
    } else if !native_only(library) {
        maven_path(library["name"].as_str().ok_or("库名称缺失")?).map(Some)
    } else {
        Ok(None)
    }
}

pub(crate) fn classpath_artifact(library: &Value, libraries: &Path) -> Result<Option<PathBuf>, String> {
    classpath_artifact_path(library)?.map(|path| safe_join(libraries, &path)).transpose()
}

pub(crate) fn maven_path(name: &str) -> Result<String, String> {
    let (coordinate, extension) = name.split_once('@').unwrap_or((name, "jar"));
    let parts: Vec<_> = coordinate.split(':').collect();
    if !(3..=4).contains(&parts.len()) {
        return Err("无效的 Maven 库坐标".into());
    }
    for part in &parts {
        validate_id(part)?;
    }
    validate_id(extension)?;
    let classifier = parts.get(3).map(|s| format!("-{s}")).unwrap_or_default();
    Ok(format!(
        "{}/{}/{}/{}-{}{classifier}.{extension}",
        parts[0].replace('.', "/"),
        parts[1],
        parts[2],
        parts[1],
        parts[2]
    ))
}

pub(crate) fn native_only(library: &Value) -> bool {
    library.get("natives").and_then(Value::as_object).is_some_and(|entries| !entries.is_empty())
        && library["downloads"].get("artifact").is_none()
        && library.get("sha1").is_none()
}

/// Only publish a sidecar after the matching library has passed verification.
/// Without one the next install asks the publisher again, so a failure here is no error.
pub(crate) async fn cache_verified_library(path: Option<&Path>, hash: &str) {
    let Some(path) = path else { return };
    let write = async {
        tokio::fs::create_dir_all(path.parent().unwrap_or(path)).await?;
        let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let mut part = crate::download_io::DownloadPart::create(temp)?;
        part.file().write_all(hash.as_bytes()).await?;
        part.file().flush().await?;
        part.publish(path)
    };
    if let Err(error) = write.await {
        eprintln!("[voxelight/minecraft] cannot remember a verified library: {error}");
    }
}

#[cfg(test)]
pub(crate) async fn library_download(
    state: &LauncherState,
    library: &Value,
    root: &Path,
) -> Result<Option<Download>, String> {
    library_download_with_source(state, library, root, "official").await
}

#[cfg(test)]
pub(crate) async fn library_download_with_source(
    state: &LauncherState,
    library: &Value,
    root: &Path,
    source: &str,
) -> Result<Option<Download>, String> {
    library_download_with_source_resolved(state, library, root, source, &crate::sources::identity_url).await
}

#[cfg(test)]
pub(crate) async fn library_download_with_source_resolved(
    state: &LauncherState,
    library: &Value,
    root: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<Download>, String> {
    resolve_library_download(state, library, root, None, source, resolver).await
        .map(|entry| entry.map(|(file, _)| file))
}

/// A library of a version that is about to start. Publishers have no checksum
/// for some: OptiFine's installer makes its JAR on this PC, old Forge keeps
/// its own only in the installer, and some loaders come from a host this
/// launcher downloads nothing from. Such a file is used as the launcher that
/// installed the version left it, like a mod; it is never downloaded.
pub(crate) async fn launch_library(
    state: &LauncherState,
    library: &Value,
    libraries: &Path,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<(Download, Option<PathBuf>)>, String> {
    let declared = library["downloads"]["artifact"]["sha1"].as_str().or_else(|| library["sha1"].as_str());
    let name = library["name"].as_str().unwrap_or_default();
    let made_here = declared.is_none() && name.starts_with("optifine:");
    let error = if made_here {
        format!("{}{name}；请重新安装对应加载器", crate::errors::LOADER_ARTIFACT_MISSING_PREFIX)
    } else {
        match resolve_library_download(state, library, libraries, None, source, resolver).await {
            Err(error) if error != crate::downloads::CANCELLED => error,
            resolved => return resolved,
        }
    };
    let path = match library["downloads"]["artifact"]["path"].as_str() {
        Some(path) => path.to_owned(),
        None => maven_path(name)?,
    };
    let path = safe_join(libraries, &path)?;
    let declared = declared.map(str::to_owned);
    let installed = tokio::task::spawn_blocking(move || {
        let bytes = fs::read(&path).ok()?;
        zip::ZipArchive::new(std::io::Cursor::new(&bytes)).ok()?;
        let sha1 = format!("{:x}", Sha1::digest(&bytes));
        declared
            .is_none_or(|declared| declared.eq_ignore_ascii_case(&sha1))
            .then(|| Download { path, url: String::new(), sha1, size: Some(bytes.len() as u64) })
    })
    .await
    .map_err(|error| error.to_string())?;
    match installed {
        Some(file) => {
            eprintln!("[voxelight/minecraft] {name} is used as installed: {error}");
            Ok(Some((file, None)))
        }
        None => Err(error),
    }
}

pub(crate) async fn resolve_library_download(
    state: &LauncherState,
    library: &Value,
    root: &Path,
    existing_libraries: Option<&Path>,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<(Download, Option<PathBuf>)>, String> {
    if let Some(artifact) = library["downloads"].get("artifact") {
        if artifact["sha1"].as_str().is_some_and(valid_sha1) {
            let fallback_path = if artifact["path"].as_str().is_none() {
                library["name"].as_str().map(maven_path).transpose()?
            } else {
                None
            };
            return Ok(Some((download_from(artifact, root, fallback_path.as_deref())?, None)));
        }
    }
    // Older versions use Maven coordinates and a publisher sidecar checksum.
    if native_only(library) {
        return Ok(None);
    }
    // Only derive the Maven path when the publisher did not provide one. A
    // library name that is not a Maven coordinate must not fail a library
    // whose explicit artifact path is already usable.
    let path = match library["downloads"]["artifact"]["path"].as_str() {
        Some(path) => path.to_owned(),
        None => maven_path(library["name"].as_str().ok_or("依赖库缺少名称")?)?,
    };
    let base = library["url"]
        .as_str()
        .unwrap_or("https://libraries.minecraft.net/");
    let url = library["downloads"]["artifact"]["url"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}/{path}", base.trim_end_matches('/')));
    let mut download = Download {
        path: safe_join(root, &path)?,
        url,
        sha1: String::new(),
        size: library["downloads"]["artifact"]["size"].as_u64().or_else(|| library["size"].as_u64()).filter(|n| *n > 0),
    };
    if let Some(hash) = library["sha1"].as_str().filter(|hash| valid_sha1(hash)) {
        download.sha1 = hash.to_ascii_lowercase();
        return Ok(Some((download, None)));
    }
    trusted_url(&download.url)?;
    let key = sha2::Sha256::digest(json!([library["name"].as_str(), path, download.url]).to_string());
    let cache = safe_join(&state.data_dir, &format!("verified-libraries/{key:x}.sha1"))?;
    if let Ok(input) = tokio::fs::File::open(&cache).await {
        let mut hash = String::new();
        if input.take(41).read_to_string(&mut hash).await.is_ok() && valid_sha1(&hash) {
            download.sha1 = hash.to_ascii_lowercase();
            let mut local = download.clone();
            if let Some(live) = existing_libraries.filter(|_| !local.path.exists()) {
                local.path = safe_join(live, &path)?;
            }
            if file_valid(&local).await? {
                return Ok(Some((download, None)));
            }
        }
    }
    let (_, hash, _) = fetch_bytes_candidates_resolved(
        state.client()?,
        &format!("{}.sha1", download.url),
        1024,
        source,
        resolver,
        Some(&state.control),
        |bytes| {
            let checksum = std::str::from_utf8(bytes)
                .map_err(|_| "依赖校验值无效")?
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if !valid_sha1(&checksum) {
                return Err("旧版依赖缺少有效校验值".into());
            }
            Ok(checksum)
        },
    ).await?;
    download.sha1 = hash;
    Ok(Some((download, Some(cache))))
}

pub(crate) fn native_classifier(library: &Value) -> Result<Option<&Value>, String> {
    let Some(native) = library["natives"]["windows"].as_str() else {
        return Ok(None);
    };
    let name = native.replace("${arch}", "64");
    let entry = &library["downloads"]["classifiers"][&name];
    if entry.is_null() {
        return Err(format!("缺少 Windows x64 原生依赖：{name}"));
    }
    Ok(Some(entry))
}

pub(crate) fn native_download(library: &Value, root: &Path) -> Result<Option<Download>, String> {
    native_classifier(library)?.map(|entry| download_from(entry, root, None)).transpose()
}

pub(crate) fn client_jar_path(root: &Path, id: &str, private: bool) -> Result<PathBuf, String> {
    // Forge's ignore list relies on the version basename even for a private alias.
    let folder = if private { ".voxelight-client/" } else { "" };
    safe_join(root, &format!("versions/{id}/{folder}{id}.jar"))
}

pub(crate) fn prepared_client_jar(metadata: &Value, root: &Path, id: &str) -> Result<PathBuf, String> {
    let client_id = metadata["_launcherClientId"].as_str().unwrap_or(id);
    client_jar_path(root, client_id, metadata["_launcherPrivateClient"] == true)
}
