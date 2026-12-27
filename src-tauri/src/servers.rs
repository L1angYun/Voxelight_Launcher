use crate::{errors::{AppError, AppResult}, nbt::check_nbt_depth, state::LauncherState, storage::safe_join};
use fastnbt::Value as Nbt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap, fs,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    path::PathBuf, sync::Arc,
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
    let instance = crate::instance_paths::target_instance(&data, version, instance_id)?;
    let root = crate::instance_paths::game_directory(&data.config, version, instance)?;
    if for_write {
        // The game also saves servers.dat in this directory.
        crate::instance_guards::stopped_game_root(state, &root, instance.map(|item| item.id.as_str()))?;
    }
    Ok(ServerTarget {
        path: safe_join(&root, "servers.dat")?,
        version_id: version,
        instance_id,
    })
}

fn bookmark_bytes(target: &ServerTarget<'_>) -> Result<Option<Vec<u8>>, String> {
    let file = match fs::File::open(&target.path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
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
    Ok(Some(bytes))
}

fn read_servers(target: &ServerTarget<'_>) -> Result<ServerFile, String> {
    let Some(bytes) = bookmark_bytes(target)? else {
        return Ok(ServerFile {
            root: HashMap::new(),
            gzip: false,
            snapshot: target.snapshot(None),
        });
    };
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
// Serialize publication even across profiles and different spellings of the same folder.
fn lock_bookmarks(directory: &std::path::Path) -> AppResult<fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x04000000;
        let lock = safe_join(directory, ".voxelight-servers.lock")?;
        fs::OpenOptions::new().write(true).create_new(true).share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE).open(lock)
            .map_err(|error| match error.kind() {
                ErrorKind::AlreadyExists => snapshot_changed(),
                _ => error.to_string().into(),
            })
    }
    #[cfg(not(windows))]
    {
        let lock = fs::File::open(directory).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|_| snapshot_changed())?;
        Ok(lock)
    }
}

fn write_servers(target: &ServerTarget<'_>, file: &ServerFile) -> AppResult<[u8; 32]> {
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
    let _lock = lock_bookmarks(directory)?;
    struct PendingFile(PathBuf, bool);
    impl PendingFile {
        fn write(path: PathBuf, bytes: &[u8]) -> Result<Self, String> {
            let mut handle = fs::File::create_new(&path).map_err(|e| e.to_string())?;
            let pending = Self(path, true);
            handle.write_all(bytes).map_err(|e| e.to_string())?;
            Ok(pending)
        }
    }
    impl Drop for PendingFile {
        fn drop(&mut self) {
            if self.1 {
                let _ = crate::storage::retry_transient_io(|| fs::remove_file(&self.0));
            }
        }
    }

    let temp = PendingFile::write(directory.join(format!("servers-{}.tmp", uuid::Uuid::new_v4())), &bytes)?;
    let current = bookmark_bytes(target)?;
    if target.snapshot(current.as_deref()) != file.snapshot {
        return Err(snapshot_changed());
    }
    let backup = current.as_deref().map(|original| {
        PendingFile::write(directory.join(format!("{SERVER_BACKUP_PREFIX}{}", uuid::Uuid::new_v4())), original)
    }).transpose()?;
    crate::test_points::at(directory, "bookmark-publish");
    let result = crate::storage::retry_transient_io(|| {
        // A scanner may have delayed the last attempt. Check every time.
        if bookmark_bytes(target).map_err(std::io::Error::other)? != current {
            return Ok(false);
        }
        if current.is_some() {
            fs::rename(&temp.0, path)?;
        } else {
            match crate::storage::publish_archive_file(&temp.0, path) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => return Ok(false),
                result => result?,
            }
        }
        Ok(true)
    });
    if let Some(mut backup) = backup {
        if matches!(result, Ok(true)) || !bookmark_bytes(target).is_ok_and(|bytes| bytes == current) {
            // The backup may now be the only remaining copy.
            if matches!(result, Ok(true)) {
                prune_server_backups(directory, &backup.0);
            }
            backup.1 = false;
        }
    }
    if !result.map_err(|e| e.to_string())? {
        return Err(snapshot_changed());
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
    let _write = state.admit_file_write()?;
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
            let _write = state.admit_file_write()?;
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
            let _write = state.admit_file_write()?;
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
mod tests;
