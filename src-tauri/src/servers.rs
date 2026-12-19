use crate::{
    errors::{AppError, AppResult},
    minecraft,
    storage::{safe_join, LauncherState},
};
use fastnbt::Value as Nbt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::State;
use tokio::net::TcpStream;

const MAX_SERVERS_FILE_BYTES: u64 = 16 * 1024 * 1024;
const SERVER_BACKUP_PREFIX: &str = "servers.dat.backup-voxelight-";

fn is_launcher_server_backup(name: &str) -> bool {
    name.strip_prefix(SERVER_BACKUP_PREFIX).is_some_and(|id| {
        uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id)
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerEntry {
    pub index: usize,
    pub name: String,
    pub address: String,
    pub icon: Option<String>,
    pub hide_address: bool,
    pub snapshot: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInput {
    name: String,
    address: String,
    hide_address: bool,
}

#[derive(Deserialize)]
pub struct ServerExpected {
    index: usize,
    snapshot: String,
}

struct ServerTarget<'a> {
    path: PathBuf,
    version_id: &'a str,
    instance_id: Option<&'a str>,
}

impl ServerTarget<'_> {
    fn snapshot(&self, bytes: Option<&[u8]>) -> [u8; 32] {
        let mut hash = Sha256::new();
        for field in [
            self.path.as_os_str().as_encoded_bytes(),
            self.version_id.as_bytes(),
            self.instance_id.unwrap_or_default().as_bytes(),
        ] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field);
        }
        hash.update([
            u8::from(self.instance_id.is_some()),
            u8::from(bytes.is_some()),
        ]);
        hash.update(bytes.unwrap_or_default());
        hash.finalize().into()
    }
}

struct ServerFile {
    root: HashMap<String, Nbt>,
    gzip: bool,
    snapshot: [u8; 32],
}

fn row_snapshot(snapshot: &[u8; 32], index: usize) -> String {
    let mut hash = Sha256::new();
    hash.update(snapshot);
    hash.update((index as u64).to_be_bytes());
    format!("{:x}", hash.finalize())
}

fn snapshot_changed() -> AppError {
    AppError::new("server.snapshotChanged")
}

fn require_expected(
    file: &ServerFile,
    index: usize,
    expected: Option<&ServerExpected>,
) -> AppResult<()> {
    if matches!(expected, Some(value) if value.index == index && value.snapshot == row_snapshot(&file.snapshot, index))
        && matches!(file.root.get("servers"), Some(Nbt::List(rows)) if matches!(rows.get(index), Some(Nbt::Compound(_))))
    {
        Ok(())
    } else {
        Err(snapshot_changed())
    }
}

fn target<'a>(
    state: &LauncherState,
    version: &'a str,
    instance_id: Option<&'a str>,
    for_write: bool,
) -> Result<ServerTarget<'a>, String> {
    let data = state.snapshot()?;
    let instance = minecraft::target_instance(&data, version, instance_id)?;
    let root = minecraft::game_directory(&data.config, version, instance)?;
    if for_write {
        // The game also saves servers.dat in this directory.
        crate::content::stopped_game_root(state, &root, instance.map(|item| item.id.as_str()))?;
    }
    Ok(ServerTarget {
        path: safe_join(&root, "servers.dat")?,
        version_id: version,
        instance_id,
    })
}

/// Check a named NBT compound without letting untrusted nesting consume the call stack.
pub(crate) fn check_nbt_depth(mut data: &[u8]) -> Option<()> {
    use fastnbt::Tag;
    enum Container {
        Compound,
        List(Tag, usize),
    }
    fn take<const N: usize>(data: &mut &[u8]) -> Option<[u8; N]> {
        let (head, rest) = data.split_first_chunk::<N>()?;
        *data = rest;
        Some(*head)
    }
    fn length(data: &mut &[u8]) -> Option<usize> {
        usize::try_from(i32::from_be_bytes(take(data)?)).ok()
    }
    fn skip_string(data: &mut &[u8]) -> Option<()> {
        let len = usize::from(u16::from_be_bytes(take(data)?));
        *data = data.get(len..)?;
        Some(())
    }

    if Tag::try_from(take::<1>(&mut data)?[0]).ok()? != Tag::Compound {
        return None;
    }
    skip_string(&mut data)?;
    let mut stack = vec![Container::Compound];
    while let Some(parent) = stack.last_mut() {
        let tag = match parent {
            Container::Compound => {
                let tag = Tag::try_from(take::<1>(&mut data)?[0]).ok()?;
                if tag == Tag::End {
                    stack.pop();
                    continue;
                }
                skip_string(&mut data)?;
                tag
            }
            Container::List(_, 0) => {
                stack.pop();
                continue;
            }
            Container::List(tag, left) => {
                *left -= 1;
                *tag
            }
        };
        let size = match tag {
            Tag::End => return None,
            Tag::Byte => 1,
            Tag::Short => 2,
            Tag::Int | Tag::Float => 4,
            Tag::Long | Tag::Double => 8,
            Tag::ByteArray => length(&mut data)?,
            Tag::IntArray => length(&mut data)?.checked_mul(4)?,
            Tag::LongArray => length(&mut data)?.checked_mul(8)?,
            Tag::String => usize::from(u16::from_be_bytes(take(&mut data)?)),
            Tag::Compound | Tag::List => {
                if stack.len() >= 64 {
                    return None;
                }
                let container = if tag == Tag::Compound {
                    Container::Compound
                } else {
                    let item = Tag::try_from(take::<1>(&mut data)?[0]).ok()?;
                    Container::List(item, length(&mut data)?)
                };
                stack.push(container);
                continue;
            }
        };
        data = data.get(size..)?;
    }
    Some(())
}

fn read_servers(target: &ServerTarget<'_>) -> Result<ServerFile, String> {
    let file = match fs::File::open(&target.path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(ServerFile {
                root: HashMap::new(),
                gzip: false,
                snapshot: target.snapshot(None),
            });
        }
        Err(error) => return Err(error.to_string()),
    };
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_SERVERS_FILE_BYTES {
        return Err("服务器列表文件过大".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_SERVERS_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_SERVERS_FILE_BYTES {
        return Err("服务器列表文件过大".into());
    }
    let gzip = bytes.starts_with(&[31, 139]);
    let snapshot = target.snapshot(Some(&bytes));
    let data = if gzip {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .take(MAX_SERVERS_FILE_BYTES + 1)
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        if out.len() as u64 > MAX_SERVERS_FILE_BYTES {
            return Err("服务器列表解压过大".into());
        }
        out
    } else {
        bytes
    };
    check_nbt_depth(&data).ok_or("servers.dat 格式错误，未覆盖原文件")?;
    Ok(ServerFile {
        root: fastnbt::from_bytes(&data)
            .map_err(|e| format!("servers.dat 格式错误，未覆盖原文件：{e}"))?,
        gzip,
        snapshot,
    })
}
fn entries(root: &HashMap<String, Nbt>, snapshot: &[u8; 32]) -> Vec<ServerEntry> {
    let Some(Nbt::List(list)) = root.get("servers") else {
        return Vec::new();
    };
    list.iter()
        .enumerate()
        .filter_map(|(index, value)| {
            let Nbt::Compound(row) = value else {
                return None;
            };
            let text = |key: &str| match row.get(key) {
                Some(Nbt::String(value)) => value.clone(),
                _ => String::new(),
            };
            Some(ServerEntry {
                index,
                name: text("name"),
                address: text("ip"),
                icon: row.get("icon").and_then(|v| {
                    if let Nbt::String(s) = v {
                        Some(s.clone())
                    } else {
                        None
                    }
                }),
                hide_address: matches!(row.get("hideAddress"), Some(Nbt::Byte(1))),
                snapshot: row_snapshot(snapshot, index),
            })
        })
        .collect()
}
fn write_servers(target: &ServerTarget<'_>, file: &ServerFile) -> Result<[u8; 32], String> {
    let path = &target.path;
    let data = fastnbt::to_bytes(&file.root).map_err(|e| e.to_string())?;
    if data.len() as u64 > MAX_SERVERS_FILE_BYTES {
        return Err(if file.gzip { "服务器列表解压过大" } else { "服务器列表文件过大" }.into());
    }
    let bytes = if file.gzip {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&data).map_err(|e| e.to_string())?;
        encoder.finish().map_err(|e| e.to_string())?
    } else {
        data
    };
    if bytes.len() as u64 > MAX_SERVERS_FILE_BYTES {
        return Err("服务器列表文件过大".into());
    }
    let directory = path.parent().ok_or("目录无效")?;
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let backup = if path.exists() {
        let backup = directory.join(format!("{SERVER_BACKUP_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::copy(path, &backup).map_err(|e| e.to_string())?;
        if let Ok(handle) = fs::OpenOptions::new().write(true).open(&backup) {
            let _ = handle.set_modified(std::time::SystemTime::now());
        }
        Some(backup)
    } else {
        None
    };
    let temp = directory.join(format!("servers-{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&temp, &bytes).map_err(|e| e.to_string())?;
    fs::rename(temp, path).map_err(|e| e.to_string())?;
    if let Some(backup) = &backup {
        prune_server_backups(directory, backup);
    }
    Ok(target.snapshot(Some(&bytes)))
}

/// Keeps the newest three backups the launcher created, identified by its own
/// marker prefix, and removes older ones. Files using other names (including
/// the old unmarked `servers.dat.backup-<uuid>` pattern) are left alone.
fn prune_server_backups(directory: &std::path::Path, keep: &std::path::Path) {
    const KEPT: usize = 3;
    let Ok(entries) = fs::read_dir(directory) else { return };
    let mut others = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_launcher_server_backup(name) {
            continue;
        }
        let path = entry.path();
        if path == keep {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
        if !metadata.is_file() {
            continue;
        }
        let modified = metadata
            .modified()
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        others.push((modified, path));
    }
    others.sort_by(|left, right| right.0.cmp(&left.0));
    for (_, path) in others.into_iter().skip(KEPT.saturating_sub(1)) {
        let _ = fs::remove_file(path);
    }
}
pub(crate) fn list_servers_for_state(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> Result<Vec<ServerEntry>, String> {
    let target = target(state, version_id, instance_id, false)?;
    let file = read_servers(&target)?;
    Ok(entries(&file.root, &file.snapshot))
}

pub(crate) async fn save_server_for_state(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    name: String,
    address: String,
    hide_address: bool,
) -> Result<Vec<ServerEntry>, String> {
    let _guard = state.operation.lock().await;
    let target = target(state, version_id, instance_id, true)?;
    save_server_inner(
        &target,
        ServerInput {
            name,
            address,
            hide_address,
        },
        None,
        None,
    )
    .map_err(|error| error.detail.unwrap_or(error.code))
}

#[tauri::command]
pub fn list_servers(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> Result<Vec<ServerEntry>, String> {
    list_servers_for_state(&state, &version_id, instance_id.as_deref())
}
fn save_server_inner(
    target: &ServerTarget<'_>,
    entry: ServerInput,
    index: Option<usize>,
    expected: Option<&ServerExpected>,
) -> AppResult<Vec<ServerEntry>> {
    split_address(&entry.address)?;
    if entry.name.trim().is_empty()
        || entry.name.len() > 256
        || entry.name.chars().any(char::is_control)
    {
        return Err("服务器名称需要为可显示文字".into());
    }
    let mut file = read_servers(target)?;
    if let Some(index) = index {
        require_expected(&file, index, expected)?;
    } else if expected.is_some() {
        return Err(snapshot_changed());
    }
    let list = file
        .root
        .entry("servers".into())
        .or_insert_with(|| Nbt::List(Vec::new()));
    let Nbt::List(list) = list else {
        return Err("服务器列表结构无效，原文件已保留".into());
    };
    let mut row = if let Some(i) = index {
        if let Some(Nbt::Compound(row)) = list.get(i) {
            row.clone()
        } else {
            return Err(snapshot_changed());
        }
    } else {
        HashMap::new()
    };
    row.insert("name".into(), Nbt::String(entry.name.trim().into()));
    row.insert("ip".into(), Nbt::String(entry.address.trim().into()));
    row.insert(
        "hideAddress".into(),
        Nbt::Byte(i8::from(entry.hide_address)),
    );
    if let Some(i) = index {
        list[i] = Nbt::Compound(row)
    } else {
        list.push(Nbt::Compound(row));
    }
    let snapshot = write_servers(target, &file)?;
    Ok(entries(&file.root, &snapshot))
}

#[tauri::command]
pub async fn save_server(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    entry: ServerInput,
    index: Option<usize>,
    expected: Option<ServerExpected>,
    request_id: Option<String>,
) -> AppResult<Vec<ServerEntry>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _guard = state.operation.lock().await;
            let target = target(&state, &version_id, instance_id.as_deref(), true)?;
            save_server_inner(&target, entry, index, expected.as_ref())
        })
        .await
}

fn remove_server_inner(
    target: &ServerTarget<'_>,
    index: usize,
    expected: Option<&ServerExpected>,
) -> AppResult<Vec<ServerEntry>> {
    let mut file = read_servers(target)?;
    require_expected(&file, index, expected)?;
    let Some(Nbt::List(list)) = file.root.get_mut("servers") else {
        return Err(snapshot_changed());
    };
    list.remove(index);
    let snapshot = write_servers(target, &file)?;
    Ok(entries(&file.root, &snapshot))
}

#[tauri::command]
pub async fn remove_server(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    index: usize,
    expected: Option<ServerExpected>,
    request_id: Option<String>,
) -> AppResult<Vec<ServerEntry>> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _guard = state.operation.lock().await;
            let target = target(&state, &version_id, instance_id.as_deref(), true)?;
            remove_server_inner(&target, index, expected.as_ref())
        })
        .await
}

pub fn split_address(address: &str) -> Result<(String, u16), String> {
    let value = address.trim();
    if value.is_empty()
        || value.len() > 300
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
        || value.contains(['/', '\\', '@', '?', '#'])
    {
        return Err("请输入主机名或 IP，可附端口，例如 example.org:25565".into());
    }
    let (host, port): (String, u16) = if let Some(rest) = value.strip_prefix('[') {
        let (end, suffix) = rest.split_once(']').ok_or("IPv6 地址需使用方括号")?;
        let port = if suffix.is_empty() {
            25565
        } else {
            suffix
                .strip_prefix(':')
                .ok_or("端口格式错误")?
                .parse::<u16>()
                .map_err(|_| "端口无效")?
        };
        (end.into(), port)
    } else if value.matches(':').count() == 1 {
        let (host, port) = value.rsplit_once(':').ok_or("地址无效")?;
        (host.into(), port.parse::<u16>().map_err(|_| "端口无效")?)
    } else {
        (value.into(), 25565)
    };
    if host.is_empty() || port == 0 {
        return Err("主机名或端口无效".into());
    }
    Ok((host, port))
}
fn varint(mut value: u32) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let mut byte = (value & 127) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 128;
        }
        out.push(byte);
        if value == 0 {
            return out;
        }
    }
}
async fn read_varint(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> Result<u32, String> {
    use tokio::io::AsyncReadExt;
    let mut value = 0u32;
    for n in 0..5 {
        let byte = stream.read_u8().await.map_err(|e| e.to_string())?;
        value |= u32::from(byte & 127) << (7 * n);
        if byte & 128 == 0 {
            return Ok(value);
        }
    }
    Err("服务器数据中的 VarInt 过长".into())
}
async fn packet(stream: &mut TcpStream, data: &[u8]) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    stream.write_all(&varint(data.len() as u32)).await.map_err(|e| e.to_string())?;
    stream.write_all(data).await.map_err(|e| e.to_string())
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStatus {
    pub address: String,
    pub online: bool,
    pub latency_ms: Option<u64>,
    pub version: Option<String>,
    pub players_online: Option<u64>,
    pub players_max: Option<u64>,
    pub description: String,
    pub icon: Option<String>,
    pub error: Option<String>,
    pub error_code: Option<String>,
}
async fn read_status(mut stream: impl tokio::io::AsyncBufRead + Unpin) -> AppResult<serde_json::Value> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    // Only classify a reply as malformed once the server has sent data.
    if stream.fill_buf().await.map_err(|e| e.to_string())?.is_empty() {
        return Err(AppError::internal("服务器没有响应"));
    }
    let invalid = |detail: String| AppError::new("server.invalidStatus").with_detail(detail);
    let length = read_varint(&mut stream).await.map_err(invalid)? as usize;
    if length > 1024 * 1024 {
        return Err(invalid("服务器响应超出大小限制".into()));
    }
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes).await.map_err(|e| invalid(e.to_string()))?;
    let mut cursor = std::io::Cursor::new(bytes);
    if read_varint(&mut cursor).await.map_err(invalid)? != 0 {
        return Err(invalid("服务器状态包类型不正确".into()));
    }
    let size = read_varint(&mut cursor).await.map_err(invalid)? as usize;
    if size > 1024 * 1024 {
        return Err(invalid("服务器状态文本过大".into()));
    }
    let mut text = vec![0; size];
    AsyncReadExt::read_exact(&mut cursor, &mut text).await.map_err(|e| invalid(e.to_string()))?;
    let data: serde_json::Value = serde_json::from_slice(&text).map_err(|e| invalid(e.to_string()))?;
    if !data["version"].is_object() && !data["players"].is_object() && data["description"].is_null() {
        return Err(invalid("服务器响应缺少状态信息".into()));
    }
    Ok(data)
}
async fn ping(address: String, host: String, port: u16) -> AppResult<ServerStatus> {
    let started = Instant::now();
    let endpoints = tokio::net::lookup_host((host.as_str(), port)).await.map_err(|e| e.to_string())?;
    let mut last = String::new();
    let mut connection = None;
    for endpoint in endpoints.take(8) {
        match tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(endpoint)).await {
            Ok(Ok(value)) => {
                connection = Some(value);
                break;
            }
            Ok(Err(error)) => last = error.to_string(),
            Err(error) => last = error.to_string(),
        }
    }
    let mut stream = connection.ok_or_else(|| format!("无法连接服务器：{last}"))?;
    let mut hello = vec![0];
    hello.extend(varint(u32::MAX));
    hello.extend(varint(host.len() as u32));
    hello.extend(host.as_bytes());
    hello.extend(port.to_be_bytes());
    hello.push(1);
    packet(&mut stream, &hello).await?;
    packet(&mut stream, &[0]).await?;
    let data = read_status(tokio::io::BufReader::new(stream)).await?;
    fn plain(value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Object(map) => {
                let mut text = map
                    .get("text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                if let Some(extra) = map.get("extra").and_then(|v| v.as_array()) {
                    for item in extra {
                        text.push_str(&plain(item));
                    }
                }
                text
            }
            _ => String::new(),
        }
    }
    Ok(ServerStatus {
        address,
        online: true,
        latency_ms: Some(started.elapsed().as_millis() as u64),
        version: data["version"]["name"].as_str().map(str::to_owned),
        players_online: data["players"]["online"].as_u64(),
        players_max: data["players"]["max"].as_u64(),
        description: plain(&data["description"]),
        icon: data["favicon"]
            .as_str()
            .filter(|s| s.starts_with("data:image/png;base64,") && s.len() < 128 * 1024)
            .map(str::to_owned),
        error: None,
        error_code: None,
    })
}
#[tauri::command]
pub async fn ping_server(address: String) -> Result<ServerStatus, String> {
    let (host, port) = split_address(&address)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    Ok(status_before(address.clone(), deadline, ping(address, host, port)).await)
}

async fn status_before(
    original: String,
    deadline: Instant,
    request: impl std::future::Future<Output = AppResult<ServerStatus>>,
) -> ServerStatus {
    tokio::time::timeout_at(deadline.into(), request)
        .await
        .unwrap_or_else(|_| Err(AppError::internal("服务器状态查询超时")))
        .unwrap_or_else(|error| ServerStatus {
            address: original,
            online: false,
            latency_ms: None,
            version: None,
            players_online: None,
            players_max: None,
            description: String::new(),
            icon: None,
            error: error.detail,
            error_code: Some(error.code),
        })
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanWorld {
    pub motd: String,
    pub address: String,
    pub port: u16,
}
#[tauri::command]
pub async fn discover_lan() -> Result<Vec<LanWorld>, String> {
    tokio::task::spawn_blocking(|| {
        let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 4445))
            .map_err(|e| format!("无法监听局域网广播端口 4445：{e}"))?;
        socket
            .join_multicast_v4(&Ipv4Addr::new(224, 0, 2, 60), &Ipv4Addr::UNSPECIFIED)
            .map_err(|e| e.to_string())?;
        socket
            .set_read_timeout(Some(Duration::from_millis(350)))
            .map_err(|e| e.to_string())?;
        let start = Instant::now();
        let mut results = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut buffer = [0; 4096];
        while start.elapsed() < Duration::from_secs(4) {
            if let Ok((size, peer)) = socket.recv_from(&mut buffer) {
                let data = String::from_utf8_lossy(&buffer[..size]);
                let extract = |a: &str, b: &str| {
                    data.split_once(a)
                        .and_then(|(_, v)| v.split_once(b))
                        .map(|(v, _)| v.to_owned())
                };
                if let (Some(motd), Some(port)) =
                    (extract("[MOTD]", "[/MOTD]"), extract("[AD]", "[/AD]"))
                {
                    if let Ok(port) = port.parse::<u16>() {
                        let address = format!("{}:{port}", peer.ip());
                        if port > 0 && seen.insert(address.clone()) {
                            results.push(LanWorld {
                                motd,
                                address,
                                port,
                            });
                        }
                    }
                }
            }
        }
        Ok(results)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn status_deadline_includes_lookup_and_slow_partial_reads() {
        tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
            let (mut reader, mut writer) = tokio::io::duplex(16);
            let response = async {
                use tokio::io::AsyncWriteExt;
                tokio::time::sleep(Duration::from_millis(15)).await;
                let send = async {
                    for byte in varint(u32::MAX) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                        writer.write_all(&[byte]).await.unwrap();
                    }
                };
                let (_, read) = futures_util::future::join(send, read_varint(&mut reader)).await;
                read?;
                Err(AppError::internal("late response"))
            };
            let status = status_before(
                "example.invalid".into(), Instant::now() + Duration::from_millis(30), response,
            ).await;
            assert!(!status.online);
            assert_eq!(status.error.as_deref(), Some("服务器状态查询超时"));
        });
    }

    #[test]
    fn addresses_handle_ipv6_and_reject_urls() {
        assert_eq!(split_address("[::1]:25566").unwrap(), ("::1".into(), 25566));
        assert_eq!(
            split_address("example.org").unwrap(),
            ("example.org".into(), 25565)
        );
        assert!(split_address("https://example.org").is_err());
        assert!(split_address("host:0").is_err());
    }
    #[test]
    fn nbt_server_entries_preserve_unknown_fields() {
        let mut row = HashMap::new();
        row.insert("name".into(), Nbt::String("Test".into()));
        row.insert("ip".into(), Nbt::String("localhost:25565".into()));
        row.insert("acceptTextures".into(), Nbt::Byte(1));
        let root = HashMap::from([("servers".into(), Nbt::List(vec![Nbt::Compound(row)]))]);
        let bytes = fastnbt::to_bytes(&root).unwrap();
        let decoded = fastnbt::from_bytes(&bytes).unwrap();
        assert_eq!(entries(&decoded, &[0; 32])[0].address, "localhost:25565");
        assert_eq!(root, decoded);
    }

    #[test]
    fn servers_limit_compound_and_list_depth_before_deserializing() {
        let directory = crate::instances::StagingDirectory::create(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let target = ServerTarget {
            path: directory.path().join("servers.dat"), version_id: "A", instance_id: None,
        };
        for depth in [64, 65, 4096] {
            let mut compounds = [10, 0, 0].repeat(depth);
            compounds.extend(vec![0; depth]);
            let mut lists = vec![10, 0, 0, 9, 0, 0];
            lists.extend([9, 0, 0, 0, 1].repeat(depth - 2));
            lists.extend([0; 6]);
            for data in [compounds, lists] {
                let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(&data).unwrap();
                for bytes in [data, encoder.finish().unwrap()] {
                    fs::write(&target.path, bytes).unwrap();
                    let result = read_servers(&target);
                    if depth == 64 {
                        result.unwrap();
                    } else {
                        assert!(result.err().unwrap().starts_with("servers.dat 格式错误"));
                    }
                }
            }
        }
    }

    fn fixture_bytes(marker: i8) -> Vec<u8> {
        let row = Nbt::Compound(HashMap::from([
            ("name".into(), Nbt::String("Fixture bookmark".into())),
            ("ip".into(), Nbt::String("bookmark.example.invalid".into())),
            ("acceptTextures".into(), Nbt::Byte(marker)),
        ]));
        fastnbt::to_bytes(&HashMap::from([(
            "servers".to_string(),
            Nbt::List(vec![row.clone(), row]),
        )]))
        .unwrap()
    }

    fn fixture_with_size(size: usize) -> Vec<u8> {
        let mut root: HashMap<String, Nbt> = fastnbt::from_bytes(&fixture_bytes(1)).unwrap();
        root.insert(
            "padding".into(),
            Nbt::ByteArray(fastnbt::ByteArray::new(vec![])),
        );
        let overhead = fastnbt::to_bytes(&root).unwrap().len();
        root.insert(
            "padding".into(),
            Nbt::ByteArray(fastnbt::ByteArray::new(vec![0; size - overhead])),
        );
        let bytes = fastnbt::to_bytes(&root).unwrap();
        assert_eq!(bytes.len(), size);
        bytes
    }

    #[test]
    fn saving_servers_checks_raw_and_gzip_sizes_before_backup() {
        let directory = crate::instances::StagingDirectory::create(
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let target = ServerTarget {
            path: directory.path().join("servers.dat"), version_id: "A", instance_id: None,
        };
        let full = fixture_with_size(MAX_SERVERS_FILE_BYTES as usize);
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&full).unwrap();
        for (original, error) in [(full, "服务器列表文件过大"), (encoder.finish().unwrap(), "服务器列表解压过大")] {
            fs::write(&target.path, &original).unwrap();
            let entry = ServerInput {
                name: "New bookmark".into(), address: "new.example.invalid".into(), hide_address: false,
            };
            assert_eq!(save_server_inner(&target, entry, None, None).unwrap_err().detail.as_deref(), Some(error));
            assert!(fs::read(&target.path).unwrap() == original);
            assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        }

        // Incompressible data at the raw limit exceeds the stored limit after gzip framing.
        let mut file = read_servers(&target).unwrap();
        let Some(Nbt::ByteArray(padding)) = file.root.get_mut("padding") else { panic!() };
        let mut seed = 1u32;
        for byte in padding.iter_mut() {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *byte = seed as i8;
        }
        let before = fs::read(&target.path).unwrap();
        assert_eq!(write_servers(&target, &file).unwrap_err(), "服务器列表文件过大");
        assert!(fs::read(&target.path).unwrap() == before);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    fn assert_servers_file_limit(gzip: bool, expected_error: &str) {
        let directory = crate::instances::StagingDirectory::create(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target/server-bookmark-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let target = ServerTarget {
            path: directory.path().join("servers.dat"),
            version_id: "A",
            instance_id: None,
        };
        let encode = |size| {
            let bytes = fixture_with_size(size);
            if gzip {
                let mut encoder =
                    flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
                encoder.write_all(&bytes).unwrap();
                encoder.finish().unwrap()
            } else {
                bytes
            }
        };
        let limit = 16 * 1024 * 1024;
        fs::write(&target.path, encode(limit)).unwrap();
        let accepted = read_servers(&target).unwrap();
        assert_eq!(accepted.gzip, gzip);
        assert_eq!(entries(&accepted.root, &accepted.snapshot).len(), 2);
        drop(accepted);

        let original = encode(limit + 1);
        if gzip {
            assert!(original.len() < limit, "must reach the decoded size check");
        } else {
            assert_eq!(original.len(), limit + 1);
        }
        fs::write(&target.path, &original).unwrap();
        assert_eq!(read_servers(&target).err().as_deref(), Some(expected_error));
        let error = save_server_inner(
            &target,
            ServerInput {
                name: "New bookmark".into(),
                address: "new.example.invalid".into(),
                hide_address: false,
            },
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(error.detail.as_deref(), Some(expected_error));
        assert!(
            fs::read(&target.path).unwrap() == original,
            "original bytes were changed"
        );
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn m08_servers_raw_file_rejects_bytes_beyond_sixteen_mib() {
        assert_servers_file_limit(false, "服务器列表文件过大");
    }

    #[cfg(windows)]
    #[test]
    fn m08_servers_rejects_oversized_file_without_reading_its_data() {
        // Read-transfer counters are per process. The isolated child runs
        // only this test, so other tests cannot inflate the measured reads.
        const CHILD: &str = "VOXELIGHT_M08_COUNTED_READ_CHILD";
        const TEST: &str = "servers::tests::m08_servers_rejects_oversized_file_without_reading_its_data";
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(CHILD, "1")
                .output().unwrap();
            assert!(child.status.success(), "{}\n{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
            return;
        }

        #[repr(C)]
        #[derive(Default)]
        struct IoCounters {
            reads: u64,
            writes: u64,
            others: u64,
            read_bytes: u64,
            write_bytes: u64,
            other_bytes: u64,
        }
        #[link(name = "Kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn GetProcessIoCounters(process: *mut std::ffi::c_void, counters: *mut IoCounters) -> i32;
        }
        let read_bytes = || {
            let mut counters = IoCounters::default();
            // The handle is the current process pseudo-handle; counters has
            // the exact Win32 IO_COUNTERS layout and lives for the call.
            assert_ne!(unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut counters) }, 0);
            counters.read_bytes
        };

        let sandbox = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/server-read-counter").join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&sandbox).unwrap();
        let path = sandbox.join("servers.dat");
        let limit = 16 * 1024 * 1024;
        // Growing EOF avoids writing a full-size fixture.
        fs::File::create(&path).unwrap().set_len(limit + 1).unwrap();
        let before = read_bytes();
        let error = read_servers(&ServerTarget { path: path.clone(), version_id: "A", instance_id: None }).err();
        let transferred = read_bytes() - before;
        let unchanged = fs::metadata(&path).unwrap().len();
        fs::remove_dir_all(&sandbox).unwrap();
        assert_eq!(error.as_deref(), Some("服务器列表文件过大"));
        assert_eq!(unchanged, limit + 1);
        eprintln!("oversized servers.dat read transferred {transferred} bytes");
        assert!(transferred < 64 * 1024, "read {transferred} bytes before rejecting oversized file");
    }

    #[test]
    fn m08_servers_gzip_rejects_decoded_bytes_beyond_sixteen_mib() {
        assert_servers_file_limit(true, "服务器列表解压过大");
    }

    fn bookmark(target: &ServerTarget<'_>, index: usize) -> ServerExpected {
        let file = read_servers(target).unwrap();
        let row = &entries(&file.root, &file.snapshot)[index];
        ServerExpected {
            index: row.index,
            snapshot: row.snapshot.clone(),
        }
    }

    #[test]
    fn snapshots_reject_cross_environment_and_cross_row_without_writes() {
        let directory =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests").join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        let bytes = fixture_bytes(1);
        let a = ServerTarget {
            path: directory.join("servers-a.dat"),
            version_id: "A",
            instance_id: None,
        };
        let b = ServerTarget {
            path: directory.join("servers-b.dat"),
            version_id: "B",
            instance_id: None,
        };
        fs::write(&a.path, &bytes).unwrap();
        fs::write(&b.path, &bytes).unwrap();

        let expected = bookmark(&a, 0);
        assert_eq!(
            remove_server_inner(&b, 0, Some(&expected))
                .unwrap_err()
                .code,
            "server.snapshotChanged"
        );
        let forged_index = ServerExpected {
            index: 1,
            snapshot: expected.snapshot.clone(),
        };
        assert_eq!(
            remove_server_inner(&a, 1, Some(&forged_index))
                .unwrap_err()
                .code,
            "server.snapshotChanged"
        );
        // Shared game directories use the same bytes and path for different version requests.
        let shared_b = ServerTarget {
            path: a.path.clone(),
            version_id: "B",
            instance_id: None,
        };
        assert_eq!(
            remove_server_inner(&shared_b, 0, Some(&expected))
                .unwrap_err()
                .code,
            "server.snapshotChanged"
        );
        assert_eq!(fs::read(&a.path).unwrap(), bytes);
        assert_eq!(fs::read(&b.path).unwrap(), bytes);
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 2);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn changed_file_rejects_stale_edits_and_fresh_edit_and_delete_keep_unknown_nbt() {
        let directory =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/server-bookmark-tests").join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        let target = ServerTarget {
            path: directory.join("servers.dat"),
            version_id: "A",
            instance_id: None,
        };
        fs::write(&target.path, fixture_bytes(1)).unwrap();
        let stale = bookmark(&target, 0);
        // A field not represented by ServerEntry changed externally.
        let changed = fixture_bytes(0);
        fs::write(&target.path, &changed).unwrap();
        let input = || ServerInput {
            name: "Edited bookmark".into(),
            address: "edited.example.invalid".into(),
            hide_address: true,
        };

        assert_eq!(
            remove_server_inner(&target, 0, Some(&stale))
                .unwrap_err()
                .code,
            "server.snapshotChanged"
        );
        assert_eq!(
            save_server_inner(&target, input(), Some(0), None)
                .unwrap_err()
                .code,
            "server.snapshotChanged"
        );
        assert_eq!(
            save_server_inner(&target, input(), Some(0), Some(&stale))
                .unwrap_err()
                .code,
            "server.snapshotChanged"
        );
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
        assert_eq!(fs::read(&target.path).unwrap(), changed);

        let edited =
            save_server_inner(&target, input(), Some(0), Some(&bookmark(&target, 0))).unwrap();
        assert_eq!(edited.len(), 2);
        assert_eq!(edited[0].address, "edited.example.invalid");
        assert!(edited[0].hide_address);
        assert_eq!(edited[0].snapshot, bookmark(&target, 0).snapshot);
        let remaining = remove_server_inner(&target, 1, Some(&bookmark(&target, 1))).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].address, "edited.example.invalid");
        let file = read_servers(&target).unwrap();
        let Nbt::List(rows) = &file.root["servers"] else {
            panic!("server rows changed type")
        };
        let Nbt::Compound(row) = &rows[0] else {
            panic!("server row changed type")
        };
        assert_eq!(row["acceptTextures"], Nbt::Byte(0));
        assert_eq!(
            save_server_inner(&target, input(), None, None)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 4);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn audit_b_saving_servers_keeps_only_the_newest_three_launcher_backups() {
        let directory = crate::instances::StagingDirectory::create(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target/server-bookmark-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let target = ServerTarget {
            path: directory.path().join("servers.dat"),
            version_id: "A",
            instance_id: None,
        };
        fs::write(&target.path, fixture_bytes(1)).unwrap();
        let now = std::time::SystemTime::now();
        let mut backups = Vec::new();
        for age in [500u64, 400, 300, 200, 100] {
            let before = fs::read_dir(directory.path())
                .unwrap()
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            save_server_inner(
                &target,
                ServerInput {
                    name: "New bookmark".into(),
                    address: "new.example.invalid".into(),
                    hide_address: false,
                },
                None,
                None,
            )
            .unwrap();
            let name = fs::read_dir(directory.path())
                .unwrap()
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .find(|name| {
                    !before.contains(name) && is_launcher_server_backup(name)
                })
                .expect("a save creates a new launcher backup");
            let path = directory.path().join(&name);
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(now - Duration::from_secs(age))
                .unwrap();
            backups.push(name);
        }
        let unrelated = [
            directory
                .path()
                .join(format!("servers.dat.backup-{}", uuid::Uuid::new_v4())),
            directory.path().join("servers.dat.backup-not-a-uuid"),
            directory
                .path()
                .join(format!("servers2.dat.backup-{}", uuid::Uuid::new_v4())),
        ];
        for path in &unrelated {
            fs::write(path, b"user file").unwrap();
        }
        let mut kept = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| is_launcher_server_backup(name))
            .collect::<Vec<_>>();
        kept.sort();
        assert_eq!(kept.len(), 3, "{kept:?}");
        for expected in &backups[2..] {
            assert!(kept.contains(expected), "{kept:?}");
        }
        for old in &backups[..2] {
            assert!(!kept.contains(old), "{old} should have been removed");
        }
        for path in &unrelated {
            assert!(path.is_file(), "{} must not be removed", path.display());
        }
        drop(directory);
    }

    #[test]
    fn audit_b_pruning_never_deletes_an_unrecorded_uuid_backup() {
        let directory = crate::instances::StagingDirectory::create(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target/server-bookmark-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let target = ServerTarget {
            path: directory.path().join("servers.dat"),
            version_id: "A",
            instance_id: None,
        };
        fs::write(&target.path, fixture_bytes(1)).unwrap();
        let hand_made_name = format!("servers.dat.backup-{}", uuid::Uuid::new_v4());
        let hand_made = directory.path().join(&hand_made_name);
        fs::write(&hand_made, b"player copy").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&hand_made)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(5000))
            .unwrap();
        for _ in 0..4 {
            save_server_inner(
                &target,
                ServerInput {
                    name: "New bookmark".into(),
                    address: "new.example.invalid".into(),
                    hide_address: false,
                },
                None,
                None,
            )
            .unwrap();
        }
        assert!(
            hand_made.is_file(),
            "an unrecorded old-pattern backup must never be deleted"
        );
        assert_eq!(fs::read(&hand_made).unwrap(), b"player copy");
        let old_pattern = fs::read_dir(directory.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| {
                name.strip_prefix("servers.dat.backup-")
                    .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.to_string() == id))
            })
            .collect::<Vec<_>>();
        assert_eq!(old_pattern, vec![hand_made_name]);
        drop(directory);
    }

    #[test]
    fn status_reply_distinguishes_malformed_packets_from_no_answer() {
        let error_code = |bytes: &[u8]| tauri::async_runtime::block_on(read_status(bytes)).unwrap_err().code;
        assert_ne!(error_code(&[]), "server.invalidStatus");
        assert_eq!(error_code(&[0x80]), "server.invalidStatus");
        assert_eq!(error_code(&[3, 0]), "server.invalidStatus");
        assert_eq!(error_code(&[1, 1]), "server.invalidStatus");
        assert_eq!(error_code(&[3, 0, 1, b'{']), "server.invalidStatus");
        assert_eq!(error_code(&[4, 0, 2, b'{', b'}']), "server.invalidStatus");
        let status = br#"{"version":{"name":"1.21.1"}}"#;
        let mut packet = vec![status.len() as u8 + 2, 0, status.len() as u8];
        packet.extend_from_slice(status);
        assert_eq!(tauri::async_runtime::block_on(read_status(packet.as_slice())).unwrap()["version"]["name"], "1.21.1");
    }

    #[test]
    fn varint_round_trips_status_handshake_values() {
        for value in [0, 47, 255, 65535, u32::MAX] {
            assert_eq!(
                tauri::async_runtime::block_on(read_varint(&mut std::io::Cursor::new(varint(value)))).unwrap(),
                value
            );
        }
    }
}
