//! The skins the game ships, read from its own file.

use base64::{Engine, engine::general_purpose::STANDARD};
use crate::{state::LauncherState, storage::safe_join};
use serde::Serialize;
use sha2::Digest;
use std::{fs, io::Read, path::{Path, PathBuf}, sync::Arc};
use tauri::State;
use zip::ZipArchive;

pub(crate) const MAX_SKIN_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DefaultSkin {
    pub id: String,
    pub name: String,
    pub data_url: Option<String>,
    pub model: String,
    pub source_version: Option<String>,
    pub source_url: Option<String>,
    pub description: String,
    pub local_path: Option<String>,
}

pub(crate) const STEVE_SKIN_PATHS: &[&str] = &[
    "assets/minecraft/textures/entity/player/wide/steve.png",
    "assets/minecraft/textures/entity/steve.png",
];
pub(crate) const ALEX_SKIN_PATHS: &[&str] = &[
    "assets/minecraft/textures/entity/player/slim/alex.png",
    "assets/minecraft/textures/entity/alex.png",
];

pub(crate) fn read_client_skin(mut file: fs::File, entry_paths: &[&str], name: &str) -> Result<Vec<u8>, String> {
    crate::archives::preflight_zip_file(&mut file, crate::archives::MAX_ZIP_ENTRIES as u64, u64::MAX)
        .map_err(|_| "官方客户端 JAR 无法读取：不是有效的 ZIP 压缩包".to_owned())?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("官方客户端 JAR 无法读取：{e}"))?;
    for candidate in entry_paths {
        let mut entry = match archive.by_name(candidate) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => continue,
            Err(error) => return Err(format!("读取 {name} 角色纹理失败：{error}")),
        };
        if entry.size() > MAX_SKIN_BYTES {
            return Err(format!("{name} 角色纹理超出 1 MiB 限制"));
        }
        let mut bytes = Vec::new();
        entry
            .by_ref()
            .take(MAX_SKIN_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("读取 {name} 角色纹理失败：{e}"))?;
        if bytes.len() as u64 > MAX_SKIN_BYTES {
            return Err(format!("{name} 角色纹理解压后超出 1 MiB 限制"));
        }
        if bytes.len() < 24
            || !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
            || bytes[8..12] != 13u32.to_be_bytes()
            || &bytes[12..16] != b"IHDR"
        {
            return Err(format!("{name} 角色纹理不是有效 PNG"));
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into().map_err(|_| "PNG 宽度无效")?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().map_err(|_| "PNG 高度无效")?);
        if width != 64 || height != 64 {
            return Err(format!(
                "{name} 角色纹理必须为 64x64 PNG，实际为 {width}x{height}"
            ));
        }
        return Ok(bytes);
    }
    Err(format!("官方客户端缺少 {name} 角色纹理"))
}

/// Cache fills for one data profile can share work, even if two tabs ask for
/// different skins in the same JAR. Keep this lock independent of operations;
/// weak entries disappear once the last waiting/running preview completes.
pub(crate) fn preview_profile_lock(data_dir: &Path) -> Result<Arc<tokio::sync::Mutex<()>>, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock, Weak};
    type PreviewLock = Weak<tokio::sync::Mutex<()>>;
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, PreviewLock>>> = OnceLock::new();
    let key = data_dir
        .canonicalize()
        .map_err(|e| format!("无法定位角色预览缓存：{e}"))?;
    let mut locks = LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "角色预览缓存状态异常")?;
    locks.retain(|_, lock| lock.strong_count() != 0);
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return Ok(lock);
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    Ok(lock)
}

pub(crate) fn open_verified_client(download: &crate::verified_downloads::Download) -> Result<Option<fs::File>, String> {
    use std::io::Seek;
    crate::storage::checked_absolute(&download.path)?;
    let mut file = match fs::File::open(&download.path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("打开角色预览客户端失败：{error}")),
    };
    let metadata = file.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_file() || download.size != Some(metadata.len()) {
        return Ok(None);
    }
    let mut hash = sha1::Sha1::new();
    let mut remaining = (&mut file).take(metadata.len().saturating_add(1));
    let copied = std::io::copy(&mut remaining, &mut hash).map_err(|e| e.to_string())?;
    if download.size != Some(copied) || format!("{:x}", hash.finalize()) != download.sha1 {
        return Ok(None);
    }
    file.rewind().map_err(|e| e.to_string())?;
    // Keep the validated file handle through extraction: a concurrent install
    // may replace the path after the digest, without changing this descriptor.
    Ok(Some(file))
}

pub(crate) async fn verify_client(file: &crate::verified_downloads::Download) -> Result<Option<fs::File>, String> {
    let file = file.clone();
    tokio::task::spawn_blocking(move || open_verified_client(&file))
        .await
        .map_err(|error| format!("校验角色预览失败：{error}"))?
}

// Only digest-named downloads in the preview cache belong to this collector.
// Keep the requested file even if one unusually large client exceeds the budget.
fn trim_preview_clients(data_dir: &Path, current: &Path) {
    const LIMIT: u64 = 256 * 1024 * 1024;
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(30 * 86_400);
    let Ok(directory) = safe_join(data_dir, "preview-cache/clients") else { return };
    if current.parent() != Some(&directory) { return; }
    let Ok(entries) = fs::read_dir(&directory) else { return };
    let mut kept = fs::metadata(current).map(|meta| meta.len()).unwrap_or(0);
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path == current || path.extension().is_none_or(|ext| ext != "jar") { continue; }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if stem.len() != 40 || !stem.bytes().all(|b| b.is_ascii_hexdigit()) { continue; }
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if !meta.is_file() || crate::storage::linked(&meta) { continue; }
        let Ok(modified) = meta.modified() else { continue };
        candidates.push((modified, path, meta.len()));
    }
    candidates.sort_unstable_by_key(|(time, _, _)| std::cmp::Reverse(*time));
    for (modified, path, size) in candidates {
        let expired = modified.elapsed().is_ok_and(|age| age > MAX_AGE);
        if (expired || kept.saturating_add(size) > LIMIT) && fs::remove_file(path).is_ok() {
            continue;
        }
        kept = kept.saturating_add(size);
    }
}

pub(crate) async fn preview_client_file(
    state: &LauncherState,
    installed: &crate::verified_downloads::Download,
    cached: &crate::verified_downloads::Download,
    fetch: impl std::future::Future<Output = Result<(), String>>,
) -> Result<fs::File, String> {
    if let Some(file) = verify_client(installed).await? {
        return Ok(file);
    }
    let lock = preview_profile_lock(&state.data_dir)?;
    let _guard = lock.lock().await;
    let directory = state.data_dir.clone();
    let current = cached.path.clone();
    let trim = || tokio::task::spawn_blocking(move || trim_preview_clients(&directory, &current));
    if let Some(file) = verify_client(cached).await? {
        let _ = trim().await;
        return Ok(file);
    }
    // A modified public JAR leaves the verified client under the same basename.
    if let Some(name) = installed.path.file_name() {
        let private = crate::verified_downloads::Download {
            path: installed.path.with_file_name(".voxelight-client").join(name),
            ..installed.clone()
        };
        if let Some(file) = verify_client(&private).await? {
            return Ok(file);
        }
    }
    fetch.await?;
    let file = verify_client(cached)
        .await?
        .ok_or_else(|| "下载的角色预览客户端未通过 SHA-1 或文件大小校验".to_owned())?;
    let _ = trim().await;
    Ok(file)
}

pub(crate) async fn load_default_skin(
    state: &LauncherState,
    skin: &str,
    version_id: Option<&str>,
) -> Result<DefaultSkin, String> {
    let (name, model, entry_paths) = match skin {
        "steve" => ("Steve", "classic", STEVE_SKIN_PATHS),
        "alex" => ("Alex", "slim", ALEX_SKIN_PATHS),
        _ => return Err("默认角色仅支持 steve 或 alex".into()),
    };
    let config = state.snapshot()?.config;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let preview = crate::storage::checked_absolute(&state.data_dir.join("preview-cache"))?;
    let source = crate::source_select::passive_download_source(state, &config.download_source).await?;
    let (source_version, metadata) =
        crate::version_profiles::resolve_preview_metadata(state, version_id, &root, &preview, &source)
            .await
            .map_err(|e| format!("解析角色来源版本失败：{e}"))?;
    // A complete version keeps the client under its own name.
    let folder = metadata["_launcherClientId"].as_str().unwrap_or(&source_version);
    let installed = crate::verified_downloads::download_from(
        &metadata["downloads"]["client"],
        &root,
        Some(&format!("versions/{folder}/{folder}.jar")),
    )
    .map_err(|e| format!("官方客户端下载信息无效：{e}"))?;
    if installed.url.is_empty() || installed.size.unwrap_or(0) == 0 {
        return Err("官方客户端下载必须提供 URL 和有效文件大小".into());
    }
    let cache_name = format!("clients/{}.jar", installed.sha1);
    let cached = crate::verified_downloads::Download {
        path: safe_join(&preview, &cache_name)?,
        ..installed.clone()
    };
    // Passive preview does not add an active download task, toggle foreground
    // pause/cancel, or write game files. It uses the same bandwidth quota.
    let file = preview_client_file(state, &installed, &cached, async {
        crate::verified_downloads::ensure_preview_download(state.client()?, &cached, &state.control)
            .await
            .map(|_| ())
    })
    .await
    .map_err(|e| format!("获取并校验官方客户端失败：{e}"))?;
    let bytes = tokio::task::spawn_blocking(move || read_client_skin(file, entry_paths, name))
        .await
        .map_err(|e| format!("读取官方客户端任务失败：{e}"))??;
    Ok(DefaultSkin {
        id: skin.into(),
        name: name.into(),
        data_url: Some(format!("data:image/png;base64,{}", STANDARD.encode(bytes))),
        model: model.into(),
        source_version: Some(source_version),
        source_url: Some(installed.url),
        description: "从 SHA-1 和大小已校验的官方客户端中读取。".into(),
        local_path: None,
    })
}

#[tauri::command]
pub async fn get_default_skin(
    state: State<'_, Arc<LauncherState>>,
    skin: String,
    version_id: Option<String>,
    request_id: Option<String>,
) -> Result<DefaultSkin, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            load_default_skin(&state, &skin, version_id.as_deref()).await
        })
        .await
}
