use crate::{
    errors::{AppResult, content::SCREENSHOT_TOO_LARGE, expected},
    png_preview::png_preview_data, state::LauncherState,
    storage::{safe_join, validate_id},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, fs, io::{Read, Write}, path::{Path, PathBuf}, sync::Arc};
use tauri::State;

pub(crate) const MAX_WORLD_BYTES: u64 = 32 * 1024 * 1024 * 1024;
pub(crate) const MAX_WORLD_FILES: usize = 100_000;
const MAX_NBT_BYTES: usize = 16 * 1024 * 1024;
const MAX_NBT_TAGS: usize = 1_000_000;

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

pub(crate) fn game_root(
    state: &LauncherState,
    version: &str,
    instance_id: Option<&str>,
) -> Result<(PathBuf, Option<String>), String> {
    let data = state.snapshot()?;
    // The same resolution as launch: a version-only caller still means the
    // instance of that version, so its stored isolation decides the folder.
    let instance = crate::instance_paths::target_instance(&data, version, instance_id)?;
    let root = crate::instance_paths::game_directory(&data.config, version, instance)?;
    Ok((crate::storage::checked_absolute(&root)?, instance.map(|item| item.id.clone())))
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
        return crate::nbt::check_nbt_depth(input);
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
    crate::storage::checked_absolute(path)?;
    let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || crate::storage::linked(&metadata) {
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

pub(crate) fn png_data(path: &Path, limit: u64) -> Result<String, String> {
    crate::storage::checked_absolute(path)?;
    let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(SCREENSHOT_TOO_LARGE.into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    png_preview_data(&bytes, 16384)
}

fn tree_size(root: &Path) -> Result<u64, String> {
    let mut queue = VecDeque::from([root.to_owned()]);
    let mut count = 0usize;
    let mut total = 0u64;
    while let Some(directory) = queue.pop_front() {
        for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = crate::storage::checked_absolute(&entry.path())?;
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

pub(crate) fn world_info(root: &Path, folder: &str) -> Result<World, String> {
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

pub(crate) fn content_entry_name(entry: &fs::DirEntry) -> Option<String> {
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

pub(crate) fn copy_content_checked(
    state: &LauncherState,
    mut input: impl Read,
    mut output: impl Write,
    mut after_write: impl FnMut(u64) -> Result<(), String>,
) -> Result<u64, String> {
    let mut buffer = [0; 128 * 1024];
    let mut copied = 0;
    loop {
        crate::file_inventory::sync_checkpoint(state)?;
        let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(copied);
        }
        output.write_all(&buffer[..n]).map_err(|e| e.to_string())?;
        copied += n as u64;
        after_write(copied)?;
    }
}

pub(crate) fn hash(state: &LauncherState, path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        crate::file_inventory::sync_checkpoint(state)?;
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(crate) fn reject_path_links(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("资源路径不安全".into());
    }
    for component in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(component) {
            if crate::storage::linked(&metadata) {
                return Err("资源路径不安全".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
