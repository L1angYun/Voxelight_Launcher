use crate::path_grants::{PathGrants, PathUse};
use crate::{
    errors::{expected, AppResult},
    instances, minecraft,
    storage::{retry_transient_io, safe_join, validate_id, LauncherState},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, State};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

const MAX_WORLD_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const MAX_WORLD_FILES: usize = 100_000;
const WORLD_MANIFEST: &str = "launcher-world-backup.json";
const MAX_WORLD_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;
const MAX_NBT_BYTES: usize = 16 * 1024 * 1024;
const MAX_NBT_TAGS: usize = 1_000_000;
pub const SCREENSHOT_INVALID: &str = "screenshot.invalid";
pub const SCREENSHOT_TOO_LARGE: &str = "screenshot.tooLarge";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct World {
    pub folder_name: String,
    pub name: String,
    pub last_played: Option<i64>,
    pub game_mode: Option<String>,
    pub hardcore: bool,
    pub version_name: Option<String>,
    pub data_version: Option<i32>,
    pub size_bytes: u64,
    pub icon_data_url: Option<String>,
    pub error: Option<String>,
    pub warning: Option<String>,
}
#[derive(Serialize)]
pub struct QuickPlayWorld {
    #[serde(flatten)]
    pub world: World,
    pub snapshot: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WorldBackup {
    pub path: String,
    pub files: usize,
    pub size_bytes: u64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub file_name: String,
    pub size_bytes: u64,
    pub modified_at: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotData {
    pub file_name: String,
    pub data_url: String,
}
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ImportedResource {
    pub file_name: String,
    pub path: String,
    pub size_bytes: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldDatapack {
    pub file_name: String,
    pub name: String,
    pub is_directory: bool,
    pub enabled: bool,
    pub size_bytes: u64,
    pub description: Option<String>,
    pub pack_format: Option<i64>,
}

pub(crate) const DATAPACK_INVALID: &str = "datapack.invalid";
pub(crate) const DATAPACK_EXISTS: &str = "datapack.exists";
pub(crate) const DATAPACK_NOT_FOUND: &str = "datapack.notFound";
pub(crate) const DATAPACK_MANIFEST_CONFLICT: &str = "datapack.manifestConflict";
const MAX_PACK_MCMETA_BYTES: u64 = 256 * 1024;
const MAX_DATAPACK_DIR_FILES: usize = 50_000;
const MAX_DATAPACK_DIR_DEPTH: usize = 64;

fn game_root(
    state: &LauncherState,
    version: &str,
    instance_id: Option<&str>,
) -> Result<(PathBuf, Option<String>), String> {
    let data = state.snapshot()?;
    // The same resolution as launch: a version-only caller still means the
    // instance of that version, so its stored isolation decides the folder.
    let instance = minecraft::target_instance(&data, version, instance_id)?;
    let root = minecraft::game_directory(&data.config, version, instance)?;
    Ok((instances::checked_absolute(&root)?, instance.map(|item| item.id.clone())))
}

/// The guard of every command that writes into a game directory. Reading one
/// stays possible while a restore waits to be finished.
pub(crate) fn stopped_game_root(
    state: &LauncherState,
    root: &Path,
    instance_id: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(id) = instance_id {
        instances::require_no_pending_restore(state, id)?;
    }
    instances::require_directory_available(state, root)?;
    state.games.require_directory_stopped(root, instance_id, false)
}

#[derive(Deserialize)]
struct LevelRoot {
    #[serde(rename = "Data")]
    data: LevelData,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct LevelData {
    #[serde(rename = "LevelName")]
    name: String,
    #[serde(rename = "LastPlayed")]
    last_played: Option<i64>,
    #[serde(rename = "GameType")]
    game_type: Option<i32>,
    hardcore: Option<i8>,
    #[serde(rename = "Version")]
    version: Option<LevelVersion>,
    #[serde(rename = "DataVersion")]
    data_version: Option<i32>,
}
#[derive(Deserialize)]
struct LevelVersion {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "Id")]
    id: Option<i32>,
    #[serde(rename = "Series")]
    series: Option<String>,
    #[serde(rename = "Snapshot")]
    snapshot: Option<i8>,
}

// fastnbt also descends into ignored fields and assumes TAG_End is never a list element.
fn check_level_nbt(mut input: &[u8]) -> Option<()> {
    // The shared check rejects nonempty TAG_End lists, so each tag costs at least one byte.
    // Larger inputs need an explicit count, including unnamed list elements.
    if input.len() <= MAX_NBT_TAGS {
        return crate::servers::check_nbt_depth(input);
    }
    enum Frame {
        Compound,
        List { tag: u8, remaining: usize },
    }
    fn read<const N: usize>(input: &mut &[u8]) -> Option<[u8; N]> {
        let mut bytes = [0; N];
        input.read_exact(&mut bytes).ok()?;
        Some(bytes)
    }
    fn string(input: &mut &[u8]) -> Option<()> {
        let len = u16::from_be_bytes(read(input)?) as usize;
        *input = input.get(len..)?;
        Some(())
    }
    fn length(input: &mut &[u8]) -> Option<usize> {
        usize::try_from(i32::from_be_bytes(read(input)?)).ok()
    }

    if read::<1>(&mut input)? != [10] {
        return None;
    }
    string(&mut input)?;
    let mut stack = vec![Frame::Compound];
    let mut budget = MAX_NBT_TAGS - 1;
    while let Some(frame) = stack.last_mut() {
        let tag = match frame {
            Frame::Compound => {
                let [tag] = read(&mut input)?;
                if tag == 0 {
                    stack.pop();
                    continue;
                }
                string(&mut input)?;
                tag
            }
            Frame::List { tag, remaining } => {
                if *remaining == 0 {
                    stack.pop();
                    continue;
                }
                *remaining -= 1;
                *tag
            }
        };
        budget = budget.checked_sub(1)?;
        let bytes = match tag {
            1 => 1,
            2 => 2,
            3 | 5 => 4,
            4 | 6 => 8,
            7 => length(&mut input)?,
            8 => u16::from_be_bytes(read(&mut input)?) as usize,
            9 => {
                let [tag] = read(&mut input)?;
                let remaining = length(&mut input)?;
                if tag > 12 || (tag == 0 && remaining > 0) || remaining > budget {
                    return None;
                }
                stack.push(Frame::List { tag, remaining });
                0
            }
            10 => {
                stack.push(Frame::Compound);
                0
            }
            11 => length(&mut input)?.checked_mul(4)?,
            12 => length(&mut input)?.checked_mul(8)?,
            _ => return None,
        };
        if stack.len() > 64 {
            return None;
        }
        input = input.get(bytes..)?;
    }
    Some(())
}

fn level_bytes(path: &Path) -> Result<Vec<u8>, String> {
    instances::checked_absolute(path)?;
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || crate::resources::linked(&metadata) {
        return Err("世界目录缺少 level.dat".into());
    }
    if metadata.len() > MAX_NBT_BYTES as u64 {
        return Err("level.dat 超出 16 MiB 限制".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_NBT_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_NBT_BYTES {
        return Err("level.dat 超出 16 MiB 限制".into());
    }
    Ok(bytes)
}

fn read_level(path: &Path) -> Result<LevelData, String> {
    parse_level(level_bytes(path)?)
}

fn parse_level(bytes: Vec<u8>) -> Result<LevelData, String> {
    let data = if bytes.starts_with(&[31, 139]) {
        let mut output = Vec::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .take(MAX_NBT_BYTES as u64 + 1)
            .read_to_end(&mut output)
            .map_err(|e| format!("level.dat 解压失败：{e}"))?;
        if output.len() > MAX_NBT_BYTES {
            return Err("level.dat 解压超出 16 MiB 限制".into());
        }
        output
    } else {
        bytes
    };
    check_level_nbt(&data).ok_or("level.dat NBT 无效：标签结构或数量超出限制")?;
    let level: LevelRoot =
        fastnbt::from_bytes(&data).map_err(|e| format!("level.dat NBT 无效：{e}"))?;
    Ok(level.data)
}

fn png_data(path: &Path, limit: u64) -> Result<String, String> {
    instances::checked_absolute(path)?;
    let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(SCREENSHOT_TOO_LARGE.into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    png_preview_data(&bytes, 16384)
}

pub(crate) fn png_preview_data(bytes: &[u8], max_dimension: u32) -> Result<String, String> {
    if bytes.len() < 24 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") || &bytes[12..16] != b"IHDR" {
        return Err(SCREENSHOT_INVALID.into());
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().map_err(|_| "PNG 宽度无效")?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().map_err(|_| "PNG 高度无效")?);
    if width == 0
        || height == 0
        || width > max_dimension
        || height > max_dimension
        || u64::from(width) * u64::from(height) > 64 * 1024 * 1024
    {
        return Err(SCREENSHOT_TOO_LARGE.into());
    }
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(bytes)))
}

const MAX_SKIN_BYTES: u64 = 1024 * 1024;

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

const STEVE_SKIN_PATHS: &[&str] = &[
    "assets/minecraft/textures/entity/player/wide/steve.png",
    "assets/minecraft/textures/entity/steve.png",
];
const ALEX_SKIN_PATHS: &[&str] = &[
    "assets/minecraft/textures/entity/player/slim/alex.png",
    "assets/minecraft/textures/entity/alex.png",
];

fn read_client_skin(mut file: fs::File, entry_paths: &[&str], name: &str) -> Result<Vec<u8>, String> {
    crate::modpacks::preflight_zip_file(&mut file, crate::modpacks::MAX_ZIP_ENTRIES as u64, u64::MAX)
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
fn preview_profile_lock(data_dir: &Path) -> Result<Arc<tokio::sync::Mutex<()>>, String> {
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

fn open_verified_client(download: &minecraft::Download) -> Result<Option<fs::File>, String> {
    use std::io::Seek;
    instances::checked_absolute(&download.path)?;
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

async fn verify_client(file: &minecraft::Download) -> Result<Option<fs::File>, String> {
    let file = file.clone();
    tokio::task::spawn_blocking(move || open_verified_client(&file))
        .await
        .map_err(|error| format!("校验角色预览失败：{error}"))?
}

async fn preview_client_file(
    state: &LauncherState,
    installed: &minecraft::Download,
    cached: &minecraft::Download,
    fetch: impl std::future::Future<Output = Result<(), String>>,
) -> Result<fs::File, String> {
    if let Some(file) = verify_client(installed).await? {
        return Ok(file);
    }
    let lock = preview_profile_lock(&state.data_dir)?;
    let _guard = lock.lock().await;
    if let Some(file) = verify_client(cached).await? {
        return Ok(file);
    }
    // A modified public JAR leaves the verified client under the same basename.
    if let Some(name) = installed.path.file_name() {
        let private = minecraft::Download {
            path: installed.path.with_file_name(".voxelight-client").join(name),
            ..installed.clone()
        };
        if let Some(file) = verify_client(&private).await? {
            return Ok(file);
        }
    }
    fetch.await?;
    verify_client(cached)
        .await?
        .ok_or_else(|| "下载的角色预览客户端未通过 SHA-1 或文件大小校验".into())
}

async fn load_default_skin(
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
    let root = crate::processes::configured_game_root(Path::new(&config.game_directory))?;
    let preview = instances::checked_absolute(&state.data_dir.join("preview-cache"))?;
    let source = crate::source_select::passive_download_source(state, &config.download_source).await?;
    let (source_version, metadata) =
        minecraft::resolve_preview_metadata(state, version_id, &root, &preview, &source)
            .await
            .map_err(|e| format!("解析角色来源版本失败：{e}"))?;
    // A complete version keeps the client under its own name.
    let folder = metadata["_launcherClientId"].as_str().unwrap_or(&source_version);
    let installed = minecraft::download_from(
        &metadata["downloads"]["client"],
        &root,
        Some(&format!("versions/{folder}/{folder}.jar")),
    )
    .map_err(|e| format!("官方客户端下载信息无效：{e}"))?;
    if installed.url.is_empty() || installed.size.unwrap_or(0) == 0 {
        return Err("官方客户端下载必须提供 URL 和有效文件大小".into());
    }
    let cache_name = format!("clients/{}.jar", installed.sha1);
    let cached = minecraft::Download {
        path: safe_join(&preview, &cache_name)?,
        ..installed.clone()
    };
    // Passive preview does not add an active download task, toggle foreground
    // pause/cancel, or write game files. It uses the same bandwidth quota.
    let file = preview_client_file(state, &installed, &cached, async {
        minecraft::ensure_preview_download(state.client()?, &cached, &state.control)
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

fn tree_size(root: &Path) -> Result<u64, String> {
    let mut queue = VecDeque::from([root.to_owned()]);
    let mut count = 0usize;
    let mut total = 0u64;
    while let Some(directory) = queue.pop_front() {
        for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = instances::checked_absolute(&entry.path())?;
            let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            count += 1;
            if count > MAX_WORLD_FILES {
                return Err("存档超过 100000 个文件或目录".into());
            }
            if metadata.is_dir() {
                queue.push_back(entry.path());
            } else if metadata.is_file() {
                total = total.checked_add(metadata.len()).ok_or("存档大小溢出")?;
            } else {
                return Err("存档包含特殊文件".into());
            }
            if total > MAX_WORLD_BYTES {
                return Err("存档超过 32 GiB".into());
            }
        }
    }
    Ok(total)
}

fn world_metadata(folder: &str, level: Result<LevelData, String>) -> World {
    let mut world = World {
        folder_name: folder.into(),
        name: folder.into(),
        last_played: None,
        game_mode: None,
        hardcore: false,
        version_name: None,
        data_version: None,
        size_bytes: 0,
        icon_data_url: None,
        error: None,
        warning: None,
    };
    match level {
        Ok(data) => {
            if !data.name.is_empty() {
                world.name = data.name;
            }
            world.last_played = data.last_played;
            world.game_mode = data.game_type.map(|kind| {
                match kind {
                    0 => "生存",
                    1 => "创造",
                    2 => "冒险",
                    3 => "旁观",
                    _ => "未知",
                }
                .into()
            });
            world.hardcore = data.hardcore == Some(1);
            world.version_name = data.version.and_then(|v| v.name);
            world.data_version = data.data_version;
        }
        Err(error) => world.error = Some(error),
    }
    world
}

fn world_info(root: &Path, folder: &str) -> Result<World, String> {
    validate_id(folder)?;
    if !root.is_dir() {
        return Err("存档目录不存在".into());
    }
    let mut world = world_metadata(folder, read_level(&safe_join(root, "level.dat")?));
    match tree_size(root) {
        Ok(size) => world.size_bytes = size,
        Err(error) => {
            world.warning = Some(error);
        }
    }
    world.icon_data_url = png_data(&safe_join(root, "icon.png")?, 512 * 1024).ok();
    Ok(world)
}

pub(crate) fn quick_play_level(saves: &Path, folder: &str) -> Option<Vec<u8>> {
    validate_id(folder).ok()?;
    if folder.trim() != folder || folder.starts_with(['-', '@']) || folder.starts_with(".world-import-") {
        return None;
    }
    let path = safe_join(saves, folder).ok()?;
    let level = safe_join(&path, "level.dat").ok()?;
    level_bytes(&level).ok()
}

pub(crate) fn quick_play_world(
    saves: &Path, folder: &str, base: &str, expected_data_version: Option<i32>,
) -> Option<(World, [u8; 32])> {
    let bytes = quick_play_level(saves, folder)?;
    let digest = Sha256::digest(&bytes).into();
    let data = parse_level(bytes).ok()?;
    let version = data.version.as_ref()?;
    let data_version = data.data_version?;
    if !(1..=chrono::Utc::now().timestamp_millis()).contains(&data.last_played?)
        || version.name.as_deref() != Some(base)
        || version.snapshot.unwrap_or(0) != 0
        || version.series.as_deref().is_some_and(|series| series != "main")
        || data_version <= 0
        || version.id.is_some_and(|id| id != data_version)
        || expected_data_version.is_some_and(|id| id != data_version)
    {
        return None;
    }
    Some((world_metadata(folder, Ok(data)), digest))
}

pub(crate) fn quick_play_icon(saves: &Path, folder: &str) -> Option<String> {
    let world = safe_join(saves, folder).ok()?;
    png_data(&safe_join(&world, "icon.png").ok()?, 512 * 1024).ok()
}

fn content_entry_name(entry: &fs::DirEntry) -> Option<String> {
    let name = entry.file_name().into_string().ok().filter(|name| validate_id(name).is_ok());
    if name.is_none() {
        eprintln!("[voxelight/content] skipping entry with unsupported name {:?}", entry.file_name());
    }
    name
}

pub(crate) async fn list_worlds_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
) -> Result<Vec<World>, String> {
    let (root, _) = game_root(state, &version_id, instance_id.as_deref())?;
    tokio::task::spawn_blocking(move || {
        let saves = safe_join(&root, "saves")?;
        if !saves.exists() {
            return Ok(Vec::new());
        }
        let mut result = Vec::new();
        for entry in fs::read_dir(&saves).map_err(|e| e.to_string())?.take(2000) {
            let entry = entry.map_err(|e| e.to_string())?;
            let Some(name) = content_entry_name(&entry) else { continue };
            if name.starts_with(".world-import-")
                || !entry.file_type().map_err(|e| e.to_string())?.is_dir()
            {
                continue;
            }
            let path = safe_join(&saves, &name)?;
            if !safe_join(&path, "level.dat")?.is_file() {
                continue;
            }
            result.push(world_info(&path, &name)?);
        }
        result.sort_by(|a, b| b.last_played.cmp(&a.last_played).then(a.name.cmp(&b.name)));
        Ok(result)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) async fn list_world_datapacks_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
) -> Result<Vec<WorldDatapack>, String> {
    let (root, _) = game_root(state, &version_id, instance_id.as_deref())?;
    tokio::task::spawn_blocking(move || list_world_datapacks_in_root(&root, &world_folder))
        .await
        .map_err(|e| e.to_string())?
}

pub(crate) async fn toggle_world_datapack_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    file_name: String,
) -> Result<WorldDatapack, String> {
    let _guard = state.operation.lock().await;
    let (root, instance_id) = game_root(state, &version_id, instance_id.as_deref())?;
    let root = stopped_game_root(state, &root, instance_id.as_deref())?;
    tokio::task::spawn_blocking(move || {
        toggle_world_datapack_in_root(&root, &world_folder, &file_name)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn list_quick_play_worlds(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> AppResult<Vec<QuickPlayWorld>> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        minecraft::quick_play::list(&state, &version_id, instance_id.as_deref())
    })
    .await
    .map_err(|e| expected(e.to_string()))?
    .map_err(expected)
}

#[tauri::command]
pub async fn list_worlds(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> AppResult<Vec<World>> {
    list_worlds_inner(state, version_id, instance_id)
        .await
        .map_err(expected)
}

async fn list_worlds_inner(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> Result<Vec<World>, String> {
    list_worlds_for_state(&state, version_id, instance_id).await
}

pub(crate) fn copy_content(state: &LauncherState, input: impl Read, output: impl Write) -> Result<u64, String> {
    copy_content_checked(state, input, output, |_| Ok(()))
}

fn copy_content_checked(
    state: &LauncherState,
    mut input: impl Read,
    mut output: impl Write,
    mut after_write: impl FnMut(u64) -> Result<(), String>,
) -> Result<u64, String> {
    let mut buffer = [0; 128 * 1024];
    let mut copied = 0;
    loop {
        instances::sync_checkpoint(state)?;
        let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(copied);
        }
        output.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        copied += n as u64;
        after_write(copied)?;
    }
}

fn hash(state: &LauncherState, path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        instances::sync_checkpoint(state)?;
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn backup_world_inner(
    state: &LauncherState,
    root: &Path,
    folder: &str,
    output: &Path,
) -> Result<WorldBackup, String> {
    validate_id(folder)?;
    let world = safe_join(&safe_join(root, "saves")?, folder)?;
    if !safe_join(&world, "level.dat")?.is_file() {
        return Err("世界目录缺少 level.dat".into());
    }
    let output = instances::checked_absolute(&crate::storage::to_process_path(output)?)?;
    let parent = output.parent().ok_or("备份目录无效")?;
    let parent_identity = crate::processes::canonical_game_directory(parent)?;
    let world_identity = crate::processes::canonical_game_directory(&world)?;
    if crate::processes::directory_tail(&parent_identity, &world_identity).is_some() {
        return Err("备份文件不能写入正在备份的世界目录".into());
    }
    if output.exists() {
        return Err("目标文件已存在，原文件未覆盖".into());
    }
    if !output
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
    {
        return Err("世界备份需要保存为 .zip".into());
    }
    let files = instances::collect_files_controlled(&world, Some(state))?;
    let total = files.iter().map(|file| file.size).sum();
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let temporary = safe_join(
        parent,
        &format!(".world-backup-{}.part", uuid::Uuid::new_v4()),
    )?;
    let result = (|| {
        let mut archive = ZipWriter::new(
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)
                .map_err(|e| e.to_string())?,
        );
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .unix_permissions(0o644)
            .large_file(true);
        for file in &files {
            instances::sync_checkpoint(state)?;
            archive
                .start_file(format!("{folder}/{}", file.relative), options)
                .map_err(|e| e.to_string())?;
            let source = fs::File::open(safe_join(&world, &file.relative)?).map_err(|e| e.to_string())?;
            copy_content(state, source, &mut archive)?;
        }
        instances::sync_checkpoint(state)?;
        archive
            .start_file(WORLD_MANIFEST, options)
            .map_err(|e| e.to_string())?;
        let manifest = serde_json::to_vec_pretty(&json!({
            "formatVersion": 1, "worldFolder": folder, "createdAt": chrono::Utc::now().to_rfc3339(), "files": files
        })).map_err(|e| e.to_string())?;
        copy_content(state, manifest.as_slice(), &mut archive)?;
        archive
            .finish()
            .map_err(|e| e.to_string())?
            .sync_all()
            .map_err(|e| e.to_string())?;
        inspect_world_archive_structure(&temporary)?;
        if instances::collect_files_controlled(&world, Some(state))? != files {
            return Err("备份期间世界发生变化，请退出游戏后重试；原世界未改变".into());
        }
        if output.exists() {
            return Err("备份期间出现同名目标文件，未覆盖".into());
        }
        instances::sync_checkpoint(state)?;
        instances::publish_archive_file(&temporary, &output)
            .map_err(|error| format!("无法提交备份：{error}"))?;
        Ok(WorldBackup {
            path: output.to_string_lossy().into_owned(),
            files: files.len(),
            size_bytes: total,
        })
    })();
    if result.is_err() {
        // A refused backup does not leave its staging `.part` file behind.
        let _ = fs::remove_file(&temporary);
    }
    // Never remove a selected output or source world on any error.
    result
}

#[tauri::command]
pub async fn backup_world(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    output_path: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<WorldBackup> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let output_path = crate::storage::display_profile_path(&grants.consume(PathUse::WorldWrite, &output_path, &window)?);
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            let task = state
                .control
                .begin("world-backup", &world_folder, "备份世界")?;
            let shared = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || {
                backup_world_inner(&shared, &root, &world_folder, Path::new(&output_path))
            })
            .await
            .unwrap_or_else(|error| Err(error.to_string()));
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            if let Ok(backup) = &result {
                minecraft::log(
                    &app,
                    &state,
                    "info",
                    format!("世界备份已保存：{}", backup.path),
                );
            }
            result.map_err(crate::errors::expected)
        })
        .await
}

#[cfg(test)]
fn inspect_world_archive(path: &Path) -> Result<String, String> {
    inspect_world_archive_limits(path, MAX_WORLD_FILES, MAX_WORLD_BYTES)
}

fn inspect_world_archive_structure(path: &Path) -> Result<String, String> {
    inspect_world_archive_limits_plan(path, MAX_WORLD_FILES, MAX_WORLD_BYTES, false)
        .map(|(prefix, _)| prefix)
}

#[cfg(test)]
fn inspect_world_archive_limits(path: &Path, max_files: usize, max_bytes: u64) -> Result<String, String> {
    inspect_world_archive_limits_plan(path, max_files, max_bytes, true)
        .map(|(prefix, _)| prefix)
}

fn inspect_world_archive_limits_plan(
    path: &Path,
    max_files: usize,
    max_bytes: u64,
    check_ratio: bool,
) -> Result<(String, u64), String> {
    instances::checked_absolute(path)?;
    let zip_size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if zip_size > MAX_WORLD_BYTES + MAX_WORLD_MANIFEST_BYTES {
        return Err("世界 ZIP 超过 32 GiB".into());
    }
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    crate::modpacks::preflight_zip_file(
        &mut file,
        u64::try_from(max_files).unwrap_or(u64::MAX).saturating_add(1),
        u64::MAX,
    )
    .map_err(|error| match error {
        crate::modpacks::ZipPreflightError::TooManyEntries => "ZIP 条目超过 100000 个".to_owned(),
        crate::modpacks::ZipPreflightError::DirectoryTooLarge
        | crate::modpacks::ZipPreflightError::Invalid => "文件不是有效 ZIP 压缩包".to_owned(),
    })?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    if archive.len() > max_files + 1 {
        return Err("ZIP 条目超过 100000 个".into());
    }
    let mut names = HashSet::new();
    let mut total = 0u64;
    let mut manifest = None;
    let mut candidates = Vec::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let entry_name = entry.name().map_err(|e| e.to_string())?;
        let name = entry_name.trim_end_matches('/');
        if name.is_empty() {
            continue;
        }
        safe_join(Path::new("validation-root"), name)?;
        if !names.insert(name.to_ascii_lowercase()) {
            return Err("ZIP 包含重复或仅大小写不同的路径".into());
        }
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err("世界 ZIP 不允许符号链接".into());
        }
        total = total.checked_add(entry.size()).ok_or("世界 ZIP 大小溢出")?;
        if entry_name == WORLD_MANIFEST && !entry.is_dir()
            && entry.size() <= MAX_WORLD_MANIFEST_BYTES && entry.compressed_size() <= MAX_WORLD_MANIFEST_BYTES
        {
            manifest = Some((entry.size(), entry.compressed_size()));
        }
        if check_ratio
            && !entry.is_dir()
            && crate::modpacks::suspicious_ratio(entry.size(), entry.compressed_size())
        {
            return Err("ZIP 压缩比例异常，拒绝解压".into());
        }
        if !entry.is_dir() && (name == "level.dat" || name.ends_with("/level.dat")) {
            candidates.push(name.trim_end_matches("level.dat").to_owned());
        }
    }
    candidates.sort_by_key(|prefix| prefix.matches('/').count());
    let prefix = candidates
        .first()
        .ok_or("ZIP 中未找到 Java 版 level.dat，不是可导入的世界")?
        .clone();
    if candidates
        .iter()
        .skip(1)
        .any(|candidate| candidate.matches('/').count() == prefix.matches('/').count())
    {
        return Err("ZIP 包含多个世界，请分别导入单个世界".into());
    }
    // Only the root manifest outside the imported directory is launcher overhead.
    let manifest = manifest.filter(|_| !prefix.is_empty());
    if archive.len() > max_files + usize::from(manifest.is_some()) {
        return Err("ZIP 条目超过 100000 个".into());
    }
    let (size, compressed) = manifest.unwrap_or_default();
    if total - size > max_bytes {
        return Err("世界 ZIP 解压超过 32 GiB".into());
    }
    if zip_size > MAX_WORLD_BYTES + compressed {
        return Err("世界 ZIP 超过 32 GiB".into());
    }
    let expanded = total - size;
    if check_ratio && crate::modpacks::suspicious_ratio(expanded, zip_size) {
        return Err("ZIP 压缩比例异常，拒绝解压".into());
    }
    Ok((prefix, expanded))
}

fn copy_world_files(
    state: &LauncherState,
    source: &Path,
    target: &Path,
    files: &[instances::FileRecord],
) -> Result<(), String> {
    // Minecraft treats level.dat as the publication marker, even during a fallback copy.
    let pending = safe_join(target, &format!(".world-import-{}.part", uuid::Uuid::new_v4()))?;
    for file in files {
        instances::sync_checkpoint(state)?;
        let from = safe_join(source, &file.relative)?;
        let to = if file.relative == "level.dat" {
            pending.clone()
        } else {
            safe_join(target, &file.relative)?
        };
        fs::create_dir_all(to.parent().ok_or("ZIP 路径无效")?).map_err(|e| e.to_string())?;
        let input = fs::File::open(from).map_err(|e| e.to_string())?;
        let mut output = fs::File::create_new(&to).map_err(|e| e.to_string())?;
        let copied = copy_content(state, input.take(file.size + 1), &mut output)?;
        output.sync_all().map_err(|e| e.to_string())?;
        drop(output);
        if copied != file.size || hash(state, &to)? != file.sha256 {
            return Err(instances::COPY_MISMATCH.into());
        }
    }
    if instances::collect_files_controlled(source, Some(state))? != files {
        return Err(instances::COPY_CHANGED.into());
    }
    let level = safe_join(target, "level.dat")?;
    instances::sync_checkpoint(state)?;
    instances::publish_archive_file(&pending, &level).map_err(|e| e.to_string())
}

fn copy_world_fallback(
    state: &LauncherState,
    root: &Path,
    source: &Path,
    destination: &Path,
    files: &[instances::FileRecord],
) -> Result<(), String> {
    let outside = safe_join(root, &format!(".world-import-{}", uuid::Uuid::new_v4()))?;
    if let Ok(mut staged) = instances::StagingDirectory::create(outside) {
        copy_world_files(state, source, staged.path(), files)?;
        instances::sync_checkpoint(state)?;
        if instances::rename_owned_directory(staged.path(), destination).is_ok() {
            staged.preserve();
            return Ok(());
        }
    }

    // Some Windows volumes refuse directory renames even for a fresh staging directory.
    let mut owned = instances::StagingDirectory::create(destination.to_owned())?;
    copy_world_files(state, source, owned.path(), files)?;
    owned.preserve();
    Ok(())
}

fn import_world_inner(
    state: &LauncherState,
    root: &Path,
    path: &Path,
    name: Option<String>,
) -> Result<World, String> {
    let (prefix, expanded_bytes) = inspect_world_archive_limits_plan(
        path,
        MAX_WORLD_FILES,
        MAX_WORLD_BYTES,
        true,
    )?;
    let saves = safe_join(root, "saves")?;
    let mut folder = name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            prefix
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| {
            path.file_stem()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "导入的世界".into());
    validate_id(&folder)?;
    if safe_join(&saves, &folder)?.exists() {
        if name.as_deref().is_some_and(|name| !name.trim().is_empty()) {
            return Err("同名世界已存在，请使用新的世界目录名".into());
        }
        folder = format!(
            "{folder}-import-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        );
    }
    let destination = safe_join(&saves, &folder)?;
    crate::adopt::require_import_space(expanded_bytes, instances::available_space(&root))?;
    // Keep unfinished worlds outside saves, on the same volume.
    let stage = safe_join(root, &format!(".world-import-{}", uuid::Uuid::new_v4()))?;
    let mut staged = instances::StagingDirectory::create(stage)?;
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    crate::modpacks::preflight_zip_file(
        &mut file,
        u64::try_from(MAX_WORLD_FILES).unwrap_or(u64::MAX).saturating_add(1),
        u64::MAX,
    )
    .map_err(|error| match error {
        crate::modpacks::ZipPreflightError::TooManyEntries => "ZIP 条目超过 100000 个".to_owned(),
        crate::modpacks::ZipPreflightError::DirectoryTooLarge
        | crate::modpacks::ZipPreflightError::Invalid => "文件不是有效 ZIP 压缩包".to_owned(),
    })?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut written = 0u64;
    let mut next_space_check = 0u64;
    for index in 0..archive.len() {
        instances::sync_checkpoint(state)?;
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let entry_name = entry.name().map_err(|e| e.to_string())?;
        let Some(relative) = entry_name.strip_prefix(&prefix).map(str::to_owned) else {
            continue;
        };
        if relative.is_empty() || entry.is_dir() {
            continue;
        }
        let target = safe_join(staged.path(), &relative)?;
        fs::create_dir_all(target.parent().ok_or("ZIP 路径无效")?).map_err(|e| e.to_string())?;
        let expected = entry.size();
        let mut output = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(target)
            .map_err(|e| e.to_string())?;
        let before = written;
        let copied = copy_content_checked(
            state,
            entry.by_ref().take(expected + 1),
            &mut output,
            |chunk_copied| {
                written = before
                    .checked_add(chunk_copied)
                    .ok_or("世界 ZIP 大小溢出")?;
                if written >= next_space_check {
                    next_space_check = written.saturating_add(4 * 1024 * 1024);
                    let remaining = expanded_bytes.saturating_sub(written);
                    crate::adopt::require_import_space(
                        remaining,
                        instances::available_space(&root),
                    )?;
                }
                Ok(())
            },
        )?;
        if copied != expected {
            return Err("世界 ZIP 解压长度与清单不符，原世界未改变".into());
        }
        written = before
            .checked_add(copied)
            .ok_or("世界 ZIP 大小溢出")?;
        if written > expanded_bytes {
            return Err("世界 ZIP 解压超过 32 GiB".into());
        }
        output.sync_all().map_err(|e| e.to_string())?;
    }
    instances::sync_checkpoint(state)?;
    let mut world = world_info(staged.path(), &folder)?;
    if let Some(error) = world.error.take() {
        return Err(error);
    }
    instances::sync_checkpoint(state)?;
    fs::create_dir_all(&saves).map_err(|e| e.to_string())?;
    if destination.exists() {
        staged.preserve();
        return Err("导入期间出现同名世界，未覆盖；暂存副本保留".into());
    }
    if let Err(error) = instances::rename_owned_directory(staged.path(), &destination) {
        let files = instances::collect_files_controlled(staged.path(), Some(state))?;
        if let Err(copy_error) = copy_world_fallback(state, root, staged.path(), &destination, &files) {
            if copy_error == crate::downloads::CANCELLED {
                return Err(copy_error);
            }
            staged.preserve();
            return Err(format!(
                "世界目录提交失败（{error}），校验复制也失败（{copy_error}）；暂存副本保留于 {}",
                staged.path().display()
            ));
        }
        // The verified fallback succeeds even when Windows disallows renaming a
        // newly created directory. Preserve its source instead of changing ACLs.
        world.warning = Some(format!(
            "Windows 拒绝目录改名，已用校验复制导入；恢复用暂存副本保留于 {}",
            staged.path().display()
        ));
    }
    staged.preserve();
    Ok(world)
}

#[tauri::command]
pub async fn import_world(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    path: String,
    name: Option<String>,
    request_id: Option<String>,
) -> crate::errors::AppResult<World> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let path = crate::storage::display_profile_path(&grants.consume(PathUse::WorldRead, &path, &window)?);
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let path = instances::checked_absolute(Path::new(&path))?;
            if !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
            {
                return Err("请选择 Java 世界 .zip 文件".into());
            }
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            let task = state.control.begin("world-import", &version_id, "导入世界")?;
            let shared = state.inner().clone();
            let result =
                tokio::task::spawn_blocking(move || import_world_inner(&shared, &root, &path, name))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()));
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result.map_err(crate::errors::expected)
        })
        .await
}

#[tauri::command]
pub async fn list_screenshots(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> Result<Vec<Screenshot>, String> {
    let (game, _) = game_root(&state, &version_id, instance_id.as_deref())?;
    let root = safe_join(&game, "screenshots")?;
    list_screenshots_in_root(&root)
}

fn list_screenshots_in_root(root: &Path) -> Result<Vec<Screenshot>, String> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| e.to_string())?.take(5000) {
        let entry = entry.map_err(|e| e.to_string())?;
        let Some(file_name) = content_entry_name(&entry) else { continue };
        if !file_name.to_ascii_lowercase().ends_with(".png") {
            continue;
        }
        let path = safe_join(root, &file_name)?;
        let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
        if metadata.is_file() {
            result.push(Screenshot {
                file_name,
                size_bytes: metadata.len(),
                modified_at: metadata
                    .modified()
                    .ok()
                    .map(|time| chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339()),
            });
        }
    }
    result.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
    result.truncate(200);
    Ok(result)
}

#[tauri::command]
pub async fn read_screenshot(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    file_name: String,
) -> AppResult<ScreenshotData> {
    let (game, _) = game_root(&state, &version_id, instance_id.as_deref())?;
    validate_id(&file_name)?;
    if !file_name.to_ascii_lowercase().ends_with(".png") {
        return Err("只能预览 screenshots 目录中的 PNG".into());
    }
    let path = safe_join(&game, &format!("screenshots/{file_name}"))?;
    let data_url = tokio::task::spawn_blocking(move || png_data(&path, 20 * 1024 * 1024))
        .await
        .map_err(|e| e.to_string())??;
    Ok(ScreenshotData { file_name, data_url })
}

fn import_verified_files<T>(
    state: &LauncherState,
    plan: &[LocalImport],
    kind: &str,
    exists: impl Fn(&str) -> String,
    inspect: impl Fn(&LocalImport, &Path) -> Result<T, String>,
) -> Result<Vec<T>, (String, Vec<String>)> {
    let mut staged = Vec::with_capacity(plan.len());
    let mut published = 0;
    let result = (|| -> Result<Vec<T>, String> {
        let mut entries = Vec::with_capacity(plan.len());
        for item in plan {
            let expected = hash(state, &item.source)?;
            fs::create_dir_all(item.destination.parent().ok_or("文件名无效")?).map_err(|e| e.to_string())?;
            let temporary = item.destination.with_file_name(format!(".{kind}-import-{}.part", uuid::Uuid::new_v4()));
            let mut output = fs::File::create_new(&temporary).map_err(|e| e.to_string())?;
            staged.push((temporary.clone(), expected.clone()));
            let input = fs::File::open(&item.source).map_err(|e| e.to_string())?;
            copy_content(state, input, &mut output)?;
            output.sync_all().map_err(|e| e.to_string())?;
            drop(output);
            if hash(state, &temporary)? != expected || hash(state, &item.source)? != expected {
                return Err("复制期间源资源发生变化，现有资源未覆盖".into());
            }
            entries.push(inspect(item, &temporary)?);
        }
        for (item, (temporary, _)) in plan.iter().zip(&staged) {
            instances::sync_checkpoint(state)?;
            instances::publish_archive_file(temporary, &item.destination).map_err(|e| {
                if item.destination.exists() { exists(&item.name) } else { e.to_string() }
            })?;
            published += 1;
        }
        Ok(entries)
    })();
    result.map_err(|error| {
        let mut remaining = Vec::new();
        for (index, (item, (temporary, digest))) in plan.iter().zip(staged).enumerate() {
            let path = if index < published {
                // Rollback must ignore cancellation and leave replaced files alone.
                if reject_path_links(&item.destination).is_err() || instances::sha256(&item.destination) != Ok(digest) {
                    continue;
                }
                &item.destination
            } else {
                &temporary
            };
            if let Err(e) = retry_transient_io(|| fs::remove_file(path)) {
                if index < published && e.kind() != std::io::ErrorKind::NotFound {
                    remaining.push(item.name.clone());
                }
                eprintln!("[voxelight/content] could not remove {kind} import: {e}");
            }
        }
        (error, remaining)
    })
}

pub(crate) const RESOURCE_EXISTS_SUFFIX: &str = " 已存在，未覆盖现有资源";
pub(crate) const RESOURCE_NOT_ZIP_SUFFIX: &str = " 不是有效的 JAR/ZIP";
pub(crate) const RESOURCE_TYPE_UNKNOWN_SUFFIX: &str = " 不是可识别的模组、资源包或光影包，请选择对应分类后再导入";

/// The folder a file of this type belongs in and the extension it must have.
fn local_resource_target(resource_type: &str) -> Option<(&'static str, &'static str)> {
    match resource_type {
        "mod" => Some(("mods", "jar")),
        "resourcepack" => Some(("resourcepacks", "zip")),
        "shader" => Some(("shaderpacks", "zip")),
        _ => None,
    }
}

/// Files dropped on a list that shows every type: what each one is, read from the file.
fn detected_resource_type(archive: &ZipArchive<fs::File>, path: &Path) -> Option<&'static str> {
    if path.extension()?.eq_ignore_ascii_case("jar") {
        return Some("mod");
    }
    // A resource pack can hold core shaders, but only below assets/; a root shaders/ is a shader pack.
    if archive.file_names().flatten().any(|name| name.starts_with("shaders/")) {
        return Some("shader");
    }
    archive.file_names().flatten().any(|name| name == "pack.mcmeta").then_some("resourcepack")
}

struct LocalImport {
    source: PathBuf,
    destination: PathBuf,
    name: String,
    size: u64,
}

fn mixed_local_import(paths: &[String]) -> bool {
    let has = |extension: &str| paths.iter().any(|path| {
        Path::new(path).extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    });
    has("jar") && has("zip")
}

/// Checks every file before the first one is copied. "auto" sorts each into its own folder.
fn plan_local_imports(root: &Path, paths: &[String], resource_type: &str) -> Result<Vec<LocalImport>, String> {
    let mut plan = Vec::new();
    let mut destinations = HashSet::new();
    let mixed = mixed_local_import(paths);
    for path in paths {
        let source = instances::checked_absolute(Path::new(path))?;
        let metadata = fs::metadata(&source).map_err(|e| e.to_string())?;
        if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 * 1024 {
            return Err("本地资源必须为不超过 2 GiB 的普通文件".into());
        }
        let name = source.file_name().ok_or("文件名无效")?.to_string_lossy().into_owned();
        validate_id(&name)?;
        let archive = || {
            let mut file = fs::File::open(&source).map_err(|e| e.to_string())?;
            crate::modpacks::preflight_zip_file(
                &mut file,
                crate::modpacks::MAX_ZIP_ENTRIES as u64,
                u64::MAX,
            )
            .map_err(|error| match error {
                crate::modpacks::ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".to_owned(),
                crate::modpacks::ZipPreflightError::DirectoryTooLarge
                | crate::modpacks::ZipPreflightError::Invalid => {
                    format!("{name}{RESOURCE_NOT_ZIP_SUFFIX}")
                }
            })?;
            ZipArchive::new(file).map_err(|_| format!("{name}{RESOURCE_NOT_ZIP_SUFFIX}"))
        };
        let selected = local_resource_target(resource_type);
        let detect = resource_type == "auto" || (mixed && selected.is_some_and(|(_, extension)| {
            !source.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        }));
        let (folder, extension) = if detect {
            detected_resource_type(&archive()?, &source)
                .and_then(local_resource_target)
                .ok_or_else(|| format!("{name}{RESOURCE_TYPE_UNKNOWN_SUFFIX}"))?
        } else {
            selected.ok_or("不支持的本地资源类型")?
        };
        if !source.extension().is_some_and(|value| value.eq_ignore_ascii_case(extension)) {
            return Err(format!("该分类只接受 .{extension} 文件"));
        }
        if !destinations.insert((folder, name.to_lowercase())) {
            return Err("所选文件包含重复名称".into());
        }
        let destination = safe_join(&safe_join(root, folder)?, &name)?;
        if destination.exists() {
            return Err(format!("{name}{RESOURCE_EXISTS_SUFFIX}"));
        }
        if !detect {
            archive()?;
        }
        plan.push(LocalImport { source, destination, name, size: metadata.len() });
    }
    Ok(plan)
}

#[tauri::command]
pub async fn import_local_resources(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    paths: Vec<String>,
    resource_type: String,
    request_id: Option<String>,
) -> AppResult<Vec<ImportedResource>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let paths = grants.consume_resources(&paths, &window)?
                .into_iter()
                .map(|path| crate::storage::display_profile_path(&path))
                .collect::<Vec<_>>();
            let folders = match resource_type.as_str() {
                "shader" if mixed_local_import(&paths) => vec!["mods", "shaderpacks"],
                "resourcepack" if mixed_local_import(&paths) => vec!["mods", "resourcepacks"],
                "mod" if mixed_local_import(&paths) => vec!["mods", "resourcepacks", "shaderpacks"],
                "auto" => vec!["mods", "resourcepacks", "shaderpacks"],
                kind => vec![local_resource_target(kind).ok_or("不支持的本地资源类型")?.0],
            };
            if paths.is_empty() || paths.len() > 100 {
                return Err("一次请选择 1–100 个资源文件".into());
            }
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            for folder in folders {
                let directory = safe_join(&root, folder)?;
                crate::resources::resource_transactions::require_no_pending(&directory)?;
            }
            let task = state
                .control
                .begin("local-resource-import", &version_id, "导入本地资源")?;
            let shared = state.inner().clone();
            let result = tokio::task::spawn_blocking(move || {
                let plan = plan_local_imports(&root, &paths, &resource_type)?;
                copy_local_imports(&shared, plan)
            })
            .await
            .unwrap_or_else(|error| Err(expected(error.to_string())));
            let failure = result.as_ref().err().map(|error| error.detail.as_deref().unwrap_or(&error.code));
            state.control.finish(&task, failure);
            result
        })
        .await
}

fn copy_local_imports(state: &LauncherState, plan: Vec<LocalImport>) -> AppResult<Vec<ImportedResource>> {
    import_verified_files(
        state, &plan, "resource", |name| format!("{name}{RESOURCE_EXISTS_SUFFIX}"),
        |item, temporary| {
            let mut file = fs::File::open(temporary).map_err(|e| e.to_string())?;
            crate::modpacks::preflight_zip_file(
                &mut file,
                crate::modpacks::MAX_ZIP_ENTRIES as u64,
                u64::MAX,
            )
            .map_err(|error| match error {
                crate::modpacks::ZipPreflightError::TooManyEntries => "ZIP 文件数量超过限制".to_owned(),
                crate::modpacks::ZipPreflightError::DirectoryTooLarge
                | crate::modpacks::ZipPreflightError::Invalid => {
                    format!("{}{RESOURCE_NOT_ZIP_SUFFIX}", item.name)
                }
            })?;
            ZipArchive::new(file).map_err(|_| format!("{}{RESOURCE_NOT_ZIP_SUFFIX}", item.name))?;
            Ok(ImportedResource {
                file_name: item.name.clone(),
                path: crate::storage::display_profile_path(&item.destination),
                size_bytes: item.size,
            })
        },
    ).map_err(|(error, imported)| expected(error).with_param("imported", imported))
}

fn reject_path_links(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("资源路径不安全".into());
    }
    for component in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(component) {
            if crate::resources::linked(&metadata) {
                return Err("资源路径不安全".into());
            }
        }
    }
    Ok(())
}

fn world_datapacks_dir(root: &Path, world_folder: &str) -> Result<PathBuf, String> {
    validate_id(world_folder)?;
    reject_path_links(root)?;
    let saves = safe_join(root, "saves")?;
    reject_path_links(&saves)?;
    let world = safe_join(&saves, world_folder)?;
    reject_path_links(&world)?;
    let level = safe_join(&world, "level.dat")?;
    let level_meta = fs::symlink_metadata(&level).map_err(|_| "世界目录缺少 level.dat".to_string())?;
    if crate::resources::linked(&level_meta) || !level_meta.is_file() {
        return Err("世界目录缺少 level.dat".into());
    }
    let datapacks = safe_join(&world, "datapacks")?;
    reject_path_links(&datapacks)?;
    Ok(datapacks)
}

fn extract_mc_text(value: &serde_json::Value, out: &mut String, depth: usize) {
    if depth > 16 || out.len() >= 240 {
        return;
    }
    match value {
        serde_json::Value::String(text) => out.push_str(text),
        serde_json::Value::Array(items) => {
            for item in items {
                extract_mc_text(item, out, depth + 1);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(serde_json::Value::as_str) {
                out.push_str(text);
            } else if let Some(text) = map.get("translate").and_then(serde_json::Value::as_str) {
                out.push_str(text);
            }
            if let Some(extra) = map.get("extra") {
                extract_mc_text(extra, out, depth + 1);
            }
        }
        _ => {}
    }
}

fn strip_section_codes(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '§' {
            let _ = chars.next();
            continue;
        }
        cleaned.push(ch);
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn parse_pack_mcmeta(bytes: &[u8]) -> Option<(Option<String>, Option<i64>)> {
    let trimmed = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let json = serde_json::from_slice::<serde_json::Value>(trimmed).ok()?;
    let pack = json.get("pack")?.as_object()?;
    let description = pack.get("description").and_then(|value| {
        let mut raw = String::new();
        extract_mc_text(value, &mut raw, 0);
        let text = strip_section_codes(&raw);
        if text.is_empty() {
            None
        } else {
            Some(text.chars().take(240).collect())
        }
    });
    let pack_format = pack
        .get("pack_format")
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            pack.get("min_format").and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_array().and_then(|a| a.first()).and_then(serde_json::Value::as_i64))
            })
        });
    Some((description, pack_format))
}

fn read_zip_pack_mcmeta(path: &Path) -> Result<Option<(Option<String>, Option<i64>)>, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    if crate::modpacks::preflight_zip_file(
        &mut file,
        crate::modpacks::MAX_ZIP_ENTRIES as u64,
        u64::MAX,
    )
    .is_err()
    {
        return Ok(None);
    }
    let mut archive = match ZipArchive::new(file) {
        Ok(archive) => archive,
        Err(_) => return Ok(None),
    };
    let Ok(entry) = archive.by_name("pack.mcmeta") else {
        return Ok(None);
    };
    let size = entry.size();
    if entry.is_dir() || size > MAX_PACK_MCMETA_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    entry
        .take(MAX_PACK_MCMETA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DATAPACK_INVALID.to_string())?;
    if bytes.len() as u64 != size {
        return Ok(None);
    }
    Ok(parse_pack_mcmeta(&bytes))
}

fn dir_size_bounded(root: &Path) -> Result<u64, String> {
    let mut total = 0u64;
    let mut count = 0usize;
    let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
    while let Some((dir, depth)) = queue.pop_front() {
        if depth > MAX_DATAPACK_DIR_DEPTH {
            return Err("资源路径不安全".into());
        }
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = match entry {
                Ok(entry) => entry,
                // A scanner copy can disappear between read_dir and the next
                // iteration; the folder is still the same pack.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            #[cfg(test)]
            if crate::parts::scanner_copy(&entry.file_name().to_string_lossy()) {
                continue;
            }
            let path = entry.path();
            let meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            if crate::resources::linked(&meta) {
                continue;
            }
            count += 1;
            if count > MAX_DATAPACK_DIR_FILES {
                return Ok(total);
            }
            if meta.is_dir() {
                queue.push_back((path, depth + 1));
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Ok(total)
}

/// The top-level manifests of a directory pack, looked at without changing
/// anything. Only plain files count; a link or folder under either name is
/// never followed.
struct DirManifests {
    active: PathBuf,
    disabled: PathBuf,
    active_meta: Option<fs::Metadata>,
    disabled_meta: Option<fs::Metadata>,
}

impl DirManifests {
    fn read(dir: &Path) -> Result<Self, String> {
        let active = safe_join(dir, "pack.mcmeta")?;
        let disabled = safe_join(dir, "pack.mcmeta.disabled")?;
        let active_meta = fs::symlink_metadata(&active).ok();
        let disabled_meta = fs::symlink_metadata(&disabled).ok();
        Ok(Self { active, disabled, active_meta, disabled_meta })
    }

    fn plain(meta: Option<&fs::Metadata>) -> Option<&fs::Metadata> {
        meta.filter(|stat| !crate::resources::linked(stat) && stat.is_file())
    }

    /// Whether the game loads the folder: it has a plain `pack.mcmeta`.
    fn loaded(&self) -> bool {
        Self::plain(self.active_meta.as_ref()).is_some()
    }

    /// The manifest the description comes from (the loaded one, else the
    /// disabled one); None when the folder is not a data pack at all.
    fn readable(&self) -> Option<(&Path, &fs::Metadata)> {
        Self::plain(self.active_meta.as_ref())
            .map(|meta| (self.active.as_path(), meta))
            .or_else(|| Self::plain(self.disabled_meta.as_ref()).map(|meta| (self.disabled.as_path(), meta)))
    }

    /// Before renaming: anything under either name must be a plain file, so a
    /// rename never replaces or follows something else.
    fn require_plain(&self) -> Result<(), String> {
        for meta in [&self.active_meta, &self.disabled_meta].into_iter().flatten() {
            if Self::plain(Some(meta)).is_none() {
                return Err("资源路径不安全".into());
            }
        }
        Ok(())
    }
}

fn read_datapack_entry(path: &Path, file_name: &str) -> Result<Option<WorldDatapack>, String> {
    if file_name.starts_with(".datapack-import-") {
        return Ok(None);
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if crate::resources::linked(&meta) {
        return Ok(None);
    }
    let lower = file_name.to_ascii_lowercase();
    if meta.is_file() {
        // Minecraft looks for the exact lowercase suffix `.zip`; only a
        // `*.zip.disabled` name is a disabled pack. A `*.ZIP` written by older
        // launcher versions is listed as disabled and re-normalized on enable
        // instead of being reported as an enabled pack the game never loads.
        let (enabled, base) = if lower.ends_with(".zip.disabled") {
            (false, &file_name[..file_name.len() - ".zip.disabled".len()])
        } else if file_name.ends_with(".zip") {
            (true, &file_name[..file_name.len() - ".zip".len()])
        } else if lower.ends_with(".zip") {
            (false, &file_name[..file_name.len() - ".zip".len()])
        } else {
            return Ok(None);
        };
        if base.is_empty() {
            return Ok(None);
        }
        let (description, pack_format) = read_zip_pack_mcmeta(path).ok().flatten().unwrap_or_default();
        return Ok(Some(WorldDatapack {
            file_name: file_name.to_owned(),
            name: base.to_owned(),
            is_directory: false,
            enabled,
            size_bytes: meta.len(),
            description,
            pack_format,
        }));
    }
    if meta.is_dir() {
        // Minecraft loads a directory pack exactly when it has a top-level
        // `pack.mcmeta`, whatever the folder is called. So the list reports
        // that file, not the name: a `<name>.disabled` folder that still holds
        // `pack.mcmeta` (left by an older launcher or an interrupted toggle)
        // is enabled, and a folder holding only `pack.mcmeta.disabled` is
        // disabled. Reading never renames anything; the toggle repairs both.
        let manifests = DirManifests::read(path)?;
        let Some((read_path, metadata)) = manifests.readable() else {
            return Ok(None);
        };
        let enabled = manifests.loaded();
        let base = if lower.ends_with(".disabled") {
            &file_name[..file_name.len() - ".disabled".len()]
        } else {
            file_name
        };
        if base.is_empty() {
            return Ok(None);
        }
        let (description, pack_format) = if metadata.len() <= MAX_PACK_MCMETA_BYTES {
            fs::read(read_path)
                .ok()
                .and_then(|bytes| parse_pack_mcmeta(&bytes))
                .unwrap_or_default()
        } else {
            (None, None)
        };
        return Ok(Some(WorldDatapack {
            file_name: file_name.to_owned(),
            name: base.to_owned(),
            is_directory: true,
            enabled,
            size_bytes: dir_size_bounded(path)?,
            description,
            pack_format,
        }));
    }
    Ok(None)
}

fn remove_datapack_dir(dir: &Path) -> Result<(), String> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    let mut queue = VecDeque::from([(dir.to_path_buf(), 0usize)]);
    while let Some((current, depth)) = queue.pop_front() {
        if depth > MAX_DATAPACK_DIR_DEPTH {
            return Err("资源路径不安全".into());
        }
        let meta = fs::symlink_metadata(&current).map_err(|e| e.to_string())?;
        if crate::resources::linked(&meta) || !meta.is_dir() {
            return Err("资源路径不安全".into());
        }
        dirs.push(current.clone());
        for entry in fs::read_dir(&current).map_err(|e| e.to_string())? {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            let path = entry.path();
            let entry_meta = match fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.to_string()),
            };
            if crate::resources::linked(&entry_meta) {
                return Err("资源路径不安全".into());
            }
            if files.len() + dirs.len() >= MAX_DATAPACK_DIR_FILES {
                return Err("资源路径不安全".into());
            }
            if entry_meta.is_dir() {
                queue.push_back((path, depth + 1));
            } else if entry_meta.is_file() {
                files.push(path);
            } else {
                return Err("资源路径不安全".into());
            }
        }
    }
    for file in files {
        retry_transient_io(|| fs::remove_file(&file)).map_err(|e| e.to_string())?;
    }
    for folder in dirs.into_iter().rev() {
        retry_transient_io(|| fs::remove_dir(&folder)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn list_world_datapacks_in_root(root: &Path, world_folder: &str) -> Result<Vec<WorldDatapack>, String> {
    let datapacks = world_datapacks_dir(root, world_folder)?;
    if !datapacks.exists() {
        return Ok(Vec::new());
    }
    let meta = fs::symlink_metadata(&datapacks).map_err(|e| e.to_string())?;
    if crate::resources::linked(&meta) || !meta.is_dir() {
        return Err("资源路径不安全".into());
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(&datapacks).map_err(|e| e.to_string())?.take(2000) {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if validate_id(&file_name).is_err() {
            continue;
        }
        let path = safe_join(&datapacks, &file_name)?;
        if let Some(pack) = read_datapack_entry(&path, &file_name)? {
            items.push(pack);
        }
    }
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    Ok(items)
}

/// The destination name of an imported datapack ZIP: the same stem, with the
/// suffix lowercased exactly as Minecraft's case-sensitive discovery expects.
fn datapack_zip_name(file_name: &str) -> Result<String, String> {
    let (stem, extension) = file_name.rsplit_once('.').ok_or_else(|| DATAPACK_INVALID.to_string())?;
    if stem.is_empty() || !extension.eq_ignore_ascii_case("zip") {
        return Err(DATAPACK_INVALID.into());
    }
    Ok(format!("{stem}.zip"))
}

fn import_world_datapacks_in_root(
    state: &LauncherState,
    root: &Path,
    world_folder: &str,
    paths: Vec<String>,
) -> Result<Vec<WorldDatapack>, String> {
    if paths.is_empty() || paths.len() > 100 {
        return Err(DATAPACK_INVALID.into());
    }
    let datapacks = world_datapacks_dir(root, world_folder)?;
    if datapacks.exists() {
        let meta = fs::symlink_metadata(&datapacks).map_err(|e| e.to_string())?;
        if crate::resources::linked(&meta) || !meta.is_dir() {
            return Err("资源路径不安全".into());
        }
    }
    let mut plan = Vec::with_capacity(paths.len());
    let mut seen = HashSet::new();
    for raw in paths {
        let source = instances::checked_absolute(Path::new(&raw))?;
        let meta = fs::symlink_metadata(&source).map_err(|e| e.to_string())?;
        if crate::resources::linked(&meta)
            || !meta.is_file()
            || meta.len() > 2 * 1024 * 1024 * 1024
        {
            return Err(DATAPACK_INVALID.into());
        }
        if !source
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            return Err(DATAPACK_INVALID.into());
        }
        let file_name = source
            .file_name()
            .ok_or_else(|| DATAPACK_INVALID.to_string())?
            .to_string_lossy()
            .into_owned();
        // Minecraft only discovers regular packs whose name ends in the exact
        // lowercase `.zip`. Importing `Terralith.ZIP` as-is would be reported
        // as enabled but never load, so publish it under the normalised name.
        let file_name = datapack_zip_name(&file_name)?;
        validate_id(&file_name)?;
        if !seen.insert(file_name.to_ascii_lowercase()) {
            return Err(DATAPACK_EXISTS.into());
        }
        if read_zip_pack_mcmeta(&source)?.is_none() {
            return Err(DATAPACK_INVALID.into());
        }
        let destination = safe_join(&datapacks, &file_name)?;
        if destination.exists() {
            return Err(DATAPACK_EXISTS.into());
        }
        plan.push(LocalImport { source, destination, name: file_name, size: meta.len() });
    }
    fs::create_dir_all(&datapacks).map_err(|e| e.to_string())?;
    reject_path_links(&datapacks)?;
    import_verified_files(
        state, &plan, "datapack", |_| DATAPACK_EXISTS.into(),
        |item, temporary| {
            if read_zip_pack_mcmeta(temporary)?.is_none() {
                return Err(DATAPACK_INVALID.into());
            }
            read_datapack_entry(temporary, &item.name)?.ok_or_else(|| DATAPACK_INVALID.to_string())
        },
    ).map_err(|(error, _)| error)
}

fn toggle_failure() -> String {
    "切换资源状态失败，请检查文件是否被游戏占用".into()
}

/// Whether `target` names the same on-disk file as `source`. A case-only
/// rename (`Shouty.ZIP` to `Shouty.zip`) hits the target name on Windows, but
/// must not be refused as a collision when it is the same entry.
fn same_file(source: &Path, target: &Path) -> bool {
    target.exists()
        && match (source.canonicalize(), target.canonicalize()) {
            (Ok(source), Ok(target)) => source == target,
            _ => false,
        }
}

/// Where a toggled pack ends up, refused when another entry already has that
/// name.
fn toggle_target(datapacks: &Path, source: &Path, file_name: &str, target_name: String) -> Result<(PathBuf, String), String> {
    validate_id(&target_name)?;
    let target = safe_join(datapacks, &target_name)?;
    if target_name != file_name && target.exists() && !same_file(source, &target) {
        return Err(DATAPACK_EXISTS.into());
    }
    Ok((target, target_name))
}

/// Toggles a directory pack and returns its new name. Minecraft loads a
/// folder exactly when it has a top-level `pack.mcmeta`, so the manifest is
/// what is switched (`pack.mcmeta` <-> `pack.mcmeta.disabled`), first; the
/// folder name then follows with a `.disabled` suffix. Each rename is atomic,
/// and every state an interruption (or a failed undo) can leave between them
/// is listed truthfully and toggles again: a `<name>.disabled` folder still
/// holding `pack.mcmeta` (also what older launchers wrote) is enabled and
/// disables in place, and a folder without the suffix holding only
/// `pack.mcmeta.disabled` is disabled and enables in place. Runs only behind
/// the toggle's operation lock, stopped-game and pending-restore checks.
fn toggle_datapack_dir(datapacks: &Path, source: &Path, file_name: &str) -> Result<String, String> {
    let manifests = DirManifests::read(source)?;
    manifests.require_plain()?;
    let enabling = !manifests.loaded();
    if !enabling && manifests.disabled_meta.is_some() {
        // Both names are taken: renaming would overwrite one manifest.
        return Err(DATAPACK_MANIFEST_CONFLICT.into());
    }
    if enabling && manifests.disabled_meta.is_none() {
        return Err(DATAPACK_NOT_FOUND.into());
    }
    let suffixed = file_name.to_ascii_lowercase().ends_with(".disabled");
    let target_name = match (enabling, suffixed) {
        (false, false) => format!("{file_name}.disabled"),
        (true, true) => file_name[..file_name.len() - ".disabled".len()].to_owned(),
        _ => file_name.to_owned(),
    };
    let (target, target_name) = toggle_target(datapacks, source, file_name, target_name)?;
    let (from, to) = if enabling {
        (&manifests.disabled, &manifests.active)
    } else {
        (&manifests.active, &manifests.disabled)
    };
    retry_transient_io(|| fs::rename(from, to)).map_err(|_| toggle_failure())?;
    if target_name != file_name && retry_transient_io(|| fs::rename(source, &target)).is_err() {
        let _ = retry_transient_io(|| fs::rename(to, from));
        return Err(toggle_failure());
    }
    Ok(target_name)
}

fn toggle_world_datapack_in_root(
    root: &Path,
    world_folder: &str,
    file_name: &str,
) -> Result<WorldDatapack, String> {
    validate_id(file_name)?;
    let datapacks = world_datapacks_dir(root, world_folder)?;
    let source = safe_join(&datapacks, file_name)?;
    reject_path_links(&source)?;
    let current = read_datapack_entry(&source, file_name)?
        .ok_or_else(|| DATAPACK_NOT_FOUND.to_string())?;
    let target_name = if current.is_directory {
        toggle_datapack_dir(&datapacks, &source, file_name)?
    } else {
        let lower = file_name.to_ascii_lowercase();
        let target_name = if current.enabled {
            format!("{file_name}.disabled")
        } else if lower.ends_with(".disabled") {
            let reenabled = &file_name[..file_name.len() - ".disabled".len()];
            if reenabled.to_ascii_lowercase().ends_with(".zip") && !reenabled.ends_with(".zip") {
                format!("{}.zip", &reenabled[..reenabled.len() - ".zip".len()])
            } else {
                reenabled.to_owned()
            }
        } else if lower.ends_with(".zip") {
            // A pack imported by an older version as `*.ZIP`: enabling it means
            // giving it the exact lowercase suffix the game actually loads.
            format!("{}.zip", &file_name[..file_name.len() - ".zip".len()])
        } else {
            return Err(DATAPACK_NOT_FOUND.into());
        };
        let (target, target_name) = toggle_target(&datapacks, &source, file_name, target_name)?;
        retry_transient_io(|| fs::rename(&source, &target)).map_err(|_| toggle_failure())?;
        target_name
    };
    let target = safe_join(&datapacks, &target_name)?;
    read_datapack_entry(&target, &target_name)?
        .ok_or_else(|| DATAPACK_NOT_FOUND.to_string())
}

fn delete_world_datapack_in_root(
    root: &Path,
    world_folder: &str,
    file_name: &str,
) -> Result<(), String> {
    validate_id(file_name)?;
    let datapacks = world_datapacks_dir(root, world_folder)?;
    let target = safe_join(&datapacks, file_name)?;
    reject_path_links(&target)?;
    let current = read_datapack_entry(&target, file_name)?
        .ok_or_else(|| DATAPACK_NOT_FOUND.to_string())?;
    if current.is_directory {
        remove_datapack_dir(&target)
    } else {
        fs::remove_file(&target).map_err(|e| e.to_string())
    }
}

#[tauri::command]
pub async fn list_world_datapacks(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
) -> AppResult<Vec<WorldDatapack>> {
    list_world_datapacks_for_state(&state, version_id, instance_id, world_folder)
        .await
        .map_err(expected)
}

#[tauri::command]
pub async fn import_world_datapacks(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    paths: Vec<String>,
    request_id: Option<String>,
) -> AppResult<Vec<WorldDatapack>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let paths = grants
                .consume_datapacks(&paths, &window)?
                .into_iter()
                .map(|path| crate::storage::display_profile_path(&path))
                .collect::<Vec<_>>();
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            let shared = state.inner().clone();
            tokio::task::spawn_blocking(move || {
                import_world_datapacks_in_root(&shared, &root, &world_folder, paths)
            })
            .await
            .map_err(|e| expected(e.to_string()))?
            .map_err(expected)
        })
        .await
}

#[tauri::command]
pub async fn toggle_world_datapack(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    file_name: String,
    request_id: Option<String>,
) -> AppResult<WorldDatapack> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            toggle_world_datapack_for_state(&state, version_id, instance_id, world_folder, file_name)
                .await
                .map_err(expected)
        })
        .await
}

#[tauri::command]
pub async fn delete_world_datapack(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    world_folder: String,
    file_name: String,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _guard = state.operation.lock().await;
            let (root, instance_id) = game_root(&state, &version_id, instance_id.as_deref())?;
            let root = stopped_game_root(&state, &root, instance_id.as_deref())?;
            tokio::task::spawn_blocking(move || {
                delete_world_datapack_in_root(&root, &world_folder, &file_name)
            })
            .await
            .map_err(|e| expected(e.to_string()))?
            .map_err(expected)
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/content-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        root
    }
    #[test]
    fn a4_world_writers_check_running_before_writing_and_after_taking_the_lock() {
        let source = include_str!("content.rs");
        for (prefix, command) in [
            ("pub async fn ", "backup_world"),
            ("pub async fn ", "import_world"),
            ("pub async fn ", "import_local_resources"),
            ("pub async fn ", "import_world_datapacks"),
            ("pub(crate) async fn ", "toggle_world_datapack_for_state"),
            ("pub async fn ", "delete_world_datapack"),
        ] {
            let (_, body) = source.split_once(&format!("{prefix}{command}(")).unwrap();
            let (body, _) = body.split_once("\n}").unwrap();
            let body = &crate::storage::executable_source(body);
            // A named binding keeps the lock held; `let _ =` would drop it at once.
            let lock = body.find("let _guard = state.operation.lock().await;").expect(command);
            let resolve = body
                .find("game_root(&state, &version_id")
                .or_else(|| body.find("game_root(state, &version_id"))
                .expect(command);
            let guard = body
                .find("let root = stopped_game_root(&state, &root, instance_id.as_deref())?;")
                .or_else(|| body.find("let root = stopped_game_root(state, &root, instance_id.as_deref())?;"))
                .expect(command);
            let spawn = body.find("tokio::task::spawn_blocking").expect(command);
            assert!(lock < resolve && resolve < guard && guard < spawn, "{command}");
            assert!(body.contains("let (root, instance_id) = game_root("), "{command}");
            if command == "import_world" {
                let validate = body.find("instances::checked_absolute(Path::new(&path))").unwrap();
                assert!(resolve < validate && validate < guard, "ZIP validation precedes detection");
            }
        }
        let (_, toggle_cmd) = source.split_once("pub async fn toggle_world_datapack(").unwrap();
        let (toggle_cmd, _) = toggle_cmd.split_once("\n}").unwrap();
        assert!(toggle_cmd.contains("toggle_world_datapack_for_state("));
        // Listing takes none of these guards, so it must stay a pure read:
        // any repair of an old or half-toggled pack belongs to the toggle.
        for reader in ["fn list_world_datapacks_in_root(", "fn read_datapack_entry(", "impl DirManifests {"] {
            let (_, body) = source.split_once(reader).unwrap();
            let (body, _) = body.split_once("\n}").unwrap();
            let body = crate::storage::executable_source(body);
            for write in ["rename(", "fs::write(", "remove_file(", "remove_dir", "create_dir", "OpenOptions"] {
                assert!(!body.contains(write), "{reader} must not call {write}");
            }
        }
    }

    #[test]
    fn a4_same_root_blocks_world_backup_before_creating_the_output_directory() {
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/Existing");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"owned world bytes").unwrap();
        let instance_id = Some(fixture.instance.id.as_str());
        let (root, _) = game_root(&fixture.state, &fixture.instance.version_id, instance_id).unwrap();
        assert_eq!(
            stopped_game_root(&fixture.state, &root, instance_id).unwrap(),
            fixture.game.canonicalize().unwrap()
        );
        fixture.mark_running();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::task::spawn_blocking(move || {
                    let output_parent = fixture.root().join("export");
                    let output = output_parent.join("world.zip");
                    let result = stopped_game_root(
                        &fixture.state,
                        &root,
                        Some(&fixture.instance.id),
                    )
                    .and_then(|root| backup_world_inner(&fixture.state, &root, "Existing", &output));
                    let error = result.err().expect("same-root world backup must stop before writing");
                    assert_eq!(crate::errors::expected(error).code, "instance.running");
                    assert!(!output_parent.exists());
                    assert_eq!(fs::read(world.join("level.dat")).unwrap(), b"owned world bytes");
                })
                .await
                .unwrap()
            });
    }

    #[test]
    fn level_metadata_bounds_ignored_nbt_before_deserialization() {
        let fixture = root();
        let path = fixture.join("level.dat");
        let header = b"\x0a\0\0\x0a\0\x04Data";
        for depth in [64, 65] {
            let mut nbt = header.to_vec();
            for _ in 2..depth {
                nbt.extend_from_slice(b"\x0a\0\x01X");
            }
            nbt.resize(nbt.len() + depth, 0);
            fs::write(&path, &nbt).unwrap();
            assert_eq!(read_level(&path).is_ok(), depth == 64, "depth {depth}");

            let mut large = header.to_vec();
            large.extend_from_slice(b"\x07\0\x01Y");
            large.extend_from_slice(&(MAX_NBT_TAGS as u32).to_be_bytes());
            large.resize(large.len() + MAX_NBT_TAGS, 0);
            large.extend_from_slice(&nbt[header.len()..]);
            fs::write(&path, large).unwrap();
            assert_eq!(read_level(&path).is_ok(), depth == 64, "large, depth {depth}");
        }

        for count in [0u32, 1] {
            let mut nbt = header.to_vec();
            nbt.extend_from_slice(b"\x09\0\x01X\0");
            nbt.extend_from_slice(&count.to_be_bytes());
            nbt.extend_from_slice(&[0, 0]);
            fs::write(&path, nbt).unwrap();
            assert_eq!(read_level(&path).is_ok(), count == 0, "TAG_End list of {count}");
        }
        let mut nbt = header.to_vec();
        nbt.extend_from_slice(b"\x09\0\x01X\x01");
        nbt.extend_from_slice(&(MAX_NBT_TAGS as u32).to_be_bytes());
        nbt.resize(nbt.len() + MAX_NBT_TAGS + 2, 0);
        fs::write(&path, nbt).unwrap();
        assert!(read_level(&path).is_err());
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn gzip_world_metadata_is_read_without_changing_original() {
        let root = root();
        let path = root.join("level.dat");
        let data = std::collections::HashMap::from([(
            "Data".to_string(),
            fastnbt::Value::Compound(std::collections::HashMap::from([
                (
                    "LevelName".into(),
                    fastnbt::Value::String("测试世界".into()),
                ),
                ("LastPlayed".into(), fastnbt::Value::Long(1234)),
                ("hardcore".into(), fastnbt::Value::Byte(1)),
                ("GameType".into(), fastnbt::Value::Int(0)),
            ])),
        )]);
        let nbt = fastnbt::to_bytes(&data).unwrap();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&nbt).unwrap();
        let bytes = encoder.finish().unwrap();
        fs::write(&path, &bytes).unwrap();
        let level = read_level(&path).unwrap();
        assert_eq!(level.name, "测试世界");
        assert_eq!(level.hardcore, Some(1));
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    #[test]
    fn unsupported_names_do_not_hide_worlds_or_screenshots() {
        let fixture = crate::storage::SameRootFixture::new();
        let saves = fixture.game.join("saves");
        let screenshots = fixture.game.join("screenshots");
        let unsupported = "界".repeat(54);
        fs::create_dir_all(saves.join(&unsupported)).unwrap();
        fs::create_dir_all(saves.join("Existing")).unwrap();
        fs::write(saves.join("Existing/level.dat"), b"corrupt").unwrap();
        fs::create_dir_all(&screenshots).unwrap();
        fs::write(screenshots.join(format!("{unsupported}.png")), b"png").unwrap();
        fs::write(screenshots.join("normal.png"), b"png").unwrap();

        let worlds = tokio::runtime::Runtime::new().unwrap().block_on(list_worlds_for_state(
            &Arc::new(fixture.state), fixture.instance.version_id, Some(fixture.instance.id),
        )).unwrap();
        assert_eq!(worlds.len(), 1);
        assert_eq!(worlds[0].folder_name, "Existing");
        let shots = list_screenshots_in_root(&screenshots).unwrap();
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0].file_name, "normal.png");
    }

    #[test]
    fn world_limits_exempt_only_the_root_backup_manifest_outside_the_world() {
        let fixture = root();
        let path = fixture.join("backup.zip");
        let manifest = br#"{"formatVersion":1,"worldFolder":"World","files":[]}"#;
        write_zip_file(&path, &[("World/level.dat", b"nbt"), (WORLD_MANIFEST, manifest)]);
        assert_eq!(inspect_world_archive_limits(&path, 1, 3).unwrap(), "World/");
        assert!(inspect_world_archive_limits(&path, 1, 2).is_err());
        for (level, extra) in [
            ("World/level.dat", "other.json"),
            ("World/level.dat", "World/launcher-world-backup.json"),
            ("level.dat", WORLD_MANIFEST),
        ] {
            write_zip_file(&path, &[(level, b"nbt"), (extra, manifest)]);
            assert!(inspect_world_archive_limits(&path, 1, MAX_WORLD_BYTES).is_err(), "{extra}");
            assert!(inspect_world_archive_limits(&path, 2, 3).is_err(), "{extra}");
        }
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn world_zip_end_records_are_refused_before_opening() {
        let forged = |entries: u64, directory_size: u64| {
            let mut bytes = Vec::new();
            bytes.extend_from_slice(b"PK\x06\x06");
            bytes.extend_from_slice(&44u64.to_le_bytes());
            bytes.extend_from_slice(&45u16.to_le_bytes());
            bytes.extend_from_slice(&45u16.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&entries.to_le_bytes());
            bytes.extend_from_slice(&entries.to_le_bytes());
            bytes.extend_from_slice(&directory_size.to_le_bytes());
            bytes.extend_from_slice(&0u64.to_le_bytes());
            bytes.extend_from_slice(b"PK\x06\x07");
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(&0u64.to_le_bytes());
            bytes.extend_from_slice(&1u32.to_le_bytes());
            bytes.extend_from_slice(b"PK\x05\x06");
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
            bytes.extend_from_slice(&0xFFFFu16.to_le_bytes());
            bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
            bytes.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
            bytes
        };
        let fixture = root();
        let huge_entries = fixture.join("huge-entries.zip");
        fs::write(&huge_entries, forged(1_000_000, 0)).unwrap();
        assert_eq!(
            inspect_world_archive_limits(&huge_entries, MAX_WORLD_FILES, MAX_WORLD_BYTES)
                .unwrap_err(),
            "ZIP 条目超过 100000 个"
        );
        let directory_past_end = fixture.join("directory-past-end.zip");
        fs::write(&directory_past_end, forged(0, 1_000_000)).unwrap();
        assert_eq!(
            inspect_world_archive_limits(
                &directory_past_end,
                MAX_WORLD_FILES,
                MAX_WORLD_BYTES,
            )
            .unwrap_err(),
            "文件不是有效 ZIP 压缩包"
        );
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn world_zip_traversal_is_rejected_before_any_extraction() {
        let root = root();
        for name in [
            "../level.dat",
            "world/../../level.dat",
            "C:/level.dat",
            "world/CON.txt",
        ] {
            let path = root.join("bad.zip");
            let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"nbt").unwrap();
            zip.finish().unwrap();
            assert!(inspect_world_archive(&path).is_err(), "{name}");
        }
    }

    #[test]
    fn world_zip_with_a_suspicious_compression_ratio_is_refused() {
        let fixture = root();
        let path = fixture.join("bomb.zip");
        let zeros = vec![0u8; 16 * 1024 * 1024];
        let file = fs::File::create(&path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options =
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for name in ["World/level.dat", "World/region/r.0.0.mca"] {
            zip.start_file(name, options).unwrap();
            zip.write_all(&zeros).unwrap();
        }
        zip.finish().unwrap();
        let mut archive = ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
        {
            let entry = archive.by_index(0).unwrap();
            assert!(
                entry.size() / entry.compressed_size() > 1000,
                "fixture precondition: deflated zeros exceed 1000:1"
            );
        }
        assert_eq!(
            inspect_world_archive(&path).unwrap_err(),
            "ZIP 压缩比例异常，拒绝解压"
        );
        fs::remove_dir_all(fixture).unwrap();
    }
    #[test]
    fn png_previews_reject_non_png_and_excessive_dimensions() {
        let root = root();
        let path = root.join("image.png");
        fs::write(&path, b"not a PNG").unwrap();
        assert_eq!(png_data(&path, 1024).unwrap_err(), SCREENSHOT_INVALID);
        assert_eq!(png_data(&path, 4).unwrap_err(), SCREENSHOT_TOO_LARGE);
        assert_eq!(expected(SCREENSHOT_INVALID).code, SCREENSHOT_INVALID);
        let mut bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        bytes.extend(20000u32.to_be_bytes());
        bytes.extend(20000u32.to_be_bytes());
        fs::write(&path, bytes).unwrap();
        assert_eq!(png_data(&path, 1024).unwrap_err(), SCREENSHOT_TOO_LARGE);
    }
    #[test]
    fn gzip_world_metadata_rejects_expansion_over_limit() {
        let root = root();
        let path = root.join("level.dat");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&vec![0u8; MAX_NBT_BYTES + 1]).unwrap();
        fs::write(&path, encoder.finish().unwrap()).unwrap();
        assert!(read_level(&path).err().unwrap().contains("解压超出"));
    }

    #[cfg(windows)]
    #[test]
    fn r4_world_backup_rejects_output_inside_source_using_the_granted_parent() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = root();
            let game = fixture.join("game");
            let world = game.join("SaVeS").join("Example");
            fs::create_dir_all(&world).unwrap();
            fs::write(world.join("level.dat"), b"owned fixture").unwrap();
            let output = world.canonicalize().unwrap().join("Backup.zip");
            let state = LauncherState::test_fixture(
                fixture.join("profile"), crate::models::Persisted::default(), crate::storage::test_client()
            );
            let error = tokio::task::spawn_blocking(move || backup_world_inner(&state, &game, "Example", &output))
                .await.unwrap().err();
            let published = world.join("Backup.zip").exists();
            fs::remove_dir_all(&fixture).unwrap();
            assert!(!published, "archive was published inside the world");
            assert!(error.is_some_and(|error| error.contains("不能写入正在备份的世界目录")));
        });
    }

    #[test]
    fn cancellation_during_a_copy_stops_before_the_next_chunk_or_publication() {
        struct CancelOnWrite<'a> {
            state: &'a LauncherState,
            id: &'a str,
            written: usize,
        }
        impl Write for CancelOnWrite<'_> {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.written += bytes.len();
                self.state.control.cancel(self.id);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let state = &fixture.state;
        for size in [1, 256 * 1024] {
            let id = state.control.begin("world-backup", "World", "Backup").unwrap();
            let mut writer = CancelOnWrite { state, id: &id, written: 0 };
            let result = copy_content(state, vec![0; size].as_slice(), &mut writer);
            assert_eq!(result.unwrap_err(), crate::downloads::CANCELLED);
            assert_eq!(writer.written, size.min(128 * 1024));
            state.control.finish(&id, Some(crate::downloads::CANCELLED));
        }
    }

    #[test]
    fn cancelled_world_import_removes_its_stage() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let path = fixture.root().join("world.zip");
        write_zip_file(&path, &[("World/level.dat", b"nbt")]);
        fs::create_dir_all(fixture.game.join("saves/Existing")).unwrap();
        let before = tree_snapshot(&fixture.game);
        let task = fixture.state.control.begin("world-import", "World", "Import").unwrap();
        fixture.state.control.cancel(&task);
        let result = import_world_inner(&fixture.state, &fixture.game, &path, None);
        assert_eq!(result.err().unwrap(), crate::downloads::CANCELLED);
        assert_eq!(tree_snapshot(&fixture.game), before);
    }

    #[test]
    fn failed_world_import_cleans_up_after_extracting_level_data() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let path = fixture.root().join("world.zip");
        write_zip_file(&path, &[("World/level.dat", b"nbt"), ("World/region/data", b"region bytes")]);
        let mut zip = fs::read(&path).unwrap();
        let offset = zip.windows(12).position(|bytes| bytes == b"region bytes").unwrap();
        zip[offset] ^= 1;
        fs::write(&path, zip).unwrap();
        assert_eq!(inspect_world_archive(&path).unwrap(), "World/");
        fs::create_dir_all(fixture.game.join("saves/Existing")).unwrap();
        let before = tree_snapshot(&fixture.game);
        assert!(import_world_inner(&fixture.state, &fixture.game, &path, None).is_err());
        assert_eq!(tree_snapshot(&fixture.game), before);
    }

    #[test]
    fn world_copy_fallback_removes_only_its_own_unfinished_save() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let stage = fixture.game.join("saves/.world-import-test");
        let target = fixture.game.join("saves/Imported");
        fs::create_dir_all(stage.join("region")).unwrap();
        fs::write(stage.join("level.dat"), b"nbt").unwrap();
        let region = stage.join("region/r.0.0.mca");
        fs::write(&region, b"original").unwrap();
        let files = instances::collect_files(&stage).unwrap();
        let blocked = fixture.game.join("blocked");
        fs::write(&blocked, b"no outside staging").unwrap();
        let copy = || copy_world_fallback(&fixture.state, &blocked, &stage, &target, &files);
        fs::write(&region, b"modified").unwrap();
        let unfinished = instances::StagingDirectory::create(fixture.game.join("unfinished")).unwrap();
        assert!(copy_world_files(&fixture.state, &stage, unfinished.path(), &files).is_err());
        assert!(!unfinished.path().join("level.dat").exists());
        assert!(copy().is_err());
        assert!(!target.exists());
        assert!(stage.join("level.dat").is_file());

        fs::write(&region, b"original").unwrap();
        copy().unwrap();
        assert_eq!(instances::collect_files(&target).unwrap(), files);
        fs::write(target.join("level.dat"), b"owned by another import").unwrap();
        assert!(copy().is_err());
        assert_eq!(fs::read(target.join("level.dat")).unwrap(), b"owned by another import");
    }

    #[test]
    fn world_backup_and_import_roundtrip_never_replace_original_world() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let root = root();
            let game = root.join("game");
            let data = root.join("data");
            fs::create_dir_all(&data).unwrap();
            let world = game.join("saves/Original");
            fs::create_dir_all(&world).unwrap();
            let nbt = fastnbt::to_bytes(&std::collections::HashMap::from([(
                "Data".to_string(),
                fastnbt::Value::Compound(std::collections::HashMap::from([(
                    "LevelName".into(),
                    fastnbt::Value::String("Roundtrip world".into()),
                )])),
            )]))
            .unwrap();
            fs::write(world.join("level.dat"), &nbt).unwrap();
            fs::write(world.join("fixture.txt"), b"world bytes").unwrap();
            let state = Arc::new(LauncherState::test_fixture(
                data,
                crate::models::Persisted::default(),
                crate::storage::test_client(),
            ));
            let copy = state.clone();
            let game_copy = game.clone();
            let output = root.join("world.zip");
            let output_copy = output.clone();
            let backup = tokio::task::spawn_blocking(move || {
                backup_world_inner(&copy, &game_copy, "Original", &output_copy)
            })
            .await
            .unwrap()
            .unwrap();
            assert_eq!(backup.files, 2);
            let copy = state.clone();
            let game_copy = game.clone();
            let imported = tokio::task::spawn_blocking(move || {
                import_world_inner(&copy, &game_copy, &output, Some("Imported".into()))
            })
            .await
            .unwrap()
            .unwrap();
            assert_eq!(imported.name, "Roundtrip world");
            assert_eq!(fs::read(world.join("level.dat")).unwrap(), nbt);
            assert_eq!(
                fs::read(game.join("saves/Imported/fixture.txt")).unwrap(),
                b"world bytes"
            );
        });
    }

    #[test]
    fn world_backup_accepts_highly_compressible_files_but_import_still_refuses_ratio() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let root = root();
            let game = root.join("game");
            let data = root.join("data");
            fs::create_dir_all(&data).unwrap();
            let world = game.join("saves/Zeros");
            fs::create_dir_all(&world).unwrap();
            fs::write(world.join("level.dat"), b"nbt").unwrap();
            fs::write(world.join("region.bin"), vec![0u8; 4 * 1024 * 1024]).unwrap();
            let state = Arc::new(LauncherState::test_fixture(
                data,
                crate::models::Persisted::default(),
                crate::storage::test_client(),
            ));
            let copy = state.clone();
            let game_copy = game.clone();
            let output = root.join("zeros.zip");
            let output_copy = output.clone();
            let backup = tokio::task::spawn_blocking(move || {
                backup_world_inner(&copy, &game_copy, "Zeros", &output_copy)
            })
            .await
            .unwrap()
            .unwrap();
            assert_eq!(backup.files, 2);
            let mut archive = ZipArchive::new(fs::File::open(&output).unwrap()).unwrap();
            let entry = archive.by_name("Zeros/region.bin").unwrap();
            assert!(
                entry.size() / entry.compressed_size() > 1000,
                "fixture precondition: the backed-up file exceeds the import ratio limit"
            );
            drop(entry);
            drop(archive);
            let error = import_world_inner(&state, &game, &output, Some("Imported".into()))
                .err()
                .expect("importing a high-ratio archive must be refused");
            assert_eq!(error, "ZIP 压缩比例异常，拒绝解压");
            drop(state);
            fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn failed_world_backup_removes_its_part_file() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/Existing");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"owned world bytes").unwrap();
        fs::write(world.join("region.bin"), vec![0u8; 32 * 1024 * 1024]).unwrap();
        let task = fixture
            .state
            .control
            .begin("world-backup", "Existing", "Backup")
            .unwrap();
        let output = fixture.root().join("backup.zip");
        let parent = fixture.root().to_owned();
        let result = std::thread::scope(|scope| {
            let state = &fixture.state;
            let task = task.as_str();
            let cancel = scope.spawn(move || {
                let deadline =
                    std::time::Instant::now() + std::time::Duration::from_secs(10);
                while std::time::Instant::now() < deadline {
                    let part = fs::read_dir(&parent).ok().is_some_and(|entries| {
                        entries.flatten().any(|entry| {
                            let name = entry.file_name();
                            let name = name.to_string_lossy();
                            name.starts_with(".world-backup-") && name.ends_with(".part")
                        })
                    });
                    if part {
                        state.control.cancel(task);
                        return true;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                false
            });
            let result = backup_world_inner(&fixture.state, &fixture.game, "Existing", &output);
            assert!(cancel.join().unwrap(), "backup created no temporary part file to cancel");
            result
        });
        assert!(result.is_err(), "the cancelled backup must fail");
        let parts = fs::read_dir(fixture.root())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".world-backup-") && name.ends_with(".part"))
            .collect::<Vec<_>>();
        assert!(parts.is_empty(), "refused backup left {parts:?}");
        assert!(!output.exists());
    }

    const FIXTURE_PNG: &[u8] = include_bytes!("../../tests/fixtures/skin64.png");
    const STEVE_ENTRY: &str = "assets/minecraft/textures/entity/player/wide/steve.png";
    const ALEX_ENTRY: &str = "assets/minecraft/textures/entity/player/slim/alex.png";

    struct SkinFixture {
        state: Arc<LauncherState>,
        client_url: String,
        jar_path: PathBuf,
        jar_bytes: Vec<u8>,
    }

    fn skin_fixture(steve: Option<&[u8]>, alex: Option<&[u8]>) -> SkinFixture {
        use sha1::{Digest as _, Sha1};

        let root = root();
        let game = root.join("game");
        let data = root.join("data");
        let version_directory = game.join("versions/1.20.1");
        fs::create_dir_all(&version_directory).unwrap();
        fs::create_dir_all(&data).unwrap();

        let jar_path = version_directory.join("1.20.1.jar");
        let mut jar = ZipWriter::new(fs::File::create(&jar_path).unwrap());
        for (name, bytes) in [(STEVE_ENTRY, steve), (ALEX_ENTRY, alex)] {
            if let Some(bytes) = bytes {
                jar.start_file(name, SimpleFileOptions::default()).unwrap();
                jar.write_all(bytes).unwrap();
            }
        }
        jar.finish().unwrap();
        let jar_bytes = fs::read(&jar_path).unwrap();
        let jar_sha1 = format!("{:x}", Sha1::digest(&jar_bytes));
        let client_url = format!("https://piston-data.mojang.com/v1/objects/{jar_sha1}/client.jar");
        let metadata = json!({
            "id": "1.20.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": [],
            "downloads": {
                "client": {
                    "url": client_url,
                    "sha1": jar_sha1,
                    "size": jar_bytes.len()
                }
            }
        });
        let metadata_bytes = serde_json::to_vec_pretty(&metadata).unwrap();
        fs::write(version_directory.join("1.20.1.json"), &metadata_bytes).unwrap();

        let loader_directory = game.join("versions/fixture-loader");
        fs::create_dir_all(&loader_directory).unwrap();
        fs::write(
            loader_directory.join("fixture-loader.json"),
            serde_json::to_vec_pretty(&json!({
                "id": "fixture-loader",
                "inheritsFrom": "1.20.1",
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "libraries": [],
                "downloads": {"client": {"sha1": "untrusted-override"}}
            }))
            .unwrap(),
        )
        .unwrap();

        let metadata_sha1 = format!("{:x}", Sha1::digest(&metadata_bytes));
        let manifest = json!({
            "latest": {"release": "1.20.1", "snapshot": "1.20.1"},
            "versions": [{
                "id": "1.20.1",
                "type": "release",
                "url": format!("https://piston-meta.mojang.com/v1/packages/{metadata_sha1}/1.20.1.json"),
                "time": "2023-06-08T12:00:00+00:00",
                "releaseTime": "2023-06-12T12:00:00+00:00",
                "sha1": metadata_sha1,
                "complianceLevel": 1
            }]
        });
        fs::write(
            data.join("version-manifest-mojang.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let state = Arc::new(LauncherState::test_fixture(
            data,
            crate::models::Persisted {
                config: crate::models::Config {
                    game_directory: game.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                ..Default::default()
            },
            reqwest::Client::builder()
                .no_proxy()
                .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
                .timeout(std::time::Duration::from_millis(250))
                .build()
                .unwrap(),
        ));
        SkinFixture {
            state,
            client_url,
            jar_path,
            jar_bytes,
        }
    }

    fn assert_64x64_data_url(data_url: &str) {
        let encoded = data_url.strip_prefix("data:image/png;base64,").unwrap();
        let bytes = STANDARD.decode(encoded).unwrap();
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(&bytes[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), 64);
        assert_eq!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()), 64);
    }

    #[test]
    fn offline_client_skins_support_inheritance_latest_release_and_camel_case_dto() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
            let steve = load_default_skin(&fixture.state, "steve", Some("fixture-loader"))
                .await
                .unwrap();
            assert_eq!(steve.id, "steve");
            assert_eq!(steve.name, "Steve");
            assert_eq!(steve.model, "classic");
            assert_eq!(steve.source_version.as_deref(), Some("1.20.1"));
            assert_eq!(
                steve.source_url.as_deref(),
                Some(fixture.client_url.as_str())
            );
            assert!(steve.local_path.is_none());
            assert_64x64_data_url(steve.data_url.as_deref().unwrap());

            let alex = load_default_skin(&fixture.state, "alex", None)
                .await
                .unwrap();
            assert_eq!(alex.id, "alex");
            assert_eq!(alex.name, "Alex");
            assert_eq!(alex.model, "slim");
            assert_eq!(alex.source_version.as_deref(), Some("1.20.1"));
            assert_64x64_data_url(alex.data_url.as_deref().unwrap());
            let dto = serde_json::to_value(&alex).unwrap();
            for key in [
                "id",
                "name",
                "dataUrl",
                "model",
                "sourceVersion",
                "sourceUrl",
            ] {
                assert!(dto.get(key).is_some(), "missing {key}");
            }
            assert!(dto.get("data_url").is_none());
            assert_eq!(fs::read(&fixture.jar_path).unwrap(), fixture.jar_bytes);
        });
    }

    #[test]
    fn client_skins_support_legacy_fallback_paths() {
        for (paths, entry_path, name) in [
            (
                STEVE_SKIN_PATHS,
                "assets/minecraft/textures/entity/steve.png",
                "Steve",
            ),
            (
                ALEX_SKIN_PATHS,
                "assets/minecraft/textures/entity/alex.png",
                "Alex",
            ),
        ] {
            let path = root().join("legacy-client.jar");
            let mut jar = ZipWriter::new(fs::File::create(&path).unwrap());
            jar.start_file(entry_path, SimpleFileOptions::default())
                .unwrap();
            jar.write_all(FIXTURE_PNG).unwrap();
            jar.finish().unwrap();
            assert_eq!(
                read_client_skin(fs::File::open(&path).unwrap(), paths, name).unwrap(),
                FIXTURE_PNG
            );
        }
    }

    #[test]
    fn client_skins_reject_missing_entries_for_each_character() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for (skin, steve, alex) in [
                ("steve", None, Some(FIXTURE_PNG)),
                ("alex", Some(FIXTURE_PNG), None),
            ] {
                let fixture = skin_fixture(steve, alex);
                let error = load_default_skin(&fixture.state, skin, Some("1.20.1"))
                    .await
                    .unwrap_err();
                assert!(error.contains("缺少") && error.contains("纹理"), "{error}");
            }
        });
    }

    #[test]
    fn client_skins_reject_oversized_invalid_and_non_64x64_pngs() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let oversized = vec![0u8; 1024 * 1024 + 1];
            let mut wrong_dimensions = FIXTURE_PNG.to_vec();
            wrong_dimensions[16..20].copy_from_slice(&128u32.to_be_bytes());
            wrong_dimensions[20..24].copy_from_slice(&128u32.to_be_bytes());
            for (bytes, expected) in [
                (oversized.as_slice(), "超出"),
                (b"not a PNG".as_slice(), "PNG"),
                (wrong_dimensions.as_slice(), "64x64"),
            ] {
                let fixture = skin_fixture(Some(bytes), Some(FIXTURE_PNG));
                let error = load_default_skin(&fixture.state, "steve", Some("1.20.1"))
                    .await
                    .unwrap_err();
                assert!(error.contains(expected), "{error}");
            }
        });
    }

    #[test]
    fn cached_client_skins_do_not_change_previous_task_history() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
            let cancelled = fixture
                .state
                .control
                .begin("install", "cancelled", "Cancelled").unwrap();
            fixture.state.control.cancel(&cancelled);
            assert!(fixture.state.control.checkpoint().await.is_err());
            fixture.state.control.finish(&cancelled, Some("cancelled"));

            for skin in ["steve", "alex", "steve"] {
                let result = load_default_skin(&fixture.state, skin, Some("1.20.1"))
                    .await
                    .unwrap();
                assert_64x64_data_url(result.data_url.as_deref().unwrap());
            }
            let error = load_default_skin(&fixture.state, "steve", Some("../invalid"))
                .await
                .unwrap_err();
            assert!(error.contains("无效"), "{error}");
            let jobs = fixture.state.control.list();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].status, "cancelled");
            assert!(fixture.state.operation.try_lock().is_ok());
        });
    }

    #[test]
    fn a_complete_version_previews_skins_from_its_own_client() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
            let versions = fixture.jar_path.parent().unwrap().parent().unwrap().to_owned();
            let folder = versions.join("My Fabric");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("My Fabric.json"), json!({
                "id": "My Fabric", "clientVersion": "1.20.1", "libraries": [],
                "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
                "arguments": { "game": ["--username", "${auth_player_name}"] }
            }).to_string()).unwrap();
            // Only the complete version has the client; there is no network.
            fs::rename(&fixture.jar_path, folder.join("My Fabric.jar")).unwrap();
            let steve = load_default_skin(&fixture.state, "steve", Some("My Fabric")).await.unwrap();
            assert_eq!(steve.source_version.as_deref(), Some("1.20.1"));
            assert_64x64_data_url(steve.data_url.as_deref().unwrap());
        });
    }

    #[test]
    fn default_skin_resolves_from_verified_cache_while_foreground_cancel_is_set() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
            let guard = fixture.state.operation.lock().await;
            let active = fixture.state.control.begin("install", "active", "Active").unwrap();
            fixture.state.control.cancel(&active);
            let value = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                load_default_skin(&fixture.state, "steve", Some("1.20.1")),
            )
            .await
            .expect("cached passive preview should not wait for foreground operation lock")
            .unwrap();
            assert_64x64_data_url(value.data_url.as_deref().unwrap());
            assert!(fixture.state.control.checkpoint().await.is_err());
            assert_eq!(fixture.state.control.list().len(), 1);
            drop(guard);
            fixture.state.control.finish(&active, Some("cancelled"));
        });
    }

    #[test]
    fn concurrent_default_skin_requests_do_not_enroll_background_work_in_foreground_queue() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
            let (steve, alex) = futures_util::future::join(
                load_default_skin(&fixture.state, "steve", Some("1.20.1")),
                load_default_skin(&fixture.state, "alex", Some("1.20.1")),
            )
            .await;
            assert_64x64_data_url(steve.unwrap().data_url.as_deref().unwrap());
            assert_64x64_data_url(alex.unwrap().data_url.as_deref().unwrap());
            assert_eq!(
                fixture.state.control.list().len(),
                0,
                "passive preview cannot create or replace a cancellable foreground download"
            );
        });
    }

    #[test]
    fn preview_uses_a_verified_private_client_when_the_public_jar_is_modified() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
            ).unwrap();
            let state = LauncherState::test_fixture(
                directory.path().to_owned(), crate::models::Persisted::default(), reqwest::Client::new(),
            );
            let folder = directory.path().join("game/versions/Pack");
            fs::create_dir_all(folder.join(".voxelight-client")).unwrap();
            let installed = minecraft::Download {
                path: folder.join("Pack.jar"),
                url: "https://piston-data.mojang.com/client.jar".into(),
                sha1: format!("{:x}", sha1::Sha1::digest(b"original")),
                size: Some(8),
            };
            let cached = minecraft::Download {
                path: directory.path().join("preview-cache/clients/client.jar"),
                ..installed.clone()
            };
            fs::write(&installed.path, b"modified").unwrap();
            let private = folder.join(".voxelight-client/Pack.jar");
            fs::write(&private, b"original").unwrap();
            let offline = || async { Err("offline".into()) };
            let mut file = preview_client_file(&state, &installed, &cached, offline()).await.unwrap();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, b"original");
            assert_eq!(fs::read(&installed.path).unwrap(), b"modified");
            drop(file);
            fs::write(private, b"tampered").unwrap();
            assert_eq!(preview_client_file(&state, &installed, &cached, offline()).await.unwrap_err(), "offline");
        });
    }

    #[test]
    fn concurrent_preview_misses_fill_once_and_keep_game_cache_untouched() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            use std::sync::atomic::{AtomicUsize, Ordering};
            let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
            let bytes = fixture.jar_bytes;
            fs::remove_file(&fixture.jar_path).unwrap();
            let digest = format!("{:x}", sha1::Sha1::digest(&bytes));
            let installed = minecraft::Download {
                path: fixture.jar_path,
                url: fixture.client_url,
                sha1: digest.clone(),
                size: Some(bytes.len() as u64),
            };
            let preview = fixture.state.data_dir.join("preview-cache/clients");
            fs::create_dir_all(&preview).unwrap();
            let cached = minecraft::Download {
                path: preview.join(format!("{digest}.jar")),
                ..installed.clone()
            };
            let requests = AtomicUsize::new(0);
            let fill = || async {
                requests.fetch_add(1, Ordering::Relaxed);
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                tokio::fs::write(&cached.path, &bytes).await.unwrap();
                Ok(())
            };
            let (first, second) = futures_util::future::join(
                preview_client_file(&fixture.state, &installed, &cached, fill()),
                preview_client_file(&fixture.state, &installed, &cached, fill()),
            )
            .await;
            assert_eq!(requests.load(Ordering::Relaxed), 1);
            assert_eq!(
                read_client_skin(first.unwrap(), STEVE_SKIN_PATHS, "Steve").unwrap(),
                FIXTURE_PNG
            );
            assert_eq!(
                read_client_skin(second.unwrap(), ALEX_SKIN_PATHS, "Alex").unwrap(),
                FIXTURE_PNG
            );
            assert!(!installed.path.exists());
            assert_eq!(fs::read(&cached.path).unwrap(), bytes);
        });
    }

    #[test]
    fn preview_extracts_verified_bytes_even_if_installed_path_is_replaced() {
        let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
        let mut same_length_corrupt = fixture.jar_bytes.clone();
        same_length_corrupt[0] ^= 1;
        let installed = minecraft::Download {
            path: fixture.jar_path,
            url: fixture.client_url,
            sha1: format!("{:x}", sha1::Sha1::digest(&fixture.jar_bytes)),
            size: Some(fixture.jar_bytes.len() as u64),
        };
        let verified = open_verified_client(&installed).unwrap().unwrap();
        let replacement = installed.path.with_extension("backup-preview-fixture");
        fs::rename(&installed.path, &replacement).unwrap();
        fs::write(&installed.path, &same_length_corrupt).unwrap();
        assert!(open_verified_client(&installed).unwrap().is_none());
        assert_eq!(
            read_client_skin(verified, STEVE_SKIN_PATHS, "Steve").unwrap(),
            FIXTURE_PNG
        );
    }

    #[test]
    fn default_skin_rejects_unknown_ids() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = skin_fixture(Some(FIXTURE_PNG), Some(FIXTURE_PNG));
            for id in ["mhf", "lumen"] {
                let error = load_default_skin(&fixture.state, id, None)
                    .await
                    .unwrap_err();
                assert!(
                    !error.contains("lumen") && error.contains("steve") && error.contains("alex")
                );
            }
        });
    }

    fn write_zip_file(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn local_import_existing_file_reports_its_name() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let source = fixture.root().join("Aurora.jar");
        write_zip_file(&source, &[("fabric.mod.json", b"{}")]);
        let paths = [source.to_string_lossy().into_owned()];
        let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
        fs::create_dir_all(fixture.game.join("mods")).unwrap();
        fs::write(fixture.game.join("mods/Aurora.jar"), b"existing").unwrap();
        for error in [
            expected(plan_local_imports(&fixture.game, &paths, "mod").err().unwrap()),
            copy_local_imports(&fixture.state, plan).err().unwrap(),
        ] {
            assert_eq!(error.code, "resource.alreadyExists");
            assert_eq!(error.params["file"], "Aurora.jar");
        }
    }

    #[test]
    fn dropped_files_go_to_the_folder_of_what_they_are() {
        let fixture = crate::storage::SameRootFixture::new();
        let files = fixture.root().join("dropped");
        fs::create_dir_all(&files).unwrap();
        let make = |name: &str, entries: &[(&str, &[u8])]| {
            let path = files.join(name);
            write_zip_file(&path, entries);
            path.to_string_lossy().into_owned()
        };
        let paths = [
            make("mod.jar", &[("fabric.mod.json", b"{}")]),
            make("shader.zip", &[("shaders/final.fsh", b"x"), ("pack.mcmeta", b"{}")]),
            make("pack.zip", &[("pack.mcmeta", b"{}"), ("assets/minecraft/shaders/core/a.fsh", b"x")]),
        ];
        let plan = plan_local_imports(&fixture.game, &paths, "auto").unwrap();
        let folders: Vec<_> = plan.iter().map(|item| item.destination.strip_prefix(&fixture.game).unwrap().to_owned()).collect();
        assert_eq!(folders, [Path::new("mods/mod.jar"), Path::new("shaderpacks/shader.zip"), Path::new("resourcepacks/pack.zip")]);

        let unknown = make("world.zip", &[("World/level.dat", b"x")]);
        let error = expected(plan_local_imports(&fixture.game, &[paths[0].clone(), unknown], "auto").err().unwrap());
        assert_eq!((error.code.as_str(), &error.params["file"]), ("resource.typeUnknown", &json!("world.zip")));
        let broken = files.join("broken.jar");
        fs::write(&broken, b"not a zip").unwrap();
        let error = expected(plan_local_imports(&fixture.game, &[broken.to_string_lossy().into_owned()], "mod").err().unwrap());
        assert_eq!((error.code.as_str(), &error.params["file"]), ("resource.fileInvalid", &json!("broken.jar")));
        assert!(plan_local_imports(&fixture.game, &[paths[2].clone()], "mod").is_err());
        assert!(!fixture.game.join("mods").exists(), "planning writes nothing");
    }

    #[test]
    fn local_import_failure_leaves_no_part_of_the_batch() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let paths = ["first.jar", "later.jar"].map(|name| {
            let path = fixture.root().join(name);
            write_zip_file(&path, &[("fabric.mod.json", b"{}")]);
            path.to_string_lossy().into_owned()
        });
        let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
        fs::remove_file(&paths[1]).unwrap();
        assert!(copy_local_imports(&fixture.state, plan).is_err());
        assert!(tree_snapshot(&fixture.game.join("mods")).is_empty());
    }

    #[test]
    fn local_import_publication_conflict_keeps_only_the_racing_file() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let paths = ["first.jar", "later.jar"].map(|name| {
            let path = fixture.root().join(name);
            write_zip_file(&path, &[("fabric.mod.json", b"{}")]);
            path.to_string_lossy().into_owned()
        });
        let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
        let mods = fixture.game.join("mods");
        fs::create_dir_all(&mods).unwrap();
        fs::write(mods.join("later.jar"), b"existing").unwrap();
        let before = tree_snapshot(&mods);
        let error = copy_local_imports(&fixture.state, plan).err().unwrap();
        assert_eq!(error.code, "resource.alreadyExists");
        assert_eq!(tree_snapshot(&mods), before);
        fs::remove_file(mods.join("later.jar")).unwrap();
        let plan = plan_local_imports(&fixture.game, &paths, "mod").unwrap();
        assert_eq!(copy_local_imports(&fixture.state, plan).unwrap().len(), 2);
    }

    #[test]
    fn mixed_import_preserves_the_selected_zip_category() {
        let fixture = crate::storage::SameRootFixture::new();
        let paths = ["mod.jar", "pack.zip"].map(|name| {
            let path = fixture.root().join(name);
            write_zip_file(&path, &[("pack.mcmeta", b"{}")]);
            path.to_string_lossy().into_owned()
        });
        for (kind, folder) in [("shader", "shaderpacks"), ("mod", "resourcepacks")] {
            let plan = plan_local_imports(&fixture.game, &paths, kind).unwrap();
            assert_eq!(plan[0].destination, fixture.game.join("mods/mod.jar"));
            assert_eq!(plan[1].destination, fixture.game.join(folder).join("pack.zip"));
        }
    }

    #[test]
    fn local_import_cleans_temps_on_last_check_and_never_overwrites_a_racing_file() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let state = &fixture.state;
        let source = fixture.root().join("source.jar");
        let target = fixture.game.join("target.jar");
        write_zip_file(&source, &[("example", b"data")]);
        let import = |destination: &Path, inspect: &dyn Fn(&Path)| {
            let plan = [LocalImport {
                source: source.clone(),
                destination: destination.into(),
                name: destination.file_name().unwrap().to_string_lossy().into_owned(),
                size: fs::metadata(&source).unwrap().len(),
            }];
            import_verified_files(state, &plan, "resource", |_| "exists".into(), |_, path| {
                inspect(path);
                Ok(())
            }).map_err(|(error, _)| error)
        };
        let id = state.control.begin("local-resource-import", "World", "Import").unwrap();
        let cancelled = import(&target, &|temp| {
            assert_eq!(fs::read(temp).unwrap(), fs::read(&source).unwrap());
            assert!(!target.exists());
            state.control.cancel(&id);
        });
        assert_eq!(cancelled.unwrap_err(), crate::downloads::CANCELLED);
        state.control.finish(&id, Some(crate::downloads::CANCELLED));
        assert_eq!(fs::read_dir(&fixture.game).unwrap().count(), 0);

        let conflict = import(&target, &|_| {
            fs::write(&target, b"existing").unwrap();
        });
        assert_eq!(conflict.unwrap_err(), "exists");
        assert_eq!(fs::read(&target).unwrap(), b"existing");
        assert_eq!(fs::read_dir(&fixture.game).unwrap().count(), 1);

        let id = state.control.begin("local-resource-import", "World", "Import").unwrap();
        let published = fixture.game.join("published.jar");
        import(&published, &|_| {}).unwrap();
        state.control.cancel(&id);
        state.control.finish(&id, None);
        assert_eq!(state.control.list().into_iter().find(|job| job.id == id).unwrap().status, "completed");
        assert_eq!(fs::read(published).unwrap(), fs::read(source).unwrap());
    }

    #[test]
    fn rejected_datapack_entry_leaves_no_part_of_the_batch() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/World");
        fs::create_dir_all(world.join("datapacks")).unwrap();
        fs::write(world.join("level.dat"), b"nbt").unwrap();
        let paths = ["first.zip", ".datapack-import-reserved.zip"].map(|name| {
            let source = fixture.root().join(name);
            write_zip_file(&source, &[("pack.mcmeta", br#"{"pack":{}}"#)]);
            source.to_string_lossy().into_owned()
        });
        let result = import_world_datapacks_in_root(&fixture.state, &fixture.game, "World", paths.into());
        assert_eq!(result.unwrap_err(), DATAPACK_INVALID);
        assert_eq!(fs::read_dir(world.join("datapacks")).unwrap().count(), 0);
    }

    #[test]
    fn datapack_import_requires_bounded_pack_objects_but_listing_is_tolerant() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/World");
        let packs = world.join("datapacks");
        fs::create_dir_all(&packs).unwrap();
        fs::write(world.join("level.dat"), b"nbt").unwrap();
        let mut oversized = br#"{"pack":{}}"#.to_vec();
        oversized.resize(MAX_PACK_MCMETA_BYTES as usize + 1, b' ');
        for (i, meta) in [b"{".as_slice(), br#"{}"#, br#"{"pack":[]}"#, &oversized].into_iter().enumerate() {
            let name = format!("pack{i}.zip");
            let source = fixture.root().join(&name);
            write_zip_file(&source, &[("pack.mcmeta", meta)]);
            let result = import_world_datapacks_in_root(
                &fixture.state, &fixture.game, "World", vec![source.to_string_lossy().into_owned()],
            );
            assert_eq!(result.unwrap_err(), DATAPACK_INVALID);
            assert!(!packs.join(&name).exists());
            fs::copy(&source, packs.join(name)).unwrap();
        }
        let listed = list_world_datapacks_in_root(&fixture.game, "World").unwrap();
        assert_eq!(listed.len(), 4);
        assert!(listed.iter().all(|pack| pack.description.is_none() && pack.pack_format.is_none()));
    }

    #[test]
    fn u2_datapacks_list_import_toggle_and_delete_roundtrip() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::task::spawn_blocking(move || {
                    let fixture = crate::storage::SameRootFixture::new();
                    let world = fixture.game.join("saves/Survival");
                    fs::create_dir_all(world.join("datapacks")).unwrap();
                    fs::write(world.join("level.dat"), b"level").unwrap();

                    // Directory datapack with JSON text component description and min_format
                    let folder_pack = world.join("datapacks/VanillaTweaks");
                    fs::create_dir_all(folder_pack.join("data")).unwrap();
                    fs::write(
                        folder_pack.join("pack.mcmeta"),
                        r#"{"pack":{"min_format":[88,0],"description":{"text":"§aNice ","extra":[{"text":"Tweaks"}]}}}"#.as_bytes(),
                    )
                    .unwrap();
                    fs::write(folder_pack.join("data/fn.mcfunction"), b"say hi").unwrap();

                    // Unrelated folder and file must be ignored and non-deletable
                    fs::create_dir_all(world.join("datapacks/NotAPack")).unwrap();
                    fs::write(world.join("datapacks/readme.txt"), b"note").unwrap();

                    // Import valid zip datapack and reject zip without pack.mcmeta
                    let external = fixture.root().join("imports");
                    fs::create_dir_all(&external).unwrap();
                    let valid_zip = external.join("Terralith.zip");
                    write_zip_file(
                        &valid_zip,
                        &[(
                            "pack.mcmeta",
                            br#"{"pack":{"pack_format":48,"description":"Overworld terrain"}}"#,
                        )],
                    );
                    let invalid_zip = external.join("NotADatapack.zip");
                    write_zip_file(&invalid_zip, &[("hello.txt", b"no mcmeta")]);

                    let bad = import_world_datapacks_in_root(
                        &fixture.state,
                        &fixture.game,
                        "Survival",
                        vec![invalid_zip.to_string_lossy().into_owned()],
                    );
                    assert_eq!(bad.unwrap_err(), DATAPACK_INVALID);
                    assert!(!world.join("datapacks/NotADatapack.zip").exists());

                    let imported = import_world_datapacks_in_root(
                        &fixture.state,
                        &fixture.game,
                        "Survival",
                        vec![valid_zip.to_string_lossy().into_owned()],
                    )
                    .unwrap();
                    assert_eq!(imported.len(), 1);
                    assert_eq!(imported[0].file_name, "Terralith.zip");
                    assert_eq!(imported[0].name, "Terralith");
                    assert!(imported[0].enabled);
                    assert!(!imported[0].is_directory);
                    assert_eq!(imported[0].pack_format, Some(48));
                    assert_eq!(imported[0].description.as_deref(), Some("Overworld terrain"));

                    // A `.ZIP` picked by the case-insensitive file dialog is
                    // published as `.zip`; Minecraft only discovers that suffix.
                    let upper_zip = external.join("Uppercase.ZIP");
                    write_zip_file(
                        &upper_zip,
                        &[("pack.mcmeta", br#"{"pack":{"pack_format":48,"description":"Case"}}"#)],
                    );
                    let upper = import_world_datapacks_in_root(
                        &fixture.state,
                        &fixture.game,
                        "Survival",
                        vec![upper_zip.to_string_lossy().into_owned()],
                    )
                    .unwrap();
                    assert_eq!(upper[0].file_name, "Uppercase.zip");
                    assert!(upper[0].enabled);
                    assert!(world.join("datapacks/Uppercase.zip").is_file());
                    // Case-insensitive filesystems resolve both spellings, so
                    // compare the exact directory entry names.
                    let names = fs::read_dir(world.join("datapacks"))
                        .unwrap()
                        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                        .collect::<Vec<_>>();
                    assert!(names.iter().any(|name| name == "Uppercase.zip"));
                    assert!(!names.iter().any(|name| name == "Uppercase.ZIP"));

                    // Duplicate import refuses without overwriting
                    let dup = import_world_datapacks_in_root(
                        &fixture.state,
                        &fixture.game,
                        "Survival",
                        vec![valid_zip.to_string_lossy().into_owned()],
                    );
                    assert_eq!(dup.unwrap_err(), DATAPACK_EXISTS);

                    let listed = list_world_datapacks_in_root(&fixture.game, "Survival").unwrap();
                    assert_eq!(listed.len(), 3);
                    assert_eq!(listed[0].name, "Terralith");
                    assert_eq!(listed[1].name, "Uppercase");
                    assert_eq!(listed[2].name, "VanillaTweaks");
                    assert!(listed[2].is_directory);
                    assert_eq!(listed[2].pack_format, Some(88));
                    assert_eq!(listed[2].description.as_deref(), Some("Nice Tweaks"));

                    // Toggle zip off and back on, and toggle directory off
                    let disabled_zip = toggle_world_datapack_in_root(&fixture.game, "Survival", "Terralith.zip").unwrap();
                    assert!(!disabled_zip.enabled);
                    assert_eq!(disabled_zip.file_name, "Terralith.zip.disabled");
                    let reenabled = toggle_world_datapack_in_root(&fixture.game, "Survival", "Terralith.zip.disabled").unwrap();
                    assert!(reenabled.enabled);
                    assert_eq!(reenabled.file_name, "Terralith.zip");

                    let disabled_dir = toggle_world_datapack_in_root(&fixture.game, "Survival", "VanillaTweaks").unwrap();
                    assert!(!disabled_dir.enabled);
                    assert_eq!(disabled_dir.file_name, "VanillaTweaks.disabled");
                    // Minecraft discovers any directory with a top-level
                    // pack.mcmeta, regardless of the folder name.
                    assert!(
                        !world.join("datapacks/VanillaTweaks.disabled/pack.mcmeta").exists(),
                        "a disabled directory pack must not keep a discoverable manifest"
                    );
                    assert!(world.join("datapacks/VanillaTweaks.disabled/pack.mcmeta.disabled").is_file());
                    let disabled_listed = list_world_datapacks_in_root(&fixture.game, "Survival").unwrap();
                    let disabled_entry = disabled_listed.iter().find(|pack| pack.name == "VanillaTweaks").unwrap();
                    assert!(!disabled_entry.enabled);
                    assert_eq!(disabled_entry.description.as_deref(), Some("Nice Tweaks"));

                    // Re-enable the directory pack and check the manifest came back.
                    let enabled_dir = toggle_world_datapack_in_root(&fixture.game, "Survival", "VanillaTweaks.disabled").unwrap();
                    assert!(enabled_dir.enabled);
                    assert_eq!(enabled_dir.file_name, "VanillaTweaks");
                    assert!(world.join("datapacks/VanillaTweaks/pack.mcmeta").is_file());
                    assert!(!world.join("datapacks/VanillaTweaks/pack.mcmeta.disabled").exists());

                    // Refuses deleting non-datapack files/folders
                    assert_eq!(
                        delete_world_datapack_in_root(&fixture.game, "Survival", "readme.txt").unwrap_err(),
                        DATAPACK_NOT_FOUND
                    );
                    assert_eq!(
                        delete_world_datapack_in_root(&fixture.game, "Survival", "NotAPack").unwrap_err(),
                        DATAPACK_NOT_FOUND
                    );
                    assert!(world.join("datapacks/readme.txt").is_file());
                    assert!(world.join("datapacks/NotAPack").is_dir());

                    // Delete all valid datapacks
                    delete_world_datapack_in_root(&fixture.game, "Survival", "Terralith.zip").unwrap();
                    delete_world_datapack_in_root(&fixture.game, "Survival", "Uppercase.zip").unwrap();
                    delete_world_datapack_in_root(&fixture.game, "Survival", "VanillaTweaks").unwrap();
                    assert!(list_world_datapacks_in_root(&fixture.game, "Survival").unwrap().is_empty());
                })
                .await
                .unwrap();
            });
    }

    /// Every folder and file under `dir`, with each file's bytes.
    fn tree_snapshot(dir: &Path) -> std::collections::BTreeMap<String, Option<Vec<u8>>> {
        let mut snapshot = std::collections::BTreeMap::new();
        let mut queue = vec![dir.to_path_buf()];
        while let Some(current) = queue.pop() {
            for entry in fs::read_dir(&current).unwrap().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                // Kaspersky's System Watcher backs a changed file up as
                // `<NAME IN CAPITALS>.tmp` and deletes it again; the launcher
                // never writes such a name, so it is not part of the tree.
                if crate::parts::scanner_copy(&name) {
                    continue;
                }
                let path = entry.path();
                let relative = path.strip_prefix(dir).unwrap().to_string_lossy().replace('\\', "/");
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.is_dir() => {
                        snapshot.insert(format!("{relative}/"), None);
                        queue.push(path);
                    }
                    Ok(meta) if meta.is_file() => match fs::read(&path) {
                        Ok(bytes) => { snapshot.insert(relative, Some(bytes)); }
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(error) => panic!("{relative}: {error}"),
                    },
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => panic!("{relative}: {error}"),
                }
            }
        }
        snapshot
    }

    fn datapack_dir(world: &Path, folder: &str, manifests: &[&str]) -> PathBuf {
        let dir = world.join("datapacks").join(folder);
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::write(dir.join("data/fn.mcfunction"), b"say hi").unwrap();
        for manifest in manifests {
            let description = format!("{folder} {manifest}");
            fs::write(dir.join(manifest), format!(r#"{{"pack":{{"pack_format":15,"description":"{description}"}}}}"#)).unwrap();
        }
        dir
    }

    /// Folders in every state the launcher, an older launcher, an interrupted
    /// toggle or a hand edit can leave.
    fn datapack_states(world: &Path) {
        fs::create_dir_all(world.join("datapacks")).unwrap();
        fs::write(world.join("level.dat"), b"level").unwrap();
        datapack_dir(world, "Active", &["pack.mcmeta"]);
        // An older launcher renamed only the folder: the game still loads it.
        datapack_dir(world, "LegacyPack.disabled", &["pack.mcmeta"]);
        datapack_dir(world, "Proper.disabled", &["pack.mcmeta.disabled"]);
        // Renamed back by hand, or interrupted between the two renames.
        datapack_dir(world, "HalfOn", &["pack.mcmeta.disabled"]);
        datapack_dir(world, "Both.disabled", &["pack.mcmeta", "pack.mcmeta.disabled"]);
        datapack_dir(world, "Both", &["pack.mcmeta", "pack.mcmeta.disabled"]);
        fs::create_dir_all(world.join("datapacks/NotAPack")).unwrap();
        fs::write(world.join("datapacks/readme.txt"), b"note").unwrap();
        write_zip_file(
            &world.join("datapacks/Shouty.ZIP"),
            &[("pack.mcmeta", br#"{"pack":{"pack_format":15,"description":"Shout"}}"#)],
        );
        write_zip_file(
            &world.join("datapacks/Off.zip.disabled"),
            &[("pack.mcmeta", br#"{"pack":{"pack_format":15,"description":"Off"}}"#)],
        );
    }

    #[test]
    fn u2_listing_datapacks_changes_nothing_and_reports_what_the_game_loads() {
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/States");
        datapack_states(&world);
        let before = tree_snapshot(&world);

        let listed = list_world_datapacks_in_root(&fixture.game, "States").unwrap();
        list_world_datapacks_in_root(&fixture.game, "States").unwrap();
        assert_eq!(tree_snapshot(&world), before, "listing leaves every file and folder byte-for-byte as it was");

        let state = |file_name: &str| {
            let pack = listed.iter().find(|pack| pack.file_name == file_name).unwrap_or_else(|| panic!("{file_name}"));
            (pack.name.as_str(), pack.enabled, pack.description.as_deref().unwrap_or(""))
        };
        assert_eq!(state("Active"), ("Active", true, "Active pack.mcmeta"));
        // The game loads a folder with pack.mcmeta whatever its name.
        assert_eq!(state("LegacyPack.disabled"), ("LegacyPack", true, "LegacyPack.disabled pack.mcmeta"));
        assert_eq!(state("Proper.disabled"), ("Proper", false, "Proper.disabled pack.mcmeta.disabled"));
        assert_eq!(state("HalfOn"), ("HalfOn", false, "HalfOn pack.mcmeta.disabled"));
        assert_eq!(state("Both.disabled"), ("Both", true, "Both.disabled pack.mcmeta"));
        assert_eq!(state("Both"), ("Both", true, "Both pack.mcmeta"));
        // Minecraft only loads a lowercase `.zip` suffix.
        assert_eq!(state("Shouty.ZIP"), ("Shouty", false, "Shout"));
        assert_eq!(state("Off.zip.disabled"), ("Off", false, "Off"));
        assert_eq!(listed.len(), 8, "a folder or file that is no data pack is not listed");
    }

    #[test]
    fn u2_datapack_toggle_repairs_every_half_state_and_refuses_two_manifests() {
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/States");
        datapack_states(&world);
        let packs = world.join("datapacks");
        let toggle = |file_name: &str| toggle_world_datapack_in_root(&fixture.game, "States", file_name);

        // A legacy folder the game still loads disables in place.
        let legacy = toggle("LegacyPack.disabled").unwrap();
        assert_eq!((legacy.file_name.as_str(), legacy.enabled), ("LegacyPack.disabled", false));
        assert!(!packs.join("LegacyPack.disabled/pack.mcmeta").exists());
        assert_eq!(
            fs::read(packs.join("LegacyPack.disabled/pack.mcmeta.disabled")).unwrap(),
            br#"{"pack":{"pack_format":15,"description":"LegacyPack.disabled pack.mcmeta"}}"#
        );
        let legacy = toggle("LegacyPack.disabled").unwrap();
        assert_eq!((legacy.file_name.as_str(), legacy.enabled), ("LegacyPack", true));
        assert!(packs.join("LegacyPack/pack.mcmeta").is_file());
        assert!(!packs.join("LegacyPack/pack.mcmeta.disabled").exists());

        // A folder without the suffix that holds only the disabled manifest
        // enables in place, and disables normally afterwards.
        let half = toggle("HalfOn").unwrap();
        assert_eq!((half.file_name.as_str(), half.enabled), ("HalfOn", true));
        assert!(packs.join("HalfOn/pack.mcmeta").is_file());
        assert!(!packs.join("HalfOn/pack.mcmeta.disabled").exists());
        let half = toggle("HalfOn").unwrap();
        assert_eq!((half.file_name.as_str(), half.enabled), ("HalfOn.disabled", false));
        assert!(packs.join("HalfOn.disabled/pack.mcmeta.disabled").is_file());

        // Two manifests: neither is overwritten, and the refusal says why.
        for both in ["Both.disabled", "Both"] {
            let before = tree_snapshot(&packs.join(both));
            assert_eq!(toggle(both).unwrap_err(), DATAPACK_MANIFEST_CONFLICT);
            assert_eq!(tree_snapshot(&packs.join(both)), before, "{both}");
        }

        // A `.ZIP` from an earlier import enables under the suffix the game loads.
        let fixed = toggle("Shouty.ZIP").unwrap();
        assert_eq!((fixed.file_name.as_str(), fixed.enabled), ("Shouty.zip", true));
        let names = fs::read_dir(&packs)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(names.iter().any(|name| name == "Shouty.zip"));
        assert!(!names.iter().any(|name| name == "Shouty.ZIP"));
    }

    #[cfg(windows)]
    #[test]
    fn u2_datapack_toggle_undoes_the_manifest_rename_when_the_folder_cannot_move() {
        use std::os::windows::fs::OpenOptionsExt;
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/Held");
        fs::create_dir_all(world.join("datapacks")).unwrap();
        fs::write(world.join("level.dat"), b"level").unwrap();
        let packs = world.join("datapacks");
        // A file the game (or an editor) holds open keeps its folder from moving.
        let hold = |dir: &Path| {
            fs::OpenOptions::new().read(true).share_mode(0x1).open(dir.join("data/fn.mcfunction")).unwrap()
        };

        let on = datapack_dir(&world, "OnPack", &["pack.mcmeta"]);
        let held = hold(&on);
        assert_eq!(toggle_world_datapack_in_root(&fixture.game, "Held", "OnPack").unwrap_err(), toggle_failure());
        assert!(on.join("pack.mcmeta").is_file(), "the manifest rename was undone");
        assert!(!on.join("pack.mcmeta.disabled").exists());
        assert!(!packs.join("OnPack.disabled").exists());
        drop(held);
        assert!(!toggle_world_datapack_in_root(&fixture.game, "Held", "OnPack").unwrap().enabled);

        let off = datapack_dir(&world, "OffPack.disabled", &["pack.mcmeta.disabled"]);
        let held = hold(&off);
        assert_eq!(toggle_world_datapack_in_root(&fixture.game, "Held", "OffPack.disabled").unwrap_err(), toggle_failure());
        assert!(off.join("pack.mcmeta.disabled").is_file(), "the manifest rename was undone");
        assert!(!off.join("pack.mcmeta").exists());
        assert!(!packs.join("OffPack").exists());
        drop(held);
        assert!(toggle_world_datapack_in_root(&fixture.game, "Held", "OffPack.disabled").unwrap().enabled);
    }

    #[test]
    fn u2_a_scanner_copy_does_not_change_a_datapack_scan_or_toggle() {
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/Scan");
        fs::create_dir_all(world.join("datapacks")).unwrap();
        fs::write(world.join("level.dat"), b"level").unwrap();
        let dir = datapack_dir(&world, "ScanPack", &["pack.mcmeta"]);
        let before = dir_size_bounded(&dir).unwrap();
        // Kaspersky backs changed files up as an upper-case `.tmp` copy next to
        // them. It is not part of the pack, whether it is present or removed
        // while the folder is listed.
        fs::write(dir.join("data/FN.MCFUNCTION.tmp"), vec![0u8; 4096]).unwrap();
        assert_eq!(dir_size_bounded(&dir).unwrap(), before);
        let pack = read_datapack_entry(&dir, "ScanPack").unwrap().unwrap();
        assert!(pack.enabled);
        let toggled = toggle_world_datapack_in_root(&fixture.game, "Scan", "ScanPack").unwrap();
        assert!(!toggled.enabled);
        assert!(world.join("datapacks/ScanPack.disabled").is_dir());
    }

    #[cfg(windows)]
    #[test]
    fn a_transient_sharing_violation_is_retried_and_a_persistent_one_surfaces() {
        let mut attempts = 0;
        let value = retry_transient_io(|| {
            attempts += 1;
            if attempts < 3 {
                Err(std::io::Error::from_raw_os_error(32))
            } else {
                Ok(42)
            }
        })
        .unwrap();
        assert_eq!((value, attempts), (42, 3));
        let error = retry_transient_io(|| Err::<(), _>(std::io::Error::from_raw_os_error(32))).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(32));
    }

    #[test]
    fn u2_datapacks_refuse_running_game_and_linked_directories() {
        let fixture = crate::storage::SameRootFixture::new();
        let world = fixture.game.join("saves/WorldA");
        fs::create_dir_all(&world).unwrap();
        fs::write(world.join("level.dat"), b"level").unwrap();

        let (root, _) = game_root(&fixture.state, &fixture.instance.version_id, Some(&fixture.instance.id)).unwrap();
        fixture.mark_running();
        let err = stopped_game_root(&fixture.state, &root, Some(&fixture.instance.id)).unwrap_err();
        assert_eq!(crate::errors::expected(err).code, "instance.running");

        #[cfg(windows)]
        {
            let outside = fixture.root().join("outside-datapacks");
            fs::create_dir_all(&outside).unwrap();
            let linked_dir = world.join("datapacks");
            let output = std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(linked_dir.to_string_lossy().replace('/', r"\"))
                .arg(outside.to_string_lossy().replace('/', r"\"))
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            let res = list_world_datapacks_in_root(&fixture.game, "WorldA");
            let _ = fs::remove_dir(&linked_dir);
            assert!(res.is_err(), "linked datapacks directory must be refused");
        }
    }
}
