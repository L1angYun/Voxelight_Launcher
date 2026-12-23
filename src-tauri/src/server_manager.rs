//! Independently installed vanilla servers, and imported third-party server
//! software. This registry never controls arbitrary PIDs or the game registry.
use crate::{
    errors::{expected, AppResult},
    instances::StagingDirectory,
    minecraft,
    storage::{safe_join, validate_id, LauncherState},
    updates::process::{self, Identity, Liveness},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs,
    io::{Read, Seek, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, State};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
    sync::mpsc,
};

const EULA_URL: &str = "https://www.minecraft.net/en-us/eula";
const LOG_LIMIT: u64 = 5 * 1024 * 1024;
/// The longest console line shown or saved, marker included.
const LINE_CHARS: usize = 8192;
const LINE_TRUNCATED: &str = " …[日志行已截断]";

#[path = "server_import.rs"]
pub(crate) mod import;

/// Where a server came from: downloaded from Mojang by the launcher, or
/// imported by the user. Older records have no source and are vanilla.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ServerSource {
    #[default]
    Vanilla,
    Imported,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerSettings {
    pub port: u16,
    pub max_players: u32,
    pub online_mode: bool,
    pub whitelist: bool,
    pub motd: String,
    pub difficulty: String,
    pub gamemode: String,
    pub view_distance: u32,
    pub max_memory_mb: u32,
    pub bind_address: String,
}
impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            port: 25565,
            max_players: 20,
            online_mode: true,
            whitelist: false,
            motd: "A Minecraft Server".into(),
            difficulty: "normal".into(),
            gamemode: "survival".into(),
            view_distance: 10,
            max_memory_mb: 2048,
            bind_address: String::new(),
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateServerRequest {
    pub name: String,
    pub version_id: String,
    #[serde(default)]
    pub settings: ServerSettings,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerDefinition {
    id: String,
    name: String,
    version_id: String,
    created_at: String,
    settings: ServerSettings,
    #[serde(default)]
    eula_accepted: bool,
    #[serde(default)]
    eula_accepted_at: Option<String>,
    #[serde(default)]
    jar_sha1: Option<String>,
    #[serde(default)]
    java_major: Option<u32>,
    #[serde(default)]
    install_error: Option<String>,
    #[serde(default)]
    source: ServerSource,
    /// The imported JAR to run, a file name in the server folder.
    #[serde(default)]
    jar: Option<String>,
    /// Validated relative path to a Forge/NeoForge `win_args.txt` inside the server folder.
    /// Its tokens are checked against the loader allowlist again on every launch.
    #[serde(default)]
    args_file: Option<String>,
    /// The detected server software, for display only.
    #[serde(default)]
    software: Option<String>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedServerInfo {
    pub id: String,
    pub name: String,
    pub version_id: String,
    pub created_at: String,
    pub directory: String,
    pub settings: ServerSettings,
    pub eula_accepted: bool,
    pub eula_url: String,
    pub installed: bool,
    pub java_major: Option<u32>,
    pub status: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub source: ServerSource,
    pub software: Option<String>,
    pub jar: Option<String>,
    pub args_file: Option<String>,
    /// The port players connect to: the one a running server was started on,
    /// otherwise the imported arguments file's `--port`, otherwise server-port.
    pub launch_port: u16,
    /// The imported arguments file sets the port, so server-port has no effect.
    pub port_overridden: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerLog {
    pub server_id: String,
    pub timestamp: String,
    pub stream: String,
    pub message: String,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerStateEvent {
    pub server_id: String,
    pub status: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
}
pub(crate) const CONSOLE_TIMEOUT: &str = "服务端控制台写入超时，请尝试强制停止服务端";
pub(crate) const PROCESS_UNVERIFIED: &str = "无法确认服务端进程状态";
pub(crate) const EULA_NOT_RESTORED: &str = "无法还原 eula.txt：";
pub(crate) const SETTINGS_NOT_RESTORED: &str = "无法替换服务端配置，且无法还原 server.properties";
pub(crate) const SERVER_STILL_RUNNING: &str = "此服务端仍在其他启动器会话中运行，请先停止该进程，PID ";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerRecord {
    server_id: String,
    directory: Option<PathBuf>,
    pid: u32,
    created: u64,
    bind_address: IpAddr,
    port: u16,
}

#[cfg(windows)]
fn child_created(child: &Child) -> Result<u64, String> {
    use windows::Win32::{Foundation::{FILETIME, HANDLE}, System::Threading::GetProcessTimes};
    let handle = child.raw_handle().ok_or("无法获取服务端进程 ID")?;
    let (mut created, mut exit, mut kernel, mut user) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // Child owns the handle for the duration of this query.
    unsafe { GetProcessTimes(HANDLE(handle), &mut created, &mut exit, &mut kernel, &mut user) }
        .map_err(|_| "无法获取服务端进程 ID")?;
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

fn server_records(state: &LauncherState) -> Result<PathBuf, String> {
    safe_join(&state.data_dir, "server-processes")
}

fn live_record(state: &LauncherState, id: &str, cleanup: bool) -> Result<Option<ServerRecord>, String> {
    let path = safe_join(&server_records(state)?, &format!("{id}.json"))?;
    let mut data = Vec::new();
    match fs::File::open(&path) {
        Ok(file) => file.take(4097).read_to_end(&mut data).map_err(|_| "无法读取服务端配置")?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法读取服务端配置".into()),
    };
    if let Ok(record) = serde_json::from_slice::<ServerRecord>(&data) {
        if data.len() <= 4096 && record.server_id.eq_ignore_ascii_case(id) && record.pid != 0 && record.created != 0 && record.port != 0 {
            let liveness = process::liveness(Identity { pid: record.pid, created: record.created });
            if let Some(saved) = record.directory.as_ref().filter(|_| liveness != Liveness::Stale) {
                let dir = server_directory(state, id)?.canonicalize().map_err(|_| PROCESS_UNVERIFIED)?;
                #[cfg(windows)]
                let matches = {
                    use std::os::windows::ffi::OsStrExt;
                    use windows::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
                    let saved: Vec<_> = saved.as_os_str().encode_wide().collect();
                    let dir: Vec<_> = dir.as_os_str().encode_wide().collect();
                    // Compare the saved spelling without opening a path from another profile.
                    unsafe { CompareStringOrdinal(&saved, &dir, true) == CSTR_EQUAL }
                };
                #[cfg(not(windows))]
                let matches = *saved == dir;
                if !matches {
                    return Ok(None);
                }
            }
            match liveness {
                Liveness::Alive => return Ok(Some(record)),
                Liveness::Unknown => return Err(PROCESS_UNVERIFIED.into()),
                Liveness::Stale => {}
            }
        }
    }
    if cleanup {
        fs::remove_file(path).map_err(|_| "无法替换服务端配置")?;
    }
    Ok(None)
}

fn check_previous_server(state: &LauncherState, id: &str) -> Result<(), String> {
    if let Some(record) = live_record(state, id, true)? {
        return Err(format!("{SERVER_STILL_RUNNING}{}", record.pid));
    }
    Ok(())
}

fn server_binding(settings: &ServerSettings, port: u16) -> SocketAddr {
    let ip = settings.bind_address.parse().unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    SocketAddr::new(ip, port)
}

fn bindings_overlap(a: SocketAddr, b: SocketAddr) -> bool {
    a.port() == b.port() && (a.ip().is_unspecified() || b.ip().is_unspecified() || a.ip() == b.ip())
}

#[derive(Default, PartialEq)]
enum ExitPhase {
    #[default]
    Open,
    Stopping,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChildExit {
    code: Option<i32>,
    success: bool,
}

enum ExitQuery {
    Exited(ChildExit),
    Running,
    Error(std::io::Error),
}

enum ExitOutcome {
    Exited(ChildExit),
    QueryFailed(std::io::Error),
}

struct ExitReport {
    status: &'static str,
    exit_code: Option<i32>,
    message: String,
}

/// Retires the process record only for a confirmed exit. A failed query keeps
/// the record so the still-running or unknown process stays visible.
fn finish_monitored_exit(outcome: &ExitOutcome, record: Option<&Path>) -> ExitReport {
    match outcome {
        ExitOutcome::Exited(exit) => {
            if let Some(path) = record {
                let _ = fs::remove_file(path);
            }
            ExitReport {
                status: if exit.success { "stopped" } else { "error" },
                exit_code: exit.code,
                message: format!("服务端已退出，退出码 {:?}", exit.code),
            }
        }
        ExitOutcome::QueryFailed(error) => ExitReport {
            status: "error",
            exit_code: None,
            message: format!("无法读取服务端退出状态：{error}"),
        },
    }
}

fn query_child_exit(child: &mut Child) -> ExitQuery {
    match child.try_wait() {
        Ok(Some(status)) => ExitQuery::Exited(ChildExit {
            code: status.code(),
            success: status.success(),
        }),
        Ok(None) => ExitQuery::Running,
        Err(error) => ExitQuery::Error(error),
    }
}

struct FailedSpawn {
    error: String,
    child: Option<Child>,
    record: Option<PathBuf>,
}

impl FailedSpawn {
    fn error(error: impl Into<String>) -> Self {
        Self { error: error.into(), child: None, record: None }
    }
}

trait SpawnCleanupTarget {
    fn start_kill(&mut self) -> std::io::Result<()>;
    fn try_wait(&mut self) -> std::io::Result<Option<()>>;
}

impl SpawnCleanupTarget for Child {
    fn start_kill(&mut self) -> std::io::Result<()> {
        Child::start_kill(self)
    }
    fn try_wait(&mut self) -> std::io::Result<Option<()>> {
        Child::try_wait(self).map(|status| status.map(|_| ()))
    }
}

fn cleanup_spawned_child(
    target: &mut impl SpawnCleanupTarget,
    record: Option<&Path>,
    timeout: Duration,
) -> Result<(), String> {
    if let Err(error) = target.start_kill() {
        return Err(format!("无法终止未完成启动的服务端进程：{error}"));
    }
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match target.try_wait() {
            Ok(Some(())) => break,
            Ok(None) if std::time::Instant::now() >= deadline => {
                return Err("等待未完成启动的服务端进程退出超时".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => {
                return Err(format!("无法确认未完成启动的服务端进程退出状态：{error}"));
            }
        }
    }
    if let Some(path) = record {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("无法删除未完成启动的服务端进程记录：{error}"));
            }
        }
    }
    Ok(())
}

const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(100);
const EXIT_QUERY_RETRIES: u32 = 5;
const SPAWN_CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

async fn cleanup_failed_spawn_after_start(
    child: Option<Child>,
    record: Option<PathBuf>,
) -> Result<(), String> {
    let Some(mut child) = child else {
        return Ok(());
    };
    tokio::task::spawn_blocking(move || {
        cleanup_spawned_child(&mut child, record.as_deref(), SPAWN_CLEANUP_TIMEOUT)
    })
    .await
    .map_err(|_| "清理未完成启动的服务端进程的任务异常中断".to_owned())?
}

async fn wait_for_child_exit<T>(
    state: &mut T,
    receiver: &mut mpsc::Receiver<()>,
    mut query: impl FnMut(&mut T) -> ExitQuery,
    mut on_stop: impl FnMut(&mut T) -> Result<(), String>,
    mut on_stop_error: impl FnMut(&mut T, String),
) -> ExitOutcome {
    let mut consecutive_errors = 0u32;
    loop {
        if receiver.try_recv().is_ok() {
            if let Err(error) = on_stop(state) {
                on_stop_error(state, error);
            }
        }
        match query(state) {
            ExitQuery::Exited(exit) => return ExitOutcome::Exited(exit),
            ExitQuery::Running => consecutive_errors = 0,
            ExitQuery::Error(error) => {
                consecutive_errors += 1;
                if consecutive_errors >= EXIT_QUERY_RETRIES {
                    return ExitOutcome::QueryFailed(error);
                }
            }
        }
        tokio::time::sleep(EXIT_POLL_INTERVAL).await;
    }
}

struct OwnedServer {
    pid: u32,
    binding: SocketAddr,
    record: Option<PathBuf>,
    alive: AtomicBool,
    stdin: tokio::sync::Mutex<Option<ChildStdin>>,
    kill: mpsc::Sender<()>,
    status: Mutex<String>,
    exit_code: Mutex<Option<i32>>,
}
impl OwnedServer {
    /// Every status change goes through here so a late stop cannot replace a
    /// final state the monitor already published.
    fn transition_status(&self, next: &str) -> bool {
        let Ok(mut status) = self.status.lock() else {
            return false;
        };
        let allowed = match status.as_str() {
            "starting" => matches!(next, "running" | "stopping" | "stopped" | "error"),
            "running" => matches!(next, "stopping" | "stopped" | "error"),
            "stopping" => matches!(next, "stopped" | "error"),
            _ => false,
        };
        if allowed {
            *status = next.to_owned();
        }
        allowed
    }
}
#[derive(Default)]
pub struct ServerRegistry {
    processes: Mutex<HashMap<String, Arc<OwnedServer>>>,
    logs: Mutex<HashMap<String, VecDeque<ServerLog>>>,
    /// The stdout and stderr pumps both write the console file: one rotates
    /// and appends at a time, or a second rotation replaces the full archive.
    console_file: Mutex<()>,
    operation: tokio::sync::Mutex<()>,
    exit: Mutex<ExitPhase>,
}
impl ServerRegistry {
    fn process(&self, id: &str) -> Result<Option<Arc<OwnedServer>>, String> {
        Ok(self
            .processes
            .lock()
            .map_err(|_| "服务端进程锁异常")?
            .get(id)
            .cloned())
    }
    /// Only children this session can stop (a lock failure counts as running).
    pub(crate) fn any_running(&self) -> bool {
        self.processes
            .lock()
            .map(|processes| processes.values().any(|entry| entry.alive.load(Ordering::SeqCst)))
            .unwrap_or(true)
    }

    /// Reset and update must also wait for earlier sessions' servers.
    pub(crate) fn any_running_with_records(&self, state: &LauncherState) -> bool {
        self.any_running() || self.previous_running(state, None).unwrap_or(true)
    }

    #[cfg(test)]
    pub(crate) fn fixture_alive(&self, id: &str) {
        let (kill, _) = mpsc::channel(1);
        let entry = Arc::new(OwnedServer {
            pid: 1,
            binding: SocketAddr::from(([0, 0, 0, 0], 25565)),
            record: None,
            alive: AtomicBool::new(true),
            stdin: tokio::sync::Mutex::new(None),
            kill,
            status: Mutex::new("running".into()),
            exit_code: Mutex::new(None),
        });
        self.processes.lock().unwrap().insert(id.into(), entry);
    }

    #[cfg(test)]
    pub(crate) async fn with_locked_stdin<T>(&self, id: &str, work: impl std::future::Future<Output = T>) -> T {
        let entry = self.process(id).unwrap().unwrap();
        let _locked = entry.stdin.lock().await;
        work.await
    }

    /// Holds the server operation lock, so no server starts meanwhile.
    pub(crate) fn try_hold(&self) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        self.operation.try_lock().ok()
    }

    fn running(&self, id: &str) -> bool {
        self.process(id)
            .ok()
            .flatten()
            .is_some_and(|entry| entry.alive.load(Ordering::SeqCst))
    }
    fn binding_in_use(&self, state: &LauncherState, binding: SocketAddr) -> Result<bool, String> {
        if self.processes.lock().map_err(|_| "服务端进程锁异常")?.values()
            .any(|entry| entry.alive.load(Ordering::SeqCst) && bindings_overlap(entry.binding, binding))
        {
            return Ok(true);
        }
        self.previous_running(state, Some(binding))
    }

    fn previous_running(&self, state: &LauncherState, binding: Option<SocketAddr>) -> Result<bool, String> {
        let files = match fs::read_dir(server_records(state)?) {
            Ok(files) => files,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(_) => return Err("无法读取服务端列表".into()),
        };
        for file in files {
            let file = file.map_err(|_| "无法读取服务端列表")?;
            let name = file.file_name();
            let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json")) else { continue };
            if uuid::Uuid::parse_str(id).is_err() || self.running(id) {
                continue;
            }
            match live_record(state, id, false) {
                Ok(Some(record)) if binding.is_none_or(|addr|
                    bindings_overlap(SocketAddr::new(record.bind_address, record.port), addr)
                ) => return Ok(true),
                // Only a verified binding reserves a port. Idle checks must
                // also wait when the process state cannot be determined.
                Err(error) if binding.is_none() => return Err(error),
                _ => {}
            }
        }
        Ok(false)
    }

    fn require_stopped(&self, id: &str) -> Result<(), String> {
        if self.running(id) {
            Err("请先停止此服务端再修改设置".into())
        } else {
            Ok(())
        }
    }
    fn emit_state(&self, id: &str, app: &Option<AppHandle>) {
        if let Ok(Some(entry)) = self.process(id) {
            let event = ServerStateEvent {
                server_id: id.into(),
                status: entry
                    .status
                    .lock()
                    .map(|s| s.clone())
                    .unwrap_or_else(|_| "error".into()),
                pid: entry.alive.load(Ordering::SeqCst).then_some(entry.pid),
                exit_code: entry.exit_code.lock().ok().and_then(|code| *code),
            };
            if let Some(app) = app {
                let _ = app.emit("launcher://server-state", event);
            }
        }
    }
    fn log(&self, id: &str, dir: &Path, stream: &str, text: &str, app: &Option<AppHandle>) {
        self.log_line(id, dir, stream, text, false, app);
    }
    fn log_line(&self, id: &str, dir: &Path, stream: &str, text: &str, truncated: bool, app: &Option<AppHandle>) {
        let event = ServerLog {
            server_id: id.into(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            stream: stream.into(),
            message: redact_console_line(text, truncated),
        };
        if let Ok(mut logs) = self.logs.lock() {
            let ring = logs.entry(id.into()).or_default();
            ring.push_back(event.clone());
            while ring.len() > 500 {
                ring.pop_front();
            }
        }
        if let Ok(path) = safe_join(dir, "launcher-console.jsonl") {
            let _file = self.console_file.lock().unwrap_or_else(|error| error.into_inner());
            let result = (|| -> Result<(), String> {
                if fs::metadata(&path).is_ok_and(|metadata| metadata.len() > LOG_LIMIT) {
                    let previous = safe_join(dir, "launcher-console.previous.jsonl")?;
                    fs::rename(&path, previous).map_err(|_| "无法轮换服务端日志")?;
                }
                let mut file = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .map_err(|_| "无法保存服务端日志")?;
                let encoded = serde_json::to_string(&event).map_err(|_| "日志编码失败")?;
                writeln!(file, "{encoded}").map_err(|_| "无法写入服务端日志")?;
                Ok(())
            })();
            let _ = result;
        }
        if let Some(app) = app {
            let _ = app.emit("launcher://server-log", &event);
        }
    }
    pub(crate) fn request_exit(&self, prevent: impl FnOnce()) -> bool {
        let mut phase = self.exit.lock().unwrap_or_else(|error| error.into_inner());
        match *phase {
            ExitPhase::Ready => false,
            ExitPhase::Stopping => {
                prevent();
                false
            }
            ExitPhase::Open if !self.any_running() => {
                *phase = ExitPhase::Ready;
                false
            }
            ExitPhase::Open => {
                *phase = ExitPhase::Stopping;
                prevent();
                true
            }
        }
    }

    pub(crate) async fn shutdown(&self, budget: Duration) {
        let deadline = tokio::time::Instant::now() + budget;
        let ids = self.processes.lock().unwrap_or_else(|error| error.into_inner())
            .iter().filter(|(_, entry)| entry.alive.load(Ordering::SeqCst))
            .map(|(id, _)| id.clone()).collect::<Vec<_>>();
        let wait = || async {
            while self.any_running() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        };
        // Force stop is queued and the child monitor polls every 100 ms.
        let grace = deadline - Duration::from_millis(500).min(budget);
        if tokio::time::timeout_at(grace, async {
            futures_util::future::join_all(ids.iter().map(|id| self.stop(id, false, &None, None))).await;
            wait().await;
        }).await.is_err() {
            for id in &ids {
                let _ = self.stop(id, true, &None, None).await;
            }
            let _ = tokio::time::timeout_at(deadline, wait()).await;
        }
        *self.exit.lock().unwrap_or_else(|error| error.into_inner()) = ExitPhase::Ready;
    }

    #[cfg(test)]
    fn cleanup_failed_spawn(child: &mut Child, record: Option<&Path>) -> Result<(), String> {
        cleanup_spawned_child(child, record, SPAWN_CLEANUP_TIMEOUT)
    }

    #[cfg(test)]
    fn spawn_owned(
        self: &Arc<Self>,
        id: String,
        dir: PathBuf,
        records: &Path,
        binding: SocketAddr,
        command: Command,
        app: Option<AppHandle>,
        before_spawn: impl FnOnce() -> Result<(), String>,
    ) -> Result<ServerStateEvent, String> {
        self.spawn_owned_pending(id, dir, records, binding, command, app, before_spawn)
            .map_err(|failure| {
                let mut error = failure.error;
                if let Some(mut child) = failure.child {
                    if let Err(cleanup) =
                        Self::cleanup_failed_spawn(&mut child, failure.record.as_deref())
                    {
                        error = format!("{error}；{cleanup}");
                    }
                }
                error
            })
    }

    fn spawn_owned_pending(
        self: &Arc<Self>,
        id: String,
        dir: PathBuf,
        records: &Path,
        binding: SocketAddr,
        mut command: Command,
        app: Option<AppHandle>,
        before_spawn: impl FnOnce() -> Result<(), String>,
    ) -> Result<ServerStateEvent, FailedSpawn> {
        // An exit request must see the child or prevent this spawn, including after a long Java probe.
        let phase = self.exit.lock().map_err(|_| FailedSpawn::error("服务端进程锁异常"))?;
        if *phase != ExitPhase::Open {
            return Err(FailedSpawn::error("已有服务端操作正在进行"));
        }
        if self.running(&id) {
            return Err(FailedSpawn::error("此服务端已经运行"));
        }
        #[cfg(windows)]
        fs::create_dir_all(records).map_err(|_| FailedSpawn::error("无法创建服务端配置文件"))?;
        #[cfg(windows)]
        let directory = dir.canonicalize().map_err(|_| FailedSpawn::error(PROCESS_UNVERIFIED))?;
        command
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        // The exit lock and process-record preparation may have delayed us
        // since start_game first admitted this task.
        before_spawn().map_err(|error| FailedSpawn::error(error))?;
        let mut child = command
            .spawn()
            .map_err(|error| FailedSpawn::error(format!("无法启动服务端 Java：{error}")))?;
        let mut record_path = None;
        let setup = (|| -> Result<(u32, ChildStdin, Option<ChildStdout>, Option<ChildStderr>, Option<PathBuf>), String> {
            let pid = child.id().ok_or_else(|| "无法获取服务端进程 ID".to_owned())?;
            let stdin = child.stdin.take().ok_or_else(|| "无法打开服务端控制台输入".to_owned())?;
            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            #[cfg(windows)]
            let record = {
                let name = format!("{id}.json");
                let path = safe_join(records, &name)?;
                let data = ServerRecord {
                    server_id: id.clone(),
                    directory: Some(directory),
                    pid,
                    created: child_created(&child)?,
                    bind_address: binding.ip(),
                    port: binding.port(),
                };
                atomic_write(records, &name, &serde_json::to_vec(&data).map_err(|_| "服务端配置编码失败")?)?;
                record_path = Some(path.clone());
                Some(path)
            };
            #[cfg(not(windows))]
            let record = None;
            Ok((pid, stdin, stdout, stderr, record))
        })();
        let (pid, stdin, stdout, stderr, record) = match setup {
            Ok(parts) => parts,
            Err(error) => {
                drop(phase);
                return Err(FailedSpawn { error, child: Some(child), record: record_path });
            }
        };
        let (kill, receiver) = mpsc::channel(1);
        let entry = Arc::new(OwnedServer {
            pid,
            binding,
            record,
            alive: AtomicBool::new(true),
            stdin: tokio::sync::Mutex::new(Some(stdin)),
            kill,
            status: Mutex::new("starting".into()),
            exit_code: Mutex::new(None),
        });
        let inserted = self
            .processes
            .lock()
            .map_err(|_| "服务端进程锁异常".to_owned())
            .map(|mut processes| {
                processes.insert(id.clone(), entry.clone());
            });
        if let Err(error) = inserted {
            drop(phase);
            return Err(FailedSpawn { error, child: Some(child), record: record_path });
        }
        drop(phase);
        self.log(
            &id,
            &dir,
            "launcher",
            &format!("服务端进程已启动，PID {pid}"),
            &app,
        );
        self.emit_state(&id, &app);
        if let Some(stdout) = stdout {
            let registry = self.clone();
            let id = id.clone();
            let dir = dir.clone();
            let app = app.clone();
            let entry = entry.clone();
            tokio::spawn(async move {
                registry.pump(stdout, entry, id, dir, "stdout", app).await;
            });
        }
        if let Some(stderr) = stderr {
            let registry = self.clone();
            let id = id.clone();
            let dir = dir.clone();
            let app = app.clone();
            let entry = entry.clone();
            tokio::spawn(async move {
                registry.pump(stderr, entry, id, dir, "stderr", app).await;
            });
        }
        let registry = self.clone();
        let monitor_id = id.clone();
        tokio::spawn(async move {
            registry
                .monitor(child, receiver, entry, monitor_id, dir, app)
                .await;
        });
        Ok(ServerStateEvent {
            server_id: id,
            status: "starting".into(),
            pid: Some(pid),
            exit_code: None,
        })
    }
    async fn pump<R: AsyncRead + Unpin>(
        &self,
        mut read: R,
        entry: Arc<OwnedServer>,
        id: String,
        dir: PathBuf,
        stream: &str,
        app: Option<AppHandle>,
    ) {
        let mut chunk = [0u8; 4096];
        let mut line = Vec::new();
        let mut truncated = false;
        loop {
            match read.read(&mut chunk).await {
                Ok(0) => break,
                Ok(size) => {
                    for byte in &chunk[..size] {
                        if *byte == b'\n' {
                            let text = String::from_utf8_lossy(&line);
                            self.process_line(&entry, &id, &dir, stream, text.trim_end_matches('\r'), truncated, &app);
                            line.clear();
                            truncated = false;
                        } else if line.len() < 16384 {
                            line.push(*byte);
                        } else {
                            truncated = true;
                        }
                    }
                }
                Err(_) => {
                    if self.current_session(&id, &entry) {
                        self.log(&id, &dir, "launcher", "服务端控制台读取结束", &app);
                    }
                    break;
                }
            }
        }
        if !line.is_empty() {
            let text = String::from_utf8_lossy(&line);
            self.process_line(&entry, &id, &dir, stream, &text, truncated, &app);
        }
    }
    fn current_session(&self, id: &str, origin: &Arc<OwnedServer>) -> bool {
        self.process(id)
            .ok()
            .flatten()
            .is_some_and(|current| Arc::ptr_eq(&current, origin))
    }
    fn process_line(
        &self,
        origin: &Arc<OwnedServer>,
        id: &str,
        dir: &Path,
        stream: &str,
        text: &str,
        truncated: bool,
        app: &Option<AppHandle>,
    ) {
        let Some(current) = self.process(id).ok().flatten().filter(|current| Arc::ptr_eq(current, origin)) else {
            return;
        };
        self.log_line(id, dir, stream, text, truncated, app);
        if text.contains("Done (") && text.contains("For help") {
            if current.alive.load(Ordering::SeqCst) {
                current.transition_status("running");
                self.emit_state(id, app);
            }
        }
    }
    async fn monitor(
        &self,
        mut child: Child,
        mut receiver: mpsc::Receiver<()>,
        entry: Arc<OwnedServer>,
        id: String,
        dir: PathBuf,
        app: Option<AppHandle>,
    ) {
        let outcome = wait_for_child_exit(
            &mut child,
            &mut receiver,
            query_child_exit,
            |child| child.start_kill().map_err(|error| error.to_string()),
            |_, error| {
                if self.current_session(&id, &entry) {
                    self.log(
                        &id,
                        &dir,
                        "launcher",
                        &format!("强制停止请求失败：{error}"),
                        &app,
                    );
                }
            },
        )
        .await;
        // Retire the record before a restart can publish another one at this path.
        let report = finish_monitored_exit(&outcome, entry.record.as_deref());
        entry.alive.store(false, Ordering::SeqCst);
        *entry.stdin.lock().await = None;
        if self.current_session(&id, &entry) {
            entry.transition_status(report.status);
            if let Ok(mut value) = entry.exit_code.lock() {
                *value = report.exit_code;
            }
            self.log(&id, &dir, "launcher", &report.message, &app);
            self.emit_state(&id, &app);
        }
    }
    async fn write_command(&self, id: &str, command: &str, turn: Option<&crate::assistant::session::Signal>) -> Result<(), String> {
        let command = validate_console_command(command)?;
        let entry = self
            .process(id)?
            .filter(|entry| entry.alive.load(Ordering::SeqCst))
            .ok_or("此服务端未由当前启动器运行，无法发送命令")?;
        tokio::time::timeout(Duration::from_secs(5), async {
            // Bound only the wait for stdin. A write in progress keeps the console timeout.
            let mut stdin = if let Some(turn) = turn {
                let deadline = turn.deadline();
                let guard = turn.until_cancelled(async {
                    match deadline {
                        Some(end) => tokio::time::timeout_at(end.into(), entry.stdin.lock()).await
                            .map_err(|_| crate::assistant::llm::TURN_EXPIRED),
                        None => Ok(entry.stdin.lock().await),
                    }
                }).await??;
                if turn.stopped() {
                    return Err(crate::assistant::session::INVALID.into());
                }
                if deadline.is_some_and(|end| std::time::Instant::now() >= end) {
                    return Err(crate::assistant::llm::TURN_EXPIRED.into());
                }
                guard
            } else {
                entry.stdin.lock().await
            };
            let stdin = stdin.as_mut().ok_or("服务端控制台已关闭")?;
            stdin
                .write_all(format!("{command}\n").as_bytes())
                .await
                .map_err(|_| "无法写入服务端控制台")?;
            stdin
                .flush()
                .await
                .map_err(|_| "服务端控制台刷新失败".to_owned())
        })
        .await
        .map_err(|_| CONSOLE_TIMEOUT)?
    }
    async fn stop(
        &self, id: &str, force: bool, app: &Option<AppHandle>, turn: Option<&crate::assistant::session::Signal>,
    ) -> Result<(), String> {
        let entry = self
            .process(id)?
            .filter(|entry| entry.alive.load(Ordering::SeqCst))
            .ok_or("只能停止当前启动器启动且仍在运行的服务端")?;
        if force {
            entry
                .kill
                .try_send(())
                .map_err(|_| "强制停止请求正在处理中")?;
        } else {
            self.write_command(id, "stop", turn).await?;
        }
        entry.transition_status("stopping");
        self.emit_state(id, app);
        Ok(())
    }
}

fn servers_root(state: &LauncherState) -> Result<PathBuf, String> {
    safe_join(&state.data_dir, "servers")
}
fn server_directory(state: &LauncherState, id: &str) -> Result<PathBuf, String> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err("服务端标识无效".into());
    }
    safe_join(&servers_root(state)?, id)
}
fn load_definition(dir: &Path) -> Result<ServerDefinition, String> {
    let path = safe_join(dir, "server.json")?;
    let metadata = fs::metadata(&path).map_err(|_| "服务端不存在")?;
    if metadata.len() > 128 * 1024 {
        return Err("服务端配置过大".into());
    }
    let definition: ServerDefinition =
        serde_json::from_slice(&fs::read(path).map_err(|_| "无法读取服务端配置")?)
            .map_err(|_| "服务端配置格式无效")?;
    if dir.file_name().and_then(|value| value.to_str()) != Some(definition.id.as_str()) {
        return Err("服务端目录与标识不匹配".into());
    }
    validate_id(&definition.version_id)?;
    validate_settings(&definition.settings)?;
    Ok(definition)
}
fn save_definition(dir: &Path, definition: &ServerDefinition) -> Result<(), String> {
    atomic_write(
        dir,
        "server.json",
        &serde_json::to_vec_pretty(definition).map_err(|_| "服务端配置编码失败")?,
    )
}
struct StagedFile {
    temp: PathBuf,
    target: PathBuf,
}

impl StagedFile {
    fn prepare(dir: &Path, name: &str, bytes: &[u8]) -> Result<Self, String> {
        let target = safe_join(dir, name)?;
        let temp = safe_join(dir, &format!(".{}.tmp", uuid::Uuid::new_v4()))?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|_| "无法创建服务端配置文件")?;
        let staged = Self { temp, target };
        file.write_all(bytes).map_err(|_| "无法写入服务端配置")?;
        file.sync_all().map_err(|_| "无法同步服务端配置")?;
        Ok(staged)
    }

    fn publish(&self) -> Result<(), String> {
        fs::rename(&self.temp, &self.target).map_err(|_| "无法替换服务端配置".into())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temp);
    }
}

fn atomic_write(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    StagedFile::prepare(dir, name, bytes)?.publish()
}

fn save_settings(dir: &Path, definition: &ServerDefinition) -> Result<(), String> {
    let previous = existing_properties(dir)?;
    let updated = update_properties(previous.as_deref().unwrap_or_default(), &definition.settings);
    if updated.len() as u64 > MAX_PROPERTIES_BYTES {
        return Err("server.properties 过大".into());
    }
    let properties = StagedFile::prepare(dir, "server.properties", updated.as_bytes())?;
    let json = serde_json::to_vec_pretty(definition).map_err(|_| "服务端配置编码失败")?;
    let config = StagedFile::prepare(dir, "server.json", &json)?;
    // Rollback must still work if the second rename runs out of disk space.
    let rollback = previous.map(|text| StagedFile::prepare(dir, "server.properties", text.as_bytes())).transpose()?;
    properties.publish()?;
    if let Err(error) = config.publish() {
        let restored = match rollback {
            Some(old) => old.publish().is_ok(),
            None => fs::remove_file(&properties.target).is_ok(),
        };
        if !restored {
            return Err(SETTINGS_NOT_RESTORED.into());
        }
        return Err(error);
    }
    Ok(())
}

fn validate_settings(settings: &ServerSettings) -> Result<(), String> {
    if settings.port == 0
        || !(1..=10000).contains(&settings.max_players)
        || !(2..=32).contains(&settings.view_distance)
        || !(512..=65536).contains(&settings.max_memory_mb)
    {
        return Err("端口、人数、视距或内存设置超出允许范围".into());
    }
    if !["peaceful", "easy", "normal", "hard"].contains(&settings.difficulty.as_str())
        || !["survival", "creative", "adventure", "spectator"].contains(&settings.gamemode.as_str())
    {
        return Err("难度或游戏模式无效".into());
    }
    if settings.motd.chars().count() > 256 || settings.motd.chars().any(char::is_control) {
        return Err("MOTD 最多 256 个字符，不能包含换行或控制字符".into());
    }
    if !settings.bind_address.is_empty()
        && settings.bind_address.parse::<std::net::IpAddr>().is_err()
    {
        return Err("监听地址必须留空或填写有效的 IP 地址".into());
    }
    Ok(())
}
const MAX_PROPERTIES_BYTES: u64 = 1024 * 1024;

fn read_property_text(reader: impl Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    reader.take(MAX_PROPERTIES_BYTES + 1).read_to_end(&mut bytes)
        .map_err(|_| "无法读取 server.properties")?;
    if bytes.len() as u64 > MAX_PROPERTIES_BYTES {
        return Err("server.properties 过大".into());
    }
    String::from_utf8(bytes).map_err(|_| "server.properties 不是有效 UTF-8 文本".into())
}

fn existing_properties(dir: &Path) -> Result<Option<String>, String> {
    let path = safe_join(dir, "server.properties")?;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法读取 server.properties".into()),
    };
    let metadata = file.metadata().map_err(|_| "无法读取 server.properties")?;
    if !metadata.is_file() {
        return Err("无法读取 server.properties".into());
    }
    if metadata.len() > MAX_PROPERTIES_BYTES {
        return Err("server.properties 过大".into());
    }
    read_property_text(file).map(Some)
}

fn properties(dir: &Path) -> Result<String, String> {
    Ok(existing_properties(dir)?.unwrap_or_default())
}
fn property_pair(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with(['#', '!']) || trimmed.is_empty() {
        return None;
    }
    let index = trimmed.find(['=', ':'])?;
    Some((trimmed[..index].trim(), trimmed[index + 1..].trim_start()))
}
fn java_escape(value: &str) -> String {
    let mut output = String::new();
    for unit in value.encode_utf16() {
        match unit {
            92 => output.push_str("\\\\"),
            10 => output.push_str("\\n"),
            13 => output.push_str("\\r"),
            9 => output.push_str("\\t"),
            32 => output.push_str("\\ "),
            33..=126 => output.push(char::from_u32(unit as u32).unwrap()),
            _ => output.push_str(&format!("\\u{unit:04x}")),
        }
    }
    output
}
fn java_unescape(value: &str) -> Result<String, String> {
    let mut output = Vec::new();
    let mut chars = value.chars();
    while let Some(value) = chars.next() {
        if value != '\\' {
            let mut encoded = [0; 2];
            output.extend_from_slice(value.encode_utf16(&mut encoded));
            continue;
        }
        match chars.next() {
            Some('u') => {
                let digits: String = chars.by_ref().take(4).collect();
                if digits.len() != 4 {
                    return Err("Java 属性转义不完整".into());
                }
                output.push(u16::from_str_radix(&digits, 16).map_err(|_| "Java 属性转义无效")?);
            }
            Some('n') => output.push(10),
            Some('r') => output.push(13),
            Some('t') => output.push(9),
            Some(c) => {
                let mut encoded = [0; 2];
                output.extend_from_slice(c.encode_utf16(&mut encoded));
            }
            None => return Err("Java 属性转义不完整".into()),
        }
    }
    String::from_utf16(&output).map_err(|_| "Java 属性 Unicode 无效".into())
}
/// What a vanilla dedicated server runs with for a key server.properties
/// leaves out. Only the difficulty differs from a new server's settings.
fn vanilla_property_defaults() -> ServerSettings {
    ServerSettings { difficulty: "easy".into(), ..ServerSettings::default() }
}
fn settings_from_properties(text: &str, base: &ServerSettings) -> Result<ServerSettings, String> {
    let map: BTreeMap<_, _> = text.lines().filter_map(property_pair).collect();
    // A key the file leaves out runs with the vanilla server default, never
    // with an older saved value; only the heap size is the launcher's own setting.
    let mut result = ServerSettings { max_memory_mb: base.max_memory_mb, ..vanilla_property_defaults() };
    macro_rules! number {
        ($key:literal,$field:ident) => {
            if let Some(value) = map.get($key) {
                result.$field = java_unescape(value)?
                    .parse()
                    .map_err(|_| format!("{} 数字格式无效", $key))?;
            }
        };
    }
    macro_rules! boolean {
        ($key:literal,$field:ident) => {
            if let Some(value) = map.get($key) {
                result.$field = match java_unescape(value)?.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(format!("{} 必须是 true 或 false", $key)),
                };
            }
        };
    }
    number!("server-port", port);
    number!("max-players", max_players);
    number!("view-distance", view_distance);
    boolean!("online-mode", online_mode);
    boolean!("white-list", whitelist);
    if let Some(value) = map.get("motd") {
        result.motd = java_unescape(value)?;
    }
    if let Some(value) = map.get("difficulty") {
        result.difficulty = match java_unescape(value)?.trim() {
            "0" => "peaceful",
            "1" => "easy",
            "2" => "normal",
            "3" => "hard",
            other => other,
        }
        .into();
    }
    if let Some(value) = map.get("gamemode") {
        result.gamemode = match java_unescape(value)?.trim() {
            "0" => "survival",
            "1" => "creative",
            "2" => "adventure",
            "3" => "spectator",
            other => other,
        }
        .into();
    }
    if let Some(value) = map.get("server-ip") {
        result.bind_address = java_unescape(value)?.trim().into();
    }
    validate_settings(&result)?;
    Ok(result)
}
fn update_properties(text: &str, settings: &ServerSettings) -> String {
    let mut values: BTreeMap<&str, String> = BTreeMap::from([
        ("server-port", settings.port.to_string()),
        ("max-players", settings.max_players.to_string()),
        ("online-mode", settings.online_mode.to_string()),
        ("white-list", settings.whitelist.to_string()),
        ("motd", java_escape(&settings.motd)),
        ("difficulty", settings.difficulty.clone()),
        ("gamemode", settings.gamemode.clone()),
        ("view-distance", settings.view_distance.to_string()),
        ("server-ip", settings.bind_address.clone()),
    ]);
    let mut updated = Vec::new();
    let keys: Vec<&str> = values.keys().copied().collect();
    for line in text.lines() {
        if let Some((key, _)) = property_pair(line) {
            if keys.contains(&key) {
                if let Some(value) = values.remove(key) {
                    updated.push(format!("{key}={value}"));
                }
                continue;
            }
        }
        updated.push(line.into());
    }
    for (key, value) in values {
        updated.push(format!("{key}={value}"));
    }
    format!("{}\n", updated.join("\n"))
}
fn eula_file_accepted(dir: &Path) -> bool {
    safe_join(dir, "eula.txt")
        .ok()
        .and_then(|path| {
            if fs::metadata(&path).ok()?.len() > 16384 {
                return None;
            }
            fs::read_to_string(path).ok()
        })
        .is_some_and(|text| {
            text.lines()
                .filter_map(property_pair)
                .filter(|(key, _)| *key == "eula")
                .last()
                .is_some_and(|(_, value)| value.trim() == "true")
        })
}
/// Java proxy properties for a managed server, from the global game proxy mode.
/// Off yields no arguments, so the command line is the same as before.
fn server_proxy_args(config: &crate::models::Config) -> Result<Vec<String>, String> {
    crate::network::Settings::from_config(config)
        .and_then(|settings| settings.game_args(&config.game_proxy_mode, &[]))
        .map_err(|error| error.code().to_owned())
}

/// A JAR file name the launcher can keep and pass to Java as it is. After
/// `-jar`, Java still reads `@name` as an arguments file, and a leading dash
/// would read as an option, so neither is ever run.
fn runnable_jar(name: &str) -> bool {
    name.len() > 4
        && !name.starts_with(['@', '-'])
        && name.to_ascii_lowercase().ends_with(".jar")
        && validate_id(name).is_ok()
}

pub(crate) const IMPORTED_JAR_MISSING: &str = "找不到导入的服务端 JAR，请重新导入此服务端";
pub(crate) const IMPORTED_ARGS_MISSING: &str = "找不到导入服务端的 win_args.txt 参数文件，请重新导入此服务端";
pub(crate) const IMPORTED_RECORD_INVALID: &str = "导入的服务端记录无效，请重新导入";

const ARGFILE_SPILL_CHARS: usize = 16_000;

/// The JAR a server runs: the downloaded vanilla server.jar, or the imported one.
fn server_jar(definition: &ServerDefinition) -> Result<&str, String> {
    match definition.source {
        ServerSource::Vanilla => Ok("server.jar"),
        ServerSource::Imported => definition
            .jar
            .as_deref()
            .filter(|jar| runnable_jar(jar))
            .ok_or_else(|| IMPORTED_RECORD_INVALID.into()),
    }
}

/// Java arguments for JAR-based servers.
fn launch_args(definition: &ServerDefinition, settings: &ServerSettings) -> Result<Vec<String>, String> {
    Ok(vec![
        "-Xms512M".into(),
        format!("-Xmx{}M", settings.max_memory_mb),
        "-jar".into(),
        server_jar(definition)?.into(),
        "nogui".into(),
    ])
}

/// Java arguments for any managed server, including imported Forge/NeoForge `win_args.txt` servers.
/// Never executes `.bat`/`.sh` scripts. On every launch the tokens are parsed again and checked
/// against the loader allowlist (`validate_args_file_tokens`), so a changed file cannot add JVM
/// options outside it (agents, `-X`/`-XX`, other system properties, `@` argument files),
/// characters other than printable ASCII, or paths outside the server folder after import.
fn launch_args_in_dir(
    definition: &ServerDefinition,
    settings: &ServerSettings,
    dir: &Path,
) -> Result<(Vec<String>, u16), String> {
    if definition.source == ServerSource::Imported {
        if let Some(rel) = definition.args_file.as_deref() {
            let (tokens, port) = import::load_and_validate_args_file(dir, rel)?;
            let mut args = vec![
                "-Xms512M".into(),
                format!("-Xmx{}M", settings.max_memory_mb),
            ];
            let total_chars: usize = tokens.iter().map(|token| token.len() + 3).sum();
            if total_chars > ARGFILE_SPILL_CHARS {
                let encoded = import::serialize_java_argfile(&tokens);
                atomic_write(dir, ".launcher-args.txt", encoded.as_bytes())?;
                args.push("@.launcher-args.txt".into());
            } else {
                args.extend(tokens.iter().cloned());
            }
            if !tokens.last().is_some_and(|last| last == "nogui") {
                args.push("nogui".into());
            }
            return Ok((args, port.unwrap_or(settings.port)));
        }
    }
    Ok((launch_args(definition, settings)?, settings.port))
}

fn require_eula(definition: &ServerDefinition, dir: &Path) -> Result<(), String> {
    if !definition.eula_accepted || !eula_file_accepted(dir) {
        Err("请先阅读 Minecraft EULA 并在界面勾选同意，才能启动服务端".into())
    } else {
        Ok(())
    }
}
fn server_info(
    state: &LauncherState,
    registry: &ServerRegistry,
    definition: ServerDefinition,
) -> Result<ManagedServerInfo, String> {
    let dir = server_directory(state, &definition.id)?;
    let mut error = definition.install_error.clone();
    let settings = match properties(&dir)
        .and_then(|text| settings_from_properties(&text, &definition.settings))
    {
        Ok(settings) => settings,
        Err(problem) => {
            error = Some(problem);
            definition.settings.clone()
        }
    };
    let process = registry.process(&definition.id)?;
    let mut previous_pid = None;
    let mut previous_port = None;
    if process.is_none() {
        match live_record(state, &definition.id, false) {
            Ok(Some(record)) => {
                previous_pid = Some(record.pid);
                previous_port = Some(record.port);
                error = Some(format!("{SERVER_STILL_RUNNING}{}", record.pid));
            }
            Ok(None) => {}
            Err(problem) => error = Some(problem),
        }
    }
    let installed = match definition.source {
        ServerSource::Vanilla => definition.jar_sha1.is_some() && safe_join(&dir, "server.jar")?.is_file(),
        ServerSource::Imported => {
            if let Some(rel) = definition.args_file.as_deref() {
                import::is_canonical_args_file_rel(rel)
                    && safe_join(&dir, rel).is_ok_and(|path| {
                        fs::symlink_metadata(&path).is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_file())
                    })
            } else {
                server_jar(&definition)
                    .and_then(|jar| safe_join(&dir, jar))
                    .is_ok_and(|path| path.is_file())
            }
        }
    };
    let status = process
        .as_ref()
        .and_then(|entry| entry.status.lock().ok().map(|status| status.clone()))
        .unwrap_or_else(|| {
            if error.is_some() {
                "error".into()
            } else {
                "stopped".into()
            }
        });
    // Read only: a launch, not this, reports an unusable arguments file.
    let args_port = match (definition.source, definition.args_file.as_deref()) {
        (ServerSource::Imported, Some(rel)) => import::load_and_validate_args_file(&dir, rel).ok().and_then(|(_, port)| port),
        _ => None,
    };
    let running_port = process
        .as_ref()
        .filter(|entry| entry.alive.load(Ordering::SeqCst))
        .map(|entry| entry.binding.port())
        .or(previous_port);
    let launch_port = running_port.or(args_port).unwrap_or(settings.port);
    Ok(ManagedServerInfo {
        id: definition.id.clone(),
        name: definition.name,
        version_id: definition.version_id,
        created_at: definition.created_at,
        directory: dir.to_string_lossy().into_owned(),
        settings,
        eula_accepted: definition.eula_accepted && eula_file_accepted(&dir),
        eula_url: EULA_URL.into(),
        installed,
        java_major: definition.java_major,
        status,
        pid: process
            .as_ref()
            .filter(|entry| entry.alive.load(Ordering::SeqCst))
            .map(|entry| entry.pid).or(previous_pid),
        exit_code: process
            .as_ref()
            .and_then(|entry| entry.exit_code.lock().ok().and_then(|code| *code)),
        error,
        source: definition.source,
        software: definition.software,
        jar: definition.jar,
        args_file: definition.args_file,
        launch_port,
        port_overridden: args_port.is_some(),
    })
}
async fn install_jar(
    state: &LauncherState,
    app: &AppHandle,
    definition: &mut ServerDefinition,
    dir: &Path,
) -> Result<Value, String> {
    let metadata =
        minecraft::official_metadata(state, &definition.version_id, &safe_join(dir, "metadata")?)
            .await?;
    if metadata["downloads"]["server"].is_null() {
        return Err("此官方版本没有可下载的 Java 服务端 JAR，请选择另一个版本".into());
    }
    let download =
        minecraft::download_from(&metadata["downloads"]["server"], dir, Some("server.jar"))?;
    minecraft::progress(
        app,
        state,
        &definition.version_id,
        "server-jar",
        0,
        1,
        0,
        download.size.unwrap_or(0),
        "下载并校验官方服务端 JAR",
    );
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    minecraft::ensure_download_with_source_and_control(state, &download, &source, Some(&state.control))
    .await?;
    definition.jar_sha1 = Some(download.sha1);
    definition.java_major = Some(minecraft::required_java_major(&metadata));
    definition.install_error = None;
    save_definition(dir, definition)?;
    Ok(metadata)
}

pub(crate) fn list_managed_servers_inner(
    state: &LauncherState,
    registry: &ServerRegistry,
) -> Result<Vec<ManagedServerInfo>, String> {
    let root = servers_root(state)?;
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(&root)
        .map_err(|_| "无法读取服务端列表")?
        .flatten()
    {
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if uuid::Uuid::parse_str(&id).is_err() {
            continue;
        }
        let dir = server_directory(state, &id)?;
        if !dir.is_dir() {
            continue;
        }
        if let Ok(definition) = load_definition(&dir) {
            result.push(server_info(state, registry, definition)?);
        }
    }
    result.sort_by(|a, b| a.created_at.cmp(&b.created_at));
    Ok(result)
}

/// The Java major a managed server would ask for when it starts: its recorded
/// major, or the version metadata it starts with. `None` means it cannot be
/// known, so the runtime sweep must keep every runtime rather than guess.
fn server_java_major(
    state: &LauncherState,
    dir: &Path,
    definition: &ServerDefinition,
) -> Option<u32> {
    if let Some(major) = definition.java_major {
        return Some(major);
    }
    let data = state.snapshot().ok()?;
    let metadata_root = safe_join(dir, "metadata").ok()?;
    if let Some(major) = crate::instances::local_profile_java_major(
        state,
        &data,
        &metadata_root,
        &definition.version_id,
    ) {
        return Some(major);
    }
    crate::instances::local_version_java_major(state, &data, &definition.version_id)
}

/// The Java majors managed servers need. Servers have no Java setting of their
/// own; a record without a major uses the metadata it would start from. `None`
/// means at least one server's requirement is unknown.
pub(crate) fn managed_server_java_majors(state: &LauncherState) -> Option<Vec<u32>> {
    let mut majors = Vec::new();
    let Ok(root) = servers_root(state) else { return None };
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(majors),
        Err(_) => return None,
    };
    for entry in entries.flatten() {
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if uuid::Uuid::parse_str(&id).is_err() {
            continue;
        }
        let Ok(dir) = server_directory(state, &id) else { continue };
        let Ok(definition) = load_definition(&dir) else { return None };
        let Some(major) = server_java_major(state, &dir, &definition) else { return None };
        majors.push(major);
    }
    Some(majors)
}

#[tauri::command]
pub fn list_managed_servers(
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
) -> Result<Vec<ManagedServerInfo>, String> {
    list_managed_servers_inner(&state, &registry)
}
#[tauri::command]
pub async fn create_managed_server(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
    request: CreateServerRequest,
    request_id: Option<String>,
) -> Result<ManagedServerInfo, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let _guard = registry
                .operation
                .try_lock()
                .map_err(|_| "已有服务端管理操作正在进行")?;
            let _download = state
                .operation
                .try_lock()
                .map_err(|_| "已有下载或启动准备任务运行")?;
            if request.name.trim().is_empty()
                || request.name.chars().count() > 80
                || request.name.chars().any(char::is_control)
            {
                return Err("服务端名称须为 1–80 个字符且不含控制字符".into());
            }
            validate_id(&request.version_id)?;
            validate_settings(&request.settings)?;
            let id = uuid::Uuid::new_v4().to_string();
            let pending = StagingDirectory::create(server_directory(&state, &id)?)
                .map_err(|_| "无法创建独立服务端目录")?;
            let dir = pending.path();
            let mut definition = ServerDefinition {
                id,
                name: request.name.trim().into(),
                version_id: request.version_id,
                created_at: chrono::Utc::now().to_rfc3339(),
                settings: request.settings,
                eula_accepted: false,
                eula_accepted_at: None,
                jar_sha1: None,
                java_major: None,
                install_error: None,
                source: ServerSource::Vanilla,
                jar: None,
                args_file: None,
                software: None,
            };
            // Closing the launcher during the installation leaves a server to retry.
            save_definition(dir, &definition)?;
            atomic_write(
                dir,
                "server.properties",
                update_properties("", &definition.settings).as_bytes(),
            )?;
            atomic_write(
                dir,
                "eula.txt",
                b"# Accept the Minecraft EULA explicitly in the launcher before starting.\neula=false\n",
            )?;
            let task = state.control.begin_with_display(
                "server-install",
                &definition.version_id,
                &format!("安装服务端 {}", definition.name),
                &definition.name,
            )?;
            let result = install_jar(&state, &app, &mut definition, dir).await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            finish_server_creation(&state, &registry, definition, pending, result)
        })
        .await
}

fn finish_server_creation(
    state: &LauncherState,
    registry: &ServerRegistry,
    mut definition: ServerDefinition,
    mut pending: StagingDirectory,
    result: Result<Value, String>,
) -> Result<ManagedServerInfo, String> {
    // A saved server can retry installation through its own start action.
    if let Err(error) = result {
        definition.install_error = Some(error);
        save_definition(pending.path(), &definition)?;
    }
    let info = server_info(state, registry, definition)?;
    pending.preserve();
    Ok(info)
}
#[tauri::command]
pub async fn update_managed_server(
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
    server_id: String,
    settings: ServerSettings,
    request_id: Option<String>,
) -> AppResult<ManagedServerInfo> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            update_managed_server_inner(&state, &registry, server_id, settings)
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn update_managed_server_inner(
    state: &LauncherState,
    registry: &ServerRegistry,
    server_id: String,
    settings: ServerSettings,
) -> Result<ManagedServerInfo, String> {
    let _guard = registry
        .operation
        .try_lock()
        .map_err(|_| "已有服务端操作正在进行")?;
    registry.require_stopped(&server_id)?;
    check_previous_server(state, &server_id)?;
    validate_settings(&settings)?;
    let dir = server_directory(state, &server_id)?;
    let mut definition = load_definition(&dir)?;
    definition.settings = settings;
    save_settings(&dir, &definition)?;
    server_info(state, registry, definition)
}
#[tauri::command]
pub async fn set_managed_server_eula(
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
    server_id: String,
    accepted: bool,
    request_id: Option<String>,
) -> AppResult<ManagedServerInfo> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            set_managed_server_eula_inner(&state, &registry, server_id, accepted)
                .await
                .map_err(expected)
        })
        .await
}

pub(crate) async fn set_managed_server_eula_inner(
    state: &LauncherState,
    registry: &ServerRegistry,
    server_id: String,
    accepted: bool,
) -> Result<ManagedServerInfo, String> {
    let _guard = registry
        .operation
        .try_lock()
        .map_err(|_| "已有服务端操作正在进行")?;
    registry.require_stopped(&server_id)?;
    check_previous_server(state, &server_id)?;
    let dir = server_directory(state, &server_id)?;
    let mut definition = load_definition(&dir)?;
    definition.eula_accepted = accepted;
    definition.eula_accepted_at = accepted.then(|| chrono::Utc::now().to_rfc3339());
    save_eula(&dir, &definition)?;
    server_info(state, registry, definition)
}
fn existing_eula(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(MAX_PROPERTIES_BYTES + 1).read_to_end(&mut bytes).map_err(|_| "无法读取服务端配置")?;
            if bytes.len() as u64 > MAX_PROPERTIES_BYTES {
                return Err("服务端配置过大".into());
            }
            Ok(Some(bytes))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("无法读取服务端配置".into()),
    }
}

fn eula_text(accepted: bool) -> String {
    format!("# Minecraft EULA: {EULA_URL}\neula={accepted}\n")
}

fn eula_files(dir: &Path, accepted: bool, existed: bool) -> Result<[PathBuf; 3], String> {
    let kind = if existed { "original" } else { "absent" };
    let name = format!(".launcher-eula-{accepted}.{kind}");
    Ok([
        safe_join(dir, &name)?, // Backups from older failed saves.
        safe_join(dir, &format!("{name}.staged"))?,
        safe_join(dir, &format!("{name}.pending"))?,
    ])
}

fn set_aside_eula(path: &Path) -> std::io::Result<()> {
    if path.try_exists()? {
        let mut saved = path.as_os_str().to_owned();
        saved.push(format!(".saved-{}", uuid::Uuid::new_v4()));
        crate::storage::retry_transient_io(|| crate::instances::publish_archive_file(path, Path::new(&saved)))?;
    }
    Ok(())
}

fn restore_eula(target: &Path, backup: &Path, existed: bool) -> std::io::Result<()> {
    crate::storage::retry_transient_io(|| {
        if existed { fs::rename(backup, target) } else { fs::remove_file(target) }
    })
}

/// Retry only the failed save's exact output. A later manual edit belongs to the user.
fn recover_eula_file(target: &Path, backup: &Path, accepted: bool, existed: bool) -> Result<(), String> {
    let failed = || format!("{EULA_NOT_RESTORED}{}", backup.display());
    let meta = match fs::symlink_metadata(backup) {
        Ok(meta) if meta.is_file() => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ => return Err(failed()),
    };
    if meta.len() > if existed { MAX_PROPERTIES_BYTES } else { 0 } {
        return Err(failed());
    }
    let current = existing_eula(target).map_err(|_| failed())?;
    if current.as_deref() == Some(eula_text(accepted).as_bytes()) {
        restore_eula(target, backup, existed).map_err(|_| failed())?;
        if existed {
            return Ok(());
        }
    } else {
        // The launcher may have stopped before publishing eula.txt.
        let original = if existed { existing_eula(backup).map_err(|_| failed())? } else { None };
        if current != original {
            return Err(failed());
        }
    }
    crate::storage::retry_transient_io(|| fs::remove_file(backup)).map_err(|_| failed())
}

fn recover_eula(dir: &Path) -> Result<(), String> {
    let target = safe_join(dir, "eula.txt")?;
    for accepted in [true, false] {
        for existed in [true, false] {
            let [legacy, backup, pending] = eula_files(dir, accepted, existed)?;
            recover_eula_file(&target, &legacy, accepted, existed)?;
            let failed = || format!("{EULA_NOT_RESTORED}{}", backup.display());
            if pending.try_exists().map_err(|_| failed())? {
                recover_eula_file(&target, &backup, accepted, existed)?;
                crate::storage::retry_transient_io(|| fs::remove_file(&pending)).map_err(|_| failed())?;
            }
        }
    }
    Ok(())
}

fn save_eula(dir: &Path, definition: &ServerDefinition) -> Result<(), String> {
    recover_eula(dir)?;
    let previous = existing_eula(&safe_join(dir, "eula.txt")?)?;
    let text = eula_text(definition.eula_accepted);
    let eula = StagedFile::prepare(dir, "eula.txt", text.as_bytes())?;
    let json = serde_json::to_vec_pretty(definition).map_err(|_| "服务端配置编码失败")?;
    let mut config = StagedFile::prepare(dir, "server.json", &json)?;
    let existed = previous.is_some();
    let [_, backup, pending] = eula_files(dir, definition.eula_accepted, existed)?;
    #[cfg(all(test, windows))]
    let _scanner;
    let mut rollback = StagedFile::prepare(dir, "eula.txt", previous.as_deref().unwrap_or_default())?;
    // The pending definition is the recovery marker. Committing server.json
    // consumes it atomically, even if a scanner prevents backup cleanup.
    set_aside_eula(&backup).map_err(|_| "无法替换服务端配置")?;
    for (file, path) in [(&mut rollback, backup), (&mut config, pending)] {
        crate::storage::retry_transient_io(|| crate::instances::publish_archive_file(&file.temp, &path))
            .map_err(|_| "无法替换服务端配置")?;
        file.temp = path;
    }
    eula.publish()?;
    #[cfg(all(test, windows))]
    {
        _scanner = tests::lock_new_eula(&eula.target, &rollback.temp);
    }
    if let Err(error) = config.publish() {
        if restore_eula(&eula.target, &rollback.temp, existed).is_err() {
            let _ = std::mem::take(&mut config.temp);
            let kept = std::mem::take(&mut rollback.temp);
            return Err(format!("{EULA_NOT_RESTORED}{}", kept.display()));
        }
        return Err(error);
    }
    Ok(())
}
async fn start_managed_server_inner(
    app: AppHandle,
    state: &Arc<LauncherState>,
    registry: &Arc<ServerRegistry>,
    server_id: String,
) -> Result<ServerStateEvent, String> {
    let _guard = registry
        .operation
        .try_lock()
        .map_err(|_| "已有服务端操作正在进行")?;
    registry.require_stopped(&server_id)?;
    let dir = server_directory(state, &server_id)?;
    let records = server_records(state)?;
    check_previous_server(state, &server_id)?;
    let mut definition = load_definition(&dir)?;
    recover_eula(&dir)?;
    require_eula(&definition, &dir)?;
    let settings = settings_from_properties(&properties(&dir)?, &definition.settings)?;
    let (launch, port) = launch_args_in_dir(&definition, &settings, &dir)?;
    if definition.source == ServerSource::Imported
        && definition.args_file.is_none()
        && !safe_join(&dir, server_jar(&definition)?)?.is_file()
    {
        return Err(IMPORTED_JAR_MISSING.into());
    }
    let binding = server_binding(&settings, port);
    if registry.binding_in_use(state, binding)? {
        return Err("另一个由启动器管理的服务端已使用此端口，请先更换端口".into());
    }
    // The server follows the global game proxy mode, and a TLS
    // proxy is refused before any download, file write or task record.
    let proxy_args = server_proxy_args(&state.snapshot()?.config)?;
    let _download = state
        .operation
        .try_lock()
        .map_err(|_| "已有下载或启动准备任务运行")?;
    let task = state.control.begin_with_display(
        "server-start",
        &definition.version_id,
        &format!("准备服务端 {}", definition.name),
        &definition.name,
    )?;
    let prepared = async {
        state.control.checkpoint().await?;
        let metadata = match definition.source {
            ServerSource::Vanilla => install_jar(state, &app, &mut definition, &dir).await?,
            // An imported server keeps its own JAR; the version's metadata
            // only chooses Java, as for a vanilla server.
            ServerSource::Imported => {
                let metadata = minecraft::official_metadata(state, &definition.version_id, &safe_join(&dir, "metadata")?).await?;
                definition.java_major = Some(minecraft::required_java_major(&metadata));
                save_definition(&dir, &definition)?;
                metadata
            }
        };
        let config = state.snapshot()?.config;
        let runtime = minecraft::select_or_install_java(
            state, &app, &config, &metadata, minecraft::JavaUse::Server(settings.max_memory_mb),
        ).await?;
        let temp = crate::storage::runtime_temp_directory(&dir)?;
        let mut command = Command::new(crate::storage::to_process_path(Path::new(&runtime.path))?);
        crate::processes::restrict_java_environment(&mut command);
        command.arg(format!("-Djava.io.tmpdir={}", crate::storage::process_path_text(&temp)?));
        command.args(&proxy_args);
        command.current_dir(crate::storage::to_process_path(&dir)?).args(&launch);
        Ok(command)
    }
    .await;
    let cleanup_id = server_id.clone();
    let cleanup_dir = dir.clone();
    let cleanup_app = app.clone();
    let mut failed_spawn = None;
    let result = finish_server_start(&state.control, &task, prepared, |command| {
        match registry.spawn_owned_pending(
            server_id,
            dir,
            &records,
            binding,
            command,
            Some(app),
            || state.control.check_spawn(&task),
        ) {
            Ok(event) => Ok(event),
            Err(failure) => {
                let error = failure.error.clone();
                failed_spawn = Some(failure);
                Err(error)
            }
        }
    }).await;
    drop(_download);
    drop(_guard);
    if let Some(failure) = failed_spawn {
        let FailedSpawn { child, record, .. } = failure;
        if let Err(error) = cleanup_failed_spawn_after_start(child, record).await {
            registry.log(
                &cleanup_id,
                &cleanup_dir,
                "launcher",
                &format!("清理未完成启动的服务端进程失败：{error}"),
                &Some(cleanup_app),
            );
        }
    }
    result
}

async fn finish_server_start(
    control: &crate::downloads::DownloadControl,
    task: &str,
    prepared: Result<Command, String>,
    spawn: impl FnOnce(Command) -> Result<ServerStateEvent, String>,
) -> Result<ServerStateEvent, String> {
    let result = match prepared {
        Ok(command) => control.start_game(task, || spawn(command)).await,
        Err(error) => Err(error),
    };
    control.finish(task, result.as_ref().err().map(String::as_str));
    result
}

pub(crate) async fn start_managed_server_for_state(
    app: AppHandle,
    state: &Arc<LauncherState>,
    registry: &Arc<ServerRegistry>,
    server_id: String,
) -> Result<ServerStateEvent, String> {
    start_managed_server_inner(app, state, registry, server_id).await
}

#[cfg(windows)]
async fn stop_previous_tree(identity: Identity, held: process::Held) -> Result<(), String> {
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

    let failed = crate::errors::SERVER_FORCE_STOP_FAILED;
    let mut buffer = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    if len == 0 || len >= buffer.len() || identity.pid == std::process::id() {
        return Err(failed.into());
    }
    let system = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
    // Keep the verified process object alive until the PID-based tree command finishes.
    if process::wait_held(&held, Duration::ZERO) {
        return Err(crate::errors::SERVER_PROCESS_UNAVAILABLE.into());
    }
    let status = Command::new(system.join("taskkill.exe"))
        .args(["/T", "/F", "/PID", &identity.pid.to_string()])
        .creation_flags(0x08000000)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .kill_on_drop(true).status().await.map_err(|_| failed)?;
    if !status.success() || !process::wait_held(&held, Duration::from_secs(5)) {
        return Err(failed.into());
    }
    Ok(())
}

#[cfg(not(windows))]
async fn stop_previous_tree(_: Identity, _: process::Held) -> Result<(), String> {
    Err(PROCESS_UNVERIFIED.into())
}

pub(crate) async fn stop_managed_server_for_state(
    app: Option<AppHandle>,
    state: &LauncherState,
    registry: &ServerRegistry,
    server_id: &str,
    force: bool,
    turn: Option<&crate::assistant::session::Signal>,
) -> Result<(), String> {
    // A blocked console must never prevent an owned server's force stop.
    if registry.running(server_id) {
        return registry.stop(server_id, force, &app, turn).await;
    }
    let _guard = registry.operation.try_lock().map_err(|_| "已有服务端操作正在进行")?;
    if registry.running(server_id) {
        return Err("已有服务端操作正在进行".into());
    }
    let dir = server_directory(state, server_id)?;
    let unavailable = crate::errors::SERVER_PROCESS_UNAVAILABLE;
    let record = live_record(state, server_id, true)?.ok_or(unavailable)?;
    if !force {
        return Err(crate::errors::SERVER_FORCE_STOP_ONLY.into());
    }
    // Older records can warn about a running process but cannot authorize a stop.
    if record.directory.is_none() {
        return Err(PROCESS_UNVERIFIED.into());
    }
    load_definition(&dir)?;
    let identity = Identity { pid: record.pid, created: record.created };
    let Some(held) = process::open_alive(identity) else {
        return match live_record(state, server_id, true)? {
            None => Err(unavailable.into()),
            Some(_) => Err(PROCESS_UNVERIFIED.into()),
        };
    };
    let result = stop_previous_tree(identity, held).await;
    if live_record(state, server_id, true)?.is_some() {
        return Err(crate::errors::SERVER_FORCE_STOP_FAILED.into());
    }
    if let Some(app) = app {
        let _ = app.emit("launcher://server-state", ServerStateEvent {
            server_id: server_id.into(), status: "stopped".into(), pid: None, exit_code: None,
        });
    }
    result
}

pub(crate) fn read_managed_server_logs_for_state(
    state: &LauncherState,
    registry: &ServerRegistry,
    server_id: &str,
    limit: Option<usize>,
) -> Result<Vec<ServerLog>, String> {
    let dir = server_directory(state, server_id)?;
    load_definition(&dir)?;
    let limit = limit.unwrap_or(100).clamp(1, 500);
    if let Some(logs) = registry
        .logs
        .lock()
        .map_err(|_| "日志锁异常")?
        .get(server_id)
    {
        return Ok(logs
            .iter()
            .skip(logs.len().saturating_sub(limit))
            .cloned()
            .map(|mut row| {
                row.message = redact_console(&row.message);
                row
            })
            .collect());
    }
    let path = safe_join(&dir, "launcher-console.jsonl")?;
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err("无法读取服务端日志".into()),
    };
    let length = file.metadata().map_err(|_| "无法读取日志大小")?.len();
    let offset = length.saturating_sub(512 * 1024);
    file.seek(std::io::SeekFrom::Start(offset))
        .map_err(|_| "无法定位日志")?;
    let mut bytes = Vec::new();
    file.take(512 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|_| "无法读取日志")?;
    let mut logs: Vec<ServerLog> = String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| serde_json::from_str::<ServerLog>(line).ok())
        .filter(|log| log.server_id == server_id)
        .collect();
    for log in &mut logs {
        log.message = redact_console(&log.message);
    }
    if logs.len() > limit {
        logs.drain(..logs.len() - limit);
    }
    Ok(logs)
}

#[tauri::command]
pub async fn start_managed_server(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
    server_id: String,
    request_id: Option<String>,
) -> AppResult<ServerStateEvent> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            start_managed_server_inner(app, &state, &registry, server_id)
                .await
                .map_err(expected)
        })
        .await
}

#[tauri::command]
pub async fn stop_managed_server(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
    server_id: String,
    force: bool,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            stop_managed_server_for_state(Some(app), &state, &registry, &server_id, force, None).await.map_err(expected)
        })
        .await
}
#[tauri::command]
pub async fn send_managed_server_command(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
    server_id: String,
    command: String,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let dir = server_directory(&state, &server_id)?;
            let command = validate_console_command(&command)?;
            registry.write_command(&server_id, &command, None).await?;
            registry.log(
                &server_id,
                &dir,
                "command",
                &format!("> {command}"),
                &Some(app),
            );
            Ok(())
        })
        .await
}
#[tauri::command]
pub fn read_managed_server_logs(
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<ServerRegistry>>,
    server_id: String,
    limit: Option<usize>,
) -> Result<Vec<ServerLog>, String> {
    read_managed_server_logs_for_state(&state, &registry, &server_id, limit.or(Some(200)))
}
fn validate_console_command(command: &str) -> Result<String, String> {
    if command.chars().any(char::is_control) {
        return Err("控制台命令不能包含换行或控制字符".into());
    }
    let command = command.trim().trim_start_matches('/');
    if command.is_empty() || command.len() > 2048 {
        return Err("控制台命令须为单行且不超过 2048 字节".into());
    }
    Ok(command.into())
}
fn redact_console(text: &str) -> String {
    // Both saved and in-memory log rows pass through redaction again on read.
    redact_console_line(text, text.ends_with(LINE_TRUNCATED))
}

fn redact_console_line(text: &str, truncated: bool) -> String {
    static PASSWORD_COMMAND: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^>\s*/?(?:login|l|register|reg|changepassword|changepw|authme\s+(?:register|password|changepassword)\s+\S+)\s+")
            .expect("constant regex")
    });
    // Some plugins take both the old and new password, or ask for confirmation.
    let safe = match PASSWORD_COMMAND.find(text) {
        Some(prefix) => format!("{}[已隐藏]", prefix.as_str()),
        None => crate::processes::redact(text),
    };
    let mut chars = safe.chars().filter(|c| !c.is_control() || *c == '\t');
    let mut kept: String = chars.by_ref().take(LINE_CHARS).collect();
    if chars.next().is_some() || (truncated && !kept.ends_with(LINE_TRUNCATED)) {
        // Keep room for the marker, so a cut line still says it was cut.
        kept = kept.chars().take(LINE_CHARS - LINE_TRUNCATED.chars().count()).collect();
        kept.push_str(LINE_TRUNCATED);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c7_server_proxy_follows_the_global_game_mode_and_refuses_tls() {
        let mut config = crate::models::Config::default();
        assert_eq!(server_proxy_args(&config).unwrap(), ["-Djava.net.useSystemProxies=true"], "System is the default");
        config.game_proxy_mode = "off".into();
        assert!(server_proxy_args(&config).unwrap().is_empty(), "Off keeps the old command line");
        config.proxy_mode = "custom".into();
        config.proxy_scheme = "http".into();
        config.proxy_host = "proxy.example.invalid".into();
        config.proxy_port = 8080;
        assert!(server_proxy_args(&config).unwrap().is_empty());
        config.game_proxy_mode = "launcher".into();
        let args = server_proxy_args(&config).unwrap();
        assert!(args.contains(&"-Dhttp.proxyHost=proxy.example.invalid".to_owned()), "{args:?}");
        config.proxy_scheme = "https".into();
        assert_eq!(server_proxy_args(&config).unwrap_err(), "proxy.tlsInheritance");
        config.game_proxy_mode = "system".into();
        assert_eq!(server_proxy_args(&config).unwrap(), ["-Djava.net.useSystemProxies=true"]);
    }

    fn definition() -> ServerDefinition {
        ServerDefinition {
            id: uuid::Uuid::new_v4().to_string(),
            name: "Fixture only".into(),
            version_id: "1.21.4".into(),
            created_at: chrono::Utc::now().to_rfc3339(),
            settings: ServerSettings::default(),
            eula_accepted: false,
            eula_accepted_at: None,
            jar_sha1: None,
            java_major: None,
            install_error: None,
            source: ServerSource::Vanilla,
            jar: None,
            args_file: None,
            software: None,
        }
    }

    #[test]
    fn failed_install_returns_the_saved_server_for_retry() {
        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
        let registry = ServerRegistry::default();
        let value = definition();
        let pending = StagingDirectory::create(server_directory(&state, &value.id).unwrap()).unwrap();
        atomic_write(pending.path(), "server.properties", update_properties("", &value.settings).as_bytes()).unwrap();
        let result = finish_server_creation(&state, &registry, value, pending, Err("offline".into()));
        let servers = list_managed_servers_inner(&state, &registry).unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].error.as_deref(), Some("offline"));
        let saved = result.unwrap();
        assert_eq!(saved.id, servers[0].id);
        assert_eq!(saved.error.as_deref(), Some("offline"));
        assert!(!saved.installed && !saved.eula_accepted);
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsaved_server_leaves_no_directory_for_retry() {
        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
        let registry = ServerRegistry::default();
        let value = definition();
        let dir = server_directory(&state, &value.id).unwrap();
        let pending = StagingDirectory::create(dir.clone()).unwrap();
        fs::create_dir(dir.join("server.json")).unwrap();
        let result = finish_server_creation(&state, &registry, value, pending, Err("offline".into()));
        assert!(result.is_err());
        assert!(!dir.exists());
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn v2_an_imported_server_runs_its_own_jar_and_never_the_vanilla_install() {
        let settings = ServerSettings::default();
        let mut value = definition();
        assert_eq!(launch_args(&value, &settings).unwrap(), ["-Xms512M", "-Xmx2048M", "-jar", "server.jar", "nogui"]);
        value.source = ServerSource::Imported;
        value.jar = Some("paper-1.21.4-123.jar".into());
        assert_eq!(launch_args(&value, &settings).unwrap(), ["-Xms512M", "-Xmx2048M", "-jar", "paper-1.21.4-123.jar", "nogui"]);
        for jar in [None, Some("../paper.jar"), Some("plugins/paper.jar"), Some("paper.zip"), Some("con.jar"), Some("@paper.jar"), Some("-paper.jar")] {
            value.jar = jar.map(Into::into);
            assert!(launch_args(&value, &settings).is_err(), "{jar:?}");
        }
        // The imported branch reads only the version's metadata, to choose Java.
        let source = crate::storage::executable_source(include_str!("server_manager.rs"));
        let start = source.split_once("async fn start_managed_server_inner(").unwrap().1.split_once("
}").unwrap().0;
        // The whole imported arm, up to the end of the match.
        let imported = start.split_once("ServerSource::Imported =>").expect("an imported branch").1;
        let imported = imported.split_once("\n        };").expect("the end of the match").0;
        assert!(imported.contains("minecraft::official_metadata("), "{imported}");
        assert!(!imported.contains("install_jar("), "{imported}");
        assert!(start.split_once("ServerSource::Vanilla =>").unwrap().1.split_once(',').unwrap().0.contains("install_jar("));
        assert!(start.contains("launch_args_in_dir(&definition, &settings, &dir)?"));
    }

    #[test]
    fn args_file_server_launches_validated_tokens_and_spills_long_command_lines() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/server-manager-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let rel = "libraries/net/neoforged/neoforge/21.1.77/win_args.txt";
        let args_path = root.join(rel);
        fs::create_dir_all(args_path.parent().unwrap()).unwrap();
        fs::write(
            &args_path,
            "# NeoForge generated args\n-DlibraryDirectory=libraries\n-p libraries/cpw/mods/bootstraplauncher/2.0.2/bootstraplauncher-2.0.2.jar\n--add-modules ALL-MODULE-PATH\ncpw.mods.bootstraplauncher.BootstrapLauncher\n--launchTarget forge_server\n--fml.neoForgeVersion 21.1.77\n--fml.mcVersion 1.21.1\n",
        )
        .unwrap();

        let settings = ServerSettings::default();
        let mut value = definition();
        value.source = ServerSource::Imported;
        value.args_file = Some(rel.into());
        value.software = Some("NeoForge".into());

        let (args, port) = launch_args_in_dir(&value, &settings, &root).unwrap();
        assert_eq!(port, settings.port);
        assert_eq!(args[0], "-Xms512M");
        assert_eq!(args[1], "-Xmx2048M");
        assert!(args.contains(&"cpw.mods.bootstraplauncher.BootstrapLauncher".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("nogui"));

        fs::write(&args_path, "cpw.mods.bootstraplauncher.BootstrapLauncher\n--port 25574\n").unwrap();
        assert_eq!(launch_args_in_dir(&value, &settings, &root).unwrap().1, 25574);

        // Long module path (> 16 KiB) spills into launcher-owned @.launcher-args.txt.
        let long_mp = (0..350)
            .map(|i| format!("libraries/org/example/mod-{i:03}/1.0/mod-{i:03}-1.0.jar"))
            .collect::<Vec<_>>()
            .join(";");
        fs::write(
            &args_path,
            format!("-p {long_mp}\ncpw.mods.bootstraplauncher.BootstrapLauncher\n--launchTarget forge_server\n--port=25575\n"),
        )
        .unwrap();
        let (spilled, port) = launch_args_in_dir(&value, &settings, &root).unwrap();
        assert_eq!(port, 25575);
        assert_eq!(spilled, ["-Xms512M", "-Xmx2048M", "@.launcher-args.txt", "nogui"]);
        let written = fs::read_to_string(root.join(".launcher-args.txt")).unwrap();
        assert!(written.contains("cpw.mods.bootstraplauncher.BootstrapLauncher"));

        // Post-import tampering with a dangerous JVM flag is caught at launch time.
        fs::write(&args_path, "-javaagent:evil.jar\ncpw.mods.bootstraplauncher.BootstrapLauncher\n").unwrap();
        let err = launch_args_in_dir(&value, &settings, &root).unwrap_err();
        assert_eq!(crate::errors::expected(err).code, "server.importArgsInvalid");

        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn running_bindings_use_startup_properties_and_respect_wildcards() {
        let dir = fixture_directory();
        let state = LauncherState::test_fixture(dir.clone(), Default::default(), crate::storage::test_client());
        let registry = ServerRegistry::default();
        let id = "fixture";
        let base = ServerSettings::default();
        let settings = settings_from_properties("server-port=25570\nserver-ip=127.0.0.1", &base).unwrap();
        registry.fixture_alive(id);
        {
            let mut processes = registry.processes.lock().unwrap();
            let entry = Arc::get_mut(processes.get_mut(id).unwrap()).unwrap();
            entry.binding = server_binding(&settings, settings.port);
        }
        let used = |host: &str, port| {
            let settings = ServerSettings { bind_address: host.into(), ..Default::default() };
            registry.binding_in_use(&state, server_binding(&settings, port)).unwrap()
        };
        assert!(!used("", base.port));
        assert!(!used("192.168.1.10", 25570));
        for address in ["127.0.0.1", "", "0.0.0.0", "::", "0:0:0:0:0:0:0:0"] {
            assert!(used(address, 25570), "{address}");
        }
        registry.process(id).unwrap().unwrap().alive.store(false, Ordering::SeqCst);
        assert!(!used("", 25570));
        drop(state);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn v2_older_server_records_read_as_vanilla() {
        let mut record = serde_json::to_value(definition()).unwrap();
        for key in ["source", "jar", "software"] {
            record.as_object_mut().unwrap().remove(key);
        }
        let read: ServerDefinition = serde_json::from_value(record).unwrap();
        assert_eq!((read.source, read.jar, read.software), (ServerSource::Vanilla, None, None));
    }
    fn fixture_directory() -> PathBuf {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/server-manager-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        root
    }
    fn cleanup(dir: &Path) {
        for name in [
            "server.json",
            "server.properties",
            "eula.txt",
            "launcher-console.jsonl",
            "launcher-console.previous.jsonl",
        ] {
            let path = dir.join(name);
            if path.exists() {
                fs::remove_file(path).unwrap();
            }
        }
        // Windows may keep the last deleted file pending while another handle closes.
        for _ in 0..20 {
            match fs::remove_dir(dir) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(error) => panic!("{error}"),
            }
        }
        fs::remove_dir(dir).unwrap();
    }
    fn run<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Runtime::new().unwrap().block_on(future)
    }
    /// How long a fixture process may take. PowerShell alone can need more than
    /// ten seconds to start on a busy CI runner. A test goes on as soon as it is ready.
    const FIXTURE_TIMEOUT: Duration = Duration::from_secs(60);
    async fn wait_for(mut predicate: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + FIXTURE_TIMEOUT;
        while !predicate() {
            assert!(
                std::time::Instant::now() < deadline,
                "fixture process timed out"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    #[test]
    fn installation_does_not_accept_eula_and_start_guard_refuses_missing_consent() {
        let dir = fixture_directory();
        let mut value = definition();
        assert!(require_eula(&value, &dir).unwrap_err().contains("EULA"));
        atomic_write(&dir, "eula.txt", b"eula=false\n").unwrap();
        assert!(require_eula(&value, &dir).is_err());
        value.eula_accepted = true;
        // A stale UI/config marker alone must never bypass the actual eula=false file.
        assert!(require_eula(&value, &dir).is_err());
        assert_eq!(
            fs::read_to_string(dir.join("eula.txt")).unwrap(),
            "eula=false\n"
        );
        cleanup(&dir);
    }
    #[test]
    fn failed_definition_publish_restores_exact_properties_or_absence() {
        let dir = fixture_directory();
        let mut value = definition();
        value.id = dir.file_name().unwrap().to_str().unwrap().into();
        value.settings.port = 25570;
        let json = dir.join("server.json");
        fs::create_dir(&json).unwrap();
        let path = dir.join("server.properties");
        for text in [None, Some(""), Some("# kept\r\nserver-port=25566\r\n")] {
            if let Some(text) = text {
                fs::write(&path, text).unwrap();
            }
            assert_eq!(save_settings(&dir, &value).unwrap_err(), "无法替换服务端配置");
            assert_eq!(existing_properties(&dir).unwrap().as_deref(), text);
            assert_eq!(crate::parts::file_count(&dir), 1 + usize::from(text.is_some()));
        }
        fs::remove_dir(json).unwrap();
        save_settings(&dir, &value).unwrap();
        assert!(properties(&dir).unwrap().contains("server-port=25570"));
        assert_eq!(load_definition(&dir).unwrap().settings.port, 25570);
        cleanup(&dir);
    }

    #[cfg(windows)]
    thread_local! {
        static LOCK_EULA: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[cfg(windows)]
    pub(super) fn lock_new_eula(path: &Path, backup: &Path) -> Option<[fs::File; 2]> {
        use std::os::windows::fs::OpenOptionsExt;
        LOCK_EULA.with(|flag| flag.replace(false)).then(|| {
            // Simulate a scanner preventing both rollback and relocation of the original.
            [path, backup].map(|file| fs::OpenOptions::new().read(true).share_mode(1).open(file).unwrap())
        })
    }

    #[cfg(windows)]
    #[test]
    fn failed_eula_rollback_reports_the_retained_recovery_file() {
        for previous in [None, Some("# original\r\neula=false\r\n")] {
            let dir = fixture_directory();
            let mut value = definition();
            value.id = dir.file_name().unwrap().to_str().unwrap().into();
            let path = dir.join("eula.txt");
            if let Some(bytes) = previous {
                fs::write(&path, bytes).unwrap();
            }
            save_definition(&dir, &value).unwrap();
            use std::os::windows::fs::OpenOptionsExt;
            let config = fs::OpenOptions::new().read(true).share_mode(1).open(dir.join("server.json")).unwrap();
            value.eula_accepted = true;
            LOCK_EULA.with(|flag| flag.set(true));
            let error = expected(save_eula(&dir, &value).unwrap_err());
            drop(config);
            assert!(eula_file_accepted(&dir));
            assert_eq!(error.code, "server.eulaNotRestored");
            let recovery = Path::new(error.params["path"].as_str().unwrap());
            assert!(recovery.starts_with(&dir) && recovery.is_file());
            let published = fs::read(&path).unwrap();
            fs::write(&path, "user edit").unwrap();
            assert!(recover_eula(&dir).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"user edit");
            assert!(recovery.is_file());
            fs::write(&path, published).unwrap();
            recover_eula(&dir).unwrap();
            assert_eq!(fs::read_to_string(&path).ok().as_deref(), previous);
            assert!(!recovery.exists());
            cleanup(&dir);
        }
    }

    #[cfg(windows)]
    #[test]
    fn retained_original_cannot_undo_a_committed_eula_save() {
        let dir = fixture_directory();
        let mut value = definition();
        value.id = dir.file_name().unwrap().to_str().unwrap().into();
        save_definition(&dir, &value).unwrap();
        fs::write(dir.join("eula.txt"), "eula=false\n").unwrap();
        value.eula_accepted = true;
        LOCK_EULA.with(|flag| flag.set(true));
        save_eula(&dir, &value).unwrap();
        let backup = dir.join(".launcher-eula-true.original.staged");
        assert!(backup.exists(), "the scanner should have prevented cleanup");
        recover_eula(&dir).unwrap();
        require_eula(&load_definition(&dir).unwrap(), &dir).unwrap();
        value.eula_accepted = false;
        save_eula(&dir, &value).unwrap();
        assert!(!eula_file_accepted(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_eula_save_restores_the_previous_eula_file_or_its_absence() {
        let dir = fixture_directory();
        let mut value = definition();
        value.id = dir.file_name().unwrap().to_str().unwrap().into();
        value.eula_accepted = true;
        let json = dir.join("server.json");
        fs::create_dir(&json).unwrap();
        let path = dir.join("eula.txt");
        for text in [None, Some("# kept\r\neula=false\r\n")] {
            if let Some(text) = text {
                fs::write(&path, text).unwrap();
            }
            assert!(save_eula(&dir, &value).is_err());
            assert_eq!(fs::read_to_string(&path).ok().as_deref(), text);
            assert!(!eula_file_accepted(&dir));
            assert_eq!(crate::parts::file_count(&dir), 1 + usize::from(text.is_some()));
        }
        fs::remove_dir(json).unwrap();
        save_eula(&dir, &value).unwrap();
        assert!(eula_file_accepted(&dir));
        assert!(load_definition(&dir).unwrap().eula_accepted);
        cleanup(&dir);
    }

    #[test]
    fn missing_properties_use_server_defaults_and_keep_the_launcher_heap() {
        let saved = ServerSettings {
            port: 25580,
            max_players: 8,
            motd: "Saved earlier".into(),
            max_memory_mb: 4096,
            ..ServerSettings::default()
        };
        // The user removed server-port to go back to the standard port.
        let settings = settings_from_properties("max-players=12\n", &saved).unwrap();
        assert_eq!(settings.port, 25565);
        assert_eq!(settings.motd, ServerSettings::default().motd);
        assert_eq!(settings.max_players, 12);
        assert_eq!(settings.max_memory_mb, 4096, "the heap size is not a server property");
        assert_eq!(server_binding(&settings, settings.port).port(), 25565);
    }

    #[test]
    fn missing_difficulty_reads_as_the_vanilla_easy_default() {
        let saved = ServerSettings { difficulty: "easy".into(), ..ServerSettings::default() };
        // The user deleted the difficulty line; the server runs on easy.
        let settings = settings_from_properties("max-players=12\n", &saved).unwrap();
        assert_eq!(settings.difficulty, "easy");
        // A later save of another setting writes every managed key, so it must
        // not turn the missing line into a different difficulty.
        let rewritten = update_properties("max-players=12\n", &settings);
        assert!(rewritten.lines().any(|line| line == "difficulty=easy"), "{rewritten}");
        let hard = ServerSettings { difficulty: "hard".into(), ..ServerSettings::default() };
        assert_eq!(settings_from_properties("", &hard).unwrap().difficulty, "easy");
    }

    #[test]
    fn imported_args_port_is_the_launch_port_for_connections() {
        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
        let registry = ServerRegistry::default();
        let mut value = definition();
        let rel = "libraries/net/neoforged/neoforge/21.1.77/win_args.txt";
        value.source = ServerSource::Imported;
        value.args_file = Some(rel.into());
        let dir = server_directory(&state, &value.id).unwrap();
        fs::create_dir_all(dir.join(rel).parent().unwrap()).unwrap();
        save_definition(&dir, &value).unwrap();
        atomic_write(&dir, "server.properties", b"server-port=25565\n").unwrap();
        let shown = |registry: &ServerRegistry| {
            let info = server_info(&state, registry, value.clone()).unwrap();
            assert_eq!(info.settings.port, 25565, "the property stays as written");
            let json = serde_json::to_value(&info).unwrap();
            (json["launchPort"].as_u64(), json["portOverridden"].as_bool())
        };
        fs::write(dir.join(rel), "cpw.mods.bootstraplauncher.BootstrapLauncher\n--port 25574\n").unwrap();
        assert_eq!(shown(&registry), (Some(25574), Some(true)));
        fs::write(dir.join(rel), "cpw.mods.bootstraplauncher.BootstrapLauncher\n").unwrap();
        assert_eq!(shown(&registry), (Some(25565), Some(false)));
        // A running server reports the port it was started with.
        registry.fixture_alive(&value.id);
        {
            let mut processes = registry.processes.lock().unwrap();
            let entry = Arc::get_mut(processes.get_mut(&value.id).unwrap()).unwrap();
            entry.binding = SocketAddr::from(([0, 0, 0, 0], 25580));
        }
        assert_eq!(shown(&registry).0, Some(25580));
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_console_rotation_keeps_the_full_previous_log() {
        let dir = fixture_directory();
        let registry = Arc::new(ServerRegistry::default());
        let current = dir.join("launcher-console.jsonl");
        let previous = dir.join("launcher-console.previous.jsonl");
        for round in 0..300 {
            fs::File::create(&current).unwrap().set_len(LOG_LIMIT + 1).unwrap();
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let writers = ["stdout", "stderr"].map(|stream| {
                let (registry, barrier, dir) = (registry.clone(), barrier.clone(), dir.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    registry.log("fixture", &dir, stream, "fixture line", &None);
                })
            });
            for writer in writers {
                writer.join().unwrap();
            }
            assert!(fs::metadata(&previous).unwrap().len() > LOG_LIMIT, "round {round} lost the archive");
            assert_eq!(fs::read_to_string(&current).unwrap().lines().count(), 2, "round {round}");
        }
        cleanup(&dir);
    }

    #[test]
    fn saving_properties_cannot_exceed_the_read_limit() {
        let dir = fixture_directory();
        let mut value = definition();
        value.id = dir.file_name().unwrap().to_str().unwrap().into();
        save_definition(&dir, &value).unwrap();
        let json = fs::read(dir.join("server.json")).unwrap();
        let comment = "#".repeat(MAX_PROPERTIES_BYTES as usize);
        fs::write(dir.join("server.properties"), &comment).unwrap();
        value.settings.max_memory_mb = 4096;
        let error = crate::errors::AppError::from(save_settings(&dir, &value).unwrap_err());
        assert_eq!(error.code, "server.propertiesTooLarge");
        assert_eq!(fs::read(dir.join("server.json")).unwrap(), json);
        assert!(properties(&dir).unwrap() == comment);
        cleanup(&dir);
    }

    #[test]
    fn properties_bound_growing_reads_and_reject_non_files() {
        let mut growing = std::io::repeat(b'a').take(2 * MAX_PROPERTIES_BYTES);
        assert_eq!(read_property_text(&mut growing).unwrap_err(), "server.properties 过大");
        assert_eq!(growing.limit(), MAX_PROPERTIES_BYTES - 1);
        let dir = fixture_directory();
        let path = dir.join("server.properties");
        assert_eq!(properties(&dir).unwrap(), "");
        fs::create_dir(&path).unwrap();
        assert!(properties(&dir).is_err());
        fs::remove_dir(&path).unwrap();
        let file = fs::File::create(&path).unwrap();
        file.set_len(MAX_PROPERTIES_BYTES).unwrap();
        assert_eq!(properties(&dir).unwrap().len() as u64, MAX_PROPERTIES_BYTES);
        file.set_len(MAX_PROPERTIES_BYTES + 1).unwrap();
        assert_eq!(properties(&dir).unwrap_err(), "server.properties 过大");
        drop(file);
        cleanup(&dir);
    }

    #[test]
    fn properties_preserve_unknown_keys_and_roundtrip_unicode_without_duplicate_overrides() {
        let mut settings = ServerSettings::default();
        settings.port = 25570;
        settings.max_players = 32;
        settings.whitelist = true;
        settings.motd = " 你好，世界 🌍 ".into();
        let updated=update_properties("# Existing configuration\nserver-port=25565\nserver-port=1234\nspawn-protection=7\nenable-rcon=false\n",&settings);
        assert!(updated.contains("spawn-protection=7"));
        assert!(updated.contains("enable-rcon=false"));
        assert!(updated.contains("# Existing configuration"));
        assert_eq!(updated.matches("server-port=").count(), 1);
        let parsed = settings_from_properties(&updated, &ServerSettings::default()).unwrap();
        assert_eq!(parsed.port, 25570);
        assert_eq!(parsed.max_players, 32);
        assert!(parsed.whitelist);
        assert_eq!(parsed.motd, settings.motd);
        let old =
            settings_from_properties("difficulty=3\ngamemode=1\n", &ServerSettings::default())
                .unwrap();
        assert_eq!(old.difficulty, "hard");
        assert_eq!(old.gamemode, "creative");
    }
    #[test]
    fn properties_commands_and_log_output_enforce_boundaries() {
        let mut settings = ServerSettings::default();
        settings.port = 0;
        assert!(validate_settings(&settings).is_err());
        settings.port = 25565;
        settings.motd = "hello\nserver-port=1".into();
        assert!(validate_settings(&settings).is_err());
        for command in ["stop\nsay injected", "stop\r", "\0stop", ""] {
            assert!(validate_console_command(command).is_err());
        }
        assert_eq!(
            validate_console_command(" /whitelist add Aurora ").unwrap(),
            "whitelist add Aurora"
        );
        let safe=redact_console("Authorization: Bearer private-bearer-token accessToken=private-access password=private-password");
        for secret in ["private-bearer-token", "private-access", "private-password"] {
            assert!(!safe.contains(secret));
        }
    }
    #[test]
    fn console_masks_login_passwords_in_memory_and_on_disk() {
        let dir = fixture_directory();
        let registry = ServerRegistry::default();
        for command in [
            "login", "L", "register", "reg", "changePassword", "changepw",
            "authme register Aurora", "AuthMe PASSWORD Aurora", "authme changepassword Aurora",
        ] {
            let submitted = format!("{command} fixture-first fixture-second");
            let validated = validate_console_command(&format!("/{submitted}")).unwrap();
            assert!(validated == submitted);
            registry.log("server", &dir, "command", &format!("> {validated}"), &None);
            let message = registry.logs.lock().unwrap()["server"].back().unwrap().message.clone();
            assert!(message == format!("> {command} [已隐藏]"), "{command}");
            assert!(redact_console(&message) == message);
        }
        let saved = fs::read_to_string(dir.join("launcher-console.jsonl")).unwrap();
        cleanup(&dir);
        assert!(!saved.contains("fixture-"));
        assert_eq!(redact_console("> whitelist add Aurora"), "> whitelist add Aurora");
        assert_eq!(redact_console("> say login complete"), "> say login complete");
    }
    #[test]
    fn console_redacts_entire_authorization_values_for_any_scheme() {
        for header in ["Authorization", "pRoXy-AuThOriZation"] {
            for value in [
                "Basic fixture==", "Bearer fixture", "Negotiate fixture==",
                "Digest username=\"Aurora\", realm=\"local\", response=\"fixture\"",
                "Custom fixture extra",
            ] {
                let line = format!("INFO {header}: {value}");
                assert_eq!(redact_console(&line), format!("INFO {header}: [已隐藏]"));
            }
        }
    }
    #[test]
    fn server_definition_cannot_point_at_another_server_directory() {
        let dir = fixture_directory();
        let value = definition();
        save_definition(&dir, &value).unwrap();
        assert!(load_definition(&dir).unwrap_err().contains("标识"));
        cleanup(&dir);
    }
    #[test]
    fn lumen_server_preparation_cannot_spawn_after_cancellation_or_permission_change() {
        use crate::downloads::{AdmissionCheck, DownloadControl, TurnReservations, RESERVATION_OWNER};
        run(async {
            for cancel in [true, false] {
                let control = DownloadControl::default();
                let turn = Arc::new(TurnReservations::default());
                let allowed = Arc::new(AtomicBool::new(true));
                let owner = turn.clone();
                let permission = allowed.clone();
                let check: AdmissionCheck = Arc::new(move || permission.load(Ordering::Acquire));
                let track = move |control: &DownloadControl, id: &str| owner.track(control, id, None);
                RESERVATION_OWNER.scope((check, None, Box::new(track)), async {
                    let task = control.begin_with_display("server-start", "1.21.4", "fixture", "server").unwrap();
                    assert!(control.checkpoint().await.is_ok());
                    if cancel {
                        turn.cancel();
                    } else {
                        allowed.store(false, Ordering::Release);
                    }
                    let checkpoint = control.checkpoint().await;
                    let mut spawned = false;
                    let result = finish_server_start(&control, &task, Ok(Command::new("fixture")), |_| {
                        spawned = true;
                        Err("unexpected spawn".into())
                    }).await;
                    assert!(!spawned);
                    assert_eq!(checkpoint.is_err(), cancel);
                    assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
                    assert!(control.is_idle());
                    assert_eq!(control.list()[0].status, "cancelled");
                }).await;
            }
        });
    }

    #[test]
    fn server_start_rechecks_lumen_after_claiming_the_process_boundary() {
        use crate::downloads::{AdmissionCheck, DownloadControl, TurnReservations, RESERVATION_OWNER};
        run(async {
            let control = DownloadControl::default();
            let turn = TurnReservations::default();
            let allowed = Arc::new(AtomicBool::new(true));
            let permission = allowed.clone();
            let check: AdmissionCheck = Arc::new(move || permission.load(Ordering::Acquire));
            let track = move |control: &DownloadControl, id: &str| turn.track(control, id, None);
            RESERVATION_OWNER.scope((check, None, Box::new(track)), async {
                let task = control.begin_with_display("server-start", "1.21.4", "fixture", "server").unwrap();
                let dir = fixture_directory();
                let registry = Arc::new(ServerRegistry::default());
                let command = Command::new(dir.join("no-executable"));
                let result = finish_server_start(&control, &task, Ok(command), |command| {
                    allowed.store(false, Ordering::Release);
                    registry.spawn_owned(
                        "fixture".into(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25565),
                        command, None, || control.check_spawn(&task),
                    )
                }).await;
                cleanup(&dir);
                assert_eq!(result.err().as_deref(), Some(crate::downloads::CANCELLED));
                assert_eq!(control.list()[0].status, "cancelled");
                assert!(!registry.any_running());
            }).await;
        });
    }

    #[test]
    fn server_start_honors_pause_cancel_and_reports_real_spawn_errors() {
        run(async {
            let control = crate::downloads::DownloadControl::default();
            let begin = || control.begin("server-start", "1.21.4", "fixture").unwrap();
            let job = |id: &str| control.list().into_iter().find(|job| job.id == id).unwrap();
            let task = begin();
            control.set_paused(&task, true);
            let pending = finish_server_start(&control, &task, Ok(Command::new("fixture")), |_| {
                panic!("cancelled task reached spawn")
            });
            tokio::pin!(pending);
            assert!(tokio::time::timeout(Duration::from_millis(50), &mut pending).await.is_err());
            assert_eq!(job(&task).status, "paused");
            control.cancel(&task);
            assert_eq!(pending.await.err().unwrap(), crate::downloads::CANCELLED);
            assert_eq!(job(&task).status, "cancelled");

            let task = begin();
            let result = finish_server_start(&control, &task, Ok(Command::new("fixture")), |_| {
                assert_eq!(job(&task).status, "running");
                Err("spawn failed".into())
            }).await;
            assert_eq!(result.err().as_deref(), Some("spawn failed"));
            assert_eq!(job(&task).status, "failed");
            assert_eq!(job(&task).error.as_deref(), Some("spawn failed"));

            let task = begin();
            let result = finish_server_start(&control, &task, Err("preparation failed".into()), |_| {
                panic!("failed preparation reached spawn")
            }).await;
            assert!(result.is_err());
            assert_eq!(job(&task).status, "failed");
        });
    }

    #[test]
    fn stopping_unknown_processes_is_rejected() {
        run(async {
            let registry = ServerRegistry::default();
            assert!(registry
                .stop("arbitrary-process", true, &None, None)
                .await
                .is_err());
            assert!(registry
                .write_command("arbitrary-process", "stop", None)
                .await
                .is_err());
        });
    }

    #[cfg(windows)]
    #[derive(Clone, Copy, PartialEq)]
    enum PreviousRecord {
        Matching,
        Stale,
        Copied,
        Legacy,
    }

    #[cfg(windows)]
    async fn previous_server_fixture(force: bool, kind: PreviousRecord) {
        use tokio::io::AsyncBufReadExt;
        use PreviousRecord::*;

        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.join("données"), Default::default(), crate::storage::test_client());
        let registry = ServerRegistry::default();
        let definition = definition();
        let id = &definition.id;
        let dir = server_directory(&state, id).unwrap();
        fs::create_dir_all(&dir).unwrap();
        save_definition(&dir, &definition).unwrap();
        let original = if kind == Copied { root.join("original/servers").join(id) } else { dir.clone() };
        fs::create_dir_all(&original).unwrap();
        let records = server_records(&state).unwrap();
        fs::create_dir_all(&records).unwrap();
        let path = records.join(format!("{id}.json"));
        let script = r#"
            $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
            $listener.Start()
            $worker = Start-Process powershell.exe -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 180' -WindowStyle Hidden -PassThru
            [Console]::WriteLine("$($listener.LocalEndpoint.Port) $($worker.Id) $($worker.StartTime.ToFileTimeUtc())")
            [void][Console]::ReadLine()
            $worker.Kill()
            $worker.WaitForExit()
        "#;
        let mut child = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .current_dir(&original)
            .creation_flags(0x08000000)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped())
            .kill_on_drop(true).spawn().unwrap();
        let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
        let mut ready = String::new();
        tokio::time::timeout(FIXTURE_TIMEOUT, stdout.read_line(&mut ready)).await.unwrap().unwrap();
        let mut values = ready.split_whitespace();
        let port = values.next().unwrap().parse().unwrap();
        let worker = Identity {
            pid: values.next().unwrap().parse().unwrap(),
            created: values.next().unwrap().parse().unwrap(),
        };
        let worker = process::open_alive(worker).unwrap();
        let pid = child.id().unwrap();
        let mut record = serde_json::json!({
            "serverId": id, "pid": pid, "created": child_created(&child).unwrap() + u64::from(kind == Stale),
            "bindAddress": "127.0.0.1", "port": port,
        });
        if kind != Legacy {
            record["directory"] = original.canonicalize().unwrap().to_string_lossy().to_uppercase().into();
        }
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        let binding = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port);
        let info = server_info(&state, &registry, definition.clone()).unwrap();
        let in_use = registry.binding_in_use(&state, binding).unwrap();
        let result = stop_managed_server_for_state(None, &state, &registry, id, force, None).await;
        let stopped = child.try_wait().unwrap().is_some();
        let worker_stopped = process::wait_held(&worker, Duration::from_millis(250));
        if !stopped {
            drop(child.stdin.take());
            tokio::time::timeout(FIXTURE_TIMEOUT, child.wait()).await.unwrap().unwrap();
        }
        assert!(registry.try_hold().is_some());
        assert_eq!(stopped, force && kind == Matching);
        assert_eq!(worker_stopped, force && kind == Matching);
        assert_eq!(info.pid, matches!(kind, Matching | Legacy).then_some(pid));
        assert_eq!(in_use, matches!(kind, Matching | Legacy));
        if kind == Copied {
            assert!(result.is_err());
            assert_eq!(info.status, "stopped");
        } else if kind == Legacy {
            assert_eq!(result.unwrap_err(), PROCESS_UNVERIFIED);
            assert!(path.exists());
        } else if kind == Stale {
            assert!(!path.exists());
            assert_eq!(expected(result.unwrap_err()).code, "server.processUnavailable");
        } else if !force {
            assert!(path.exists());
            assert_eq!(expected(result.unwrap_err()).code, "server.forceStopOnly");
        } else {
            result.unwrap();
            assert!(!path.exists());
            assert!(!registry.binding_in_use(&state, binding).unwrap());
            assert!(std::net::TcpListener::bind(binding).is_ok());
            assert!(check_previous_server(&state, id).is_ok());
            assert!(registry.require_stopped(id).is_ok());
            let info = server_info(&state, &registry, definition).unwrap();
            assert!(info.pid.is_none());
            assert_eq!(info.status, "stopped");
        }
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn previous_server_force_stop_ends_tree_and_releases_port_lock_and_record() {
        run(previous_server_fixture(true, PreviousRecord::Matching));
    }

    #[cfg(windows)]
    #[test]
    fn a_copied_server_record_is_hidden_and_cannot_stop_the_original() {
        run(previous_server_fixture(true, PreviousRecord::Copied));
    }

    #[cfg(windows)]
    #[test]
    fn a_legacy_server_record_is_visible_but_cannot_authorize_force_stop() {
        run(previous_server_fixture(true, PreviousRecord::Legacy));
    }

    #[cfg(windows)]
    #[test]
    fn previous_server_mismatched_creation_time_clears_record_without_stopping_anything() {
        run(previous_server_fixture(true, PreviousRecord::Stale));
    }

    #[cfg(windows)]
    #[test]
    fn previous_server_graceful_stop_requires_force_and_preserves_record() {
        run(previous_server_fixture(false, PreviousRecord::Matching));
    }

    #[cfg(windows)]
    #[test]
    fn surviving_server_blocks_update_and_reset_without_becoming_an_owned_child() {
        let root = fixture_directory();
        let state = Arc::new(LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client()));
        let id = definition().id;
        let dir = server_directory(&state, &id).unwrap();
        let records = server_records(&state).unwrap();
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&records).unwrap();
        let identity = process::current().unwrap();
        let mut record = ServerRecord {
            server_id: id.clone(), directory: Some(dir.canonicalize().unwrap()),
            pid: identity.pid, created: identity.created, bind_address: "127.0.0.1".parse().unwrap(), port: 25570,
        };
        let path = records.join(format!("{id}.json"));
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        let registry = ServerRegistry::default();
        let updates = crate::updates::UpdateService::default();
        let busy = || crate::updates::activity(&state, &updates, &registry).unwrap().servers;
        assert!(!registry.any_running());
        assert!(busy());
        let auth = crate::auth::AuthService::new(state.data_dir.clone(), &state.snapshot().unwrap().config);
        let mcp = crate::assistant::McpService::default();
        let reset = run(crate::commands::reset_launcher_state_inner(&state, &auth, &registry, &mcp, &updates));
        assert_eq!(reset.err().as_deref(), Some(crate::errors::RESET_SERVER_RUNNING));
        record.created += 1;
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(!busy());
        fs::remove_dir(dir).unwrap();
        assert!(!busy(), "a stale process stays stale when its folder disappears");
        record.created = identity.created;
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(busy(), "a live process with an unverifiable folder must block installation");
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn server_records_refuse_only_verified_processes_and_discard_stale_data() {
        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
        let definition = definition();
        let id = &definition.id;
        let records = server_records(&state).unwrap();
        fs::create_dir_all(&records).unwrap();
        let path = records.join(format!("{id}.json"));
        let identity = process::current().unwrap();
        let mut record = ServerRecord {
            server_id: id.clone(), directory: None, pid: identity.pid, created: identity.created,
            bind_address: "127.0.0.1".parse().unwrap(), port: 25570,
        };
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        assert!(check_previous_server(&state, &id.to_ascii_uppercase()).is_err());
        let error = expected(check_previous_server(&state, id).unwrap_err());
        assert_eq!(error.code, "server.stillRunning");
        assert_eq!(error.params["pid"], identity.pid);
        let registry = ServerRegistry::default();
        let info = server_info(&state, &registry, definition.clone()).unwrap();
        assert_eq!(info.pid, Some(identity.pid));
        assert_eq!(info.status, "error");
        assert!(info.error.unwrap().contains(&identity.pid.to_string()));
        assert!(!registry.any_running());
        assert!(registry.binding_in_use(&state, "0.0.0.0:25570".parse().unwrap()).unwrap());
        assert!(!registry.binding_in_use(&state, "127.0.0.2:25570".parse().unwrap()).unwrap());
        record.created += 1;
        for bytes in [serde_json::to_vec(&record).unwrap(), b"{".to_vec(), vec![0; 4097]] {
            fs::write(&path, bytes).unwrap();
            check_previous_server(&state, id).unwrap();
            assert!(!path.exists());
        }
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn exit_stops_servers_once_and_forces_only_the_one_that_does_not_exit() {
        run(async {
            let registry = Arc::new(ServerRegistry::default());
            let dir = fixture_directory();
            let mut ids = Vec::new();
            for action in ["exit 0", "Start-Sleep -Seconds 60"] {
                let id = uuid::Uuid::new_v4().to_string();
                let mut command = Command::new("powershell.exe");
                command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
                    &format!("[Console]::WriteLine('READY'); if ([Console]::ReadLine() -eq 'stop') {{ [Console]::WriteLine('SAVED'); {action} }}")]);
                registry.spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25570), command, None, || Ok(())).unwrap();
                let record: ServerRecord = serde_json::from_slice(&fs::read(dir.join(format!("{id}.json"))).unwrap()).unwrap();
                assert_eq!(record.pid, registry.process(&id).unwrap().unwrap().pid);
                assert_eq!(record.port, 25570);
                assert_eq!(record.directory, Some(dir.canonicalize().unwrap()));
                ids.push(id);
            }
            let logged = |id: &str, text: &str| registry.logs.lock().unwrap()
                .get(id).is_some_and(|rows| rows.iter().any(|row| row.message.contains(text)));
            wait_for(|| ids.iter().all(|id| logged(id, "READY"))).await;
            let mut prevented = 0;
            assert!(registry.request_exit(|| prevented += 1));
            assert!(!registry.request_exit(|| prevented += 1));
            assert_eq!(prevented, 2);
            let started = std::time::Instant::now();
            registry.shutdown(Duration::from_secs(2)).await;
            assert!(started.elapsed() < Duration::from_secs(3));
            assert!(!registry.any_running());
            assert!(!registry.request_exit(|| panic!("final exit must proceed")));
            wait_for(|| ids.iter().all(|id| logged(id, "服务端已退出"))).await;
            for id in &ids {
                assert!(logged(id, "SAVED"));
                assert!(!dir.join(format!("{id}.json")).exists());
            }
            let code = |id: &str| *registry.process(id).unwrap().unwrap().exit_code.lock().unwrap();
            assert_eq!(code(&ids[0]), Some(0));
            assert_ne!(code(&ids[1]), Some(0));
            cleanup(&dir);
        });
    }

    #[test]
    fn replaced_session_output_is_dropped_without_marking_a_replacement_ready() {
        run(async {
            let dir = fixture_directory();
            let registry = ServerRegistry::default();
            let id = "fixture";
            registry.fixture_alive(id);
            let previous = registry.process(id).unwrap().unwrap();
            previous.alive.store(false, Ordering::SeqCst);
            registry.fixture_alive(id);
            let current = registry.process(id).unwrap().unwrap();
            *current.status.lock().unwrap() = "starting".into();
            let line = "Done (fixture)! For help";
            registry.pump(line.as_bytes(), previous, id.into(), dir.clone(), "stderr", None).await;
            assert!(
                !registry.logs.lock().unwrap().get(id).is_some_and(|rows| rows.iter().any(|row| row.message == line)),
                "output from an old session reached the replacement session"
            );
            let saved = fs::read_to_string(dir.join("launcher-console.jsonl")).unwrap_or_default();
            assert!(!saved.contains(line), "old output reached the new console file");
            assert_eq!(*current.status.lock().unwrap(), "starting");
            registry.pump(line.as_bytes(), current.clone(), id.into(), dir.clone(), "stdout", None).await;
            assert_eq!(*current.status.lock().unwrap(), "running");
            assert_eq!(registry.logs.lock().unwrap()[id].back().unwrap().message, line);
            cleanup(&dir);
        });
    }

    #[test]
    fn redacted_console_lines_keep_truncation_on_both_log_read_paths() {
        let root = fixture_directory();
        let state = LauncherState::test_fixture(root.clone(), Default::default(), crate::storage::test_client());
        let value = definition();
        let id = &value.id;
        let dir = server_directory(&state, id).unwrap();
        fs::create_dir_all(&dir).unwrap();
        save_definition(&dir, &value).unwrap();
        let registry = ServerRegistry::default();
        registry.fixture_alive(id);
        let entry = registry.process(id).unwrap().unwrap();
        let line = format!("Authorization: Bearer {}", "private".repeat(3000));
        let input = format!("{line}\n{line}");
        run(registry.pump(input.as_bytes(), entry, id.clone(), dir, "stdout", None));
        for reader in [&registry, &ServerRegistry::default()] {
            let logs = read_managed_server_logs_for_state(&state, reader, id, None).unwrap();
            assert_eq!(logs.len(), 2);
            for log in logs {
                assert_eq!(log.message, format!("Authorization: [已隐藏]{LINE_TRUNCATED}"));
            }
        }
        drop(state);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn long_console_lines_keep_their_truncation_marker() {
        run(async {
            let dir = fixture_directory();
            let registry = ServerRegistry::default();
            let id = "fixture";
            registry.fixture_alive(id);
            let entry = registry.process(id).unwrap().unwrap();
            let long = "a".repeat(20 * 1024);
            // With a newline, and as a final line the server never ended.
            for input in [format!("{long}\n"), long.clone()] {
                registry.pump(input.as_bytes(), entry.clone(), id.into(), dir.clone(), "stdout", None).await;
                let message = registry.logs.lock().unwrap()[id].back().unwrap().message.clone();
                assert!(message.ends_with("…[日志行已截断]"), "{} chars, no marker", message.chars().count());
                assert!(message.chars().count() <= 8192);
                assert_eq!(redact_console(&message), message);
            }
            let short = format!("{}\n", "b".repeat(100));
            registry.pump(short.as_bytes(), entry, id.into(), dir.clone(), "stdout", None).await;
            assert_eq!(registry.logs.lock().unwrap()[id].back().unwrap().message, "b".repeat(100));
            cleanup(&dir);
        });
    }

    #[cfg(windows)]
    #[test]
    fn previous_session_blocks_update_and_eula_without_rewriting_files() {
        run(async {
            let root = fixture_directory();
            let state = LauncherState::test_fixture(root.join("data"), Default::default(), crate::storage::test_client());
            let registry = ServerRegistry::default();
            let value = definition();
            let id = value.id.clone();
            let dir = server_directory(&state, &id).unwrap();
            fs::create_dir_all(&dir).unwrap();
            save_definition(&dir, &value).unwrap();
            atomic_write(&dir, "server.properties", update_properties("", &value.settings).as_bytes()).unwrap();
            atomic_write(&dir, "eula.txt", b"eula=false\n").unwrap();
            let records = server_records(&state).unwrap();
            fs::create_dir_all(&records).unwrap();
            let identity = process::current().unwrap();
            let record = ServerRecord {
                server_id: id.clone(),
                directory: Some(dir.canonicalize().unwrap()),
                pid: identity.pid,
                created: identity.created,
                bind_address: "127.0.0.1".parse().unwrap(),
                port: 25565,
            };
            fs::write(records.join(format!("{id}.json")), serde_json::to_vec(&record).unwrap()).unwrap();
            let properties_before = fs::read(dir.join("server.properties")).unwrap();
            let definition_before = fs::read(dir.join("server.json")).unwrap();
            let eula_before = fs::read(dir.join("eula.txt")).unwrap();
            let mut changed = value.settings.clone();
            changed.port = 25570;
            changed.motd = "rewritten under a running server".into();
            let update_result = update_managed_server_inner(&state, &registry, id.clone(), changed).await;
            let eula_result = set_managed_server_eula_inner(&state, &registry, id.clone(), true).await;
            assert_eq!(
                fs::read(dir.join("server.properties")).unwrap(),
                properties_before,
                "update rewrote server.properties under a server from the previous session"
            );
            assert_eq!(
                fs::read(dir.join("server.json")).unwrap(),
                definition_before,
                "update changed server.json under a server from the previous session"
            );
            assert_eq!(
                fs::read(dir.join("eula.txt")).unwrap(),
                eula_before,
                "eula acceptance was rewritten under a server from the previous session"
            );
            let expected_error = format!("{SERVER_STILL_RUNNING}{}", identity.pid);
            assert_eq!(update_result.err().expect("update must refuse"), expected_error);
            assert_eq!(eula_result.err().expect("eula change must refuse"), expected_error);
            assert_eq!(expected(expected_error).code, "server.stillRunning");
            drop(state);
            fs::remove_dir_all(root).unwrap();
        });
    }

    #[cfg(windows)]
    #[test]
    fn unverifiable_previous_server_blocks_update_and_eula_fail_closed() {
        run(async {
            let root = fixture_directory();
            let state = LauncherState::test_fixture(root.join("data"), Default::default(), crate::storage::test_client());
            let registry = ServerRegistry::default();
            let value = definition();
            let id = value.id.clone();
            let records = server_records(&state).unwrap();
            fs::create_dir_all(&records).unwrap();
            let identity = process::current().unwrap();
            let record = ServerRecord {
                server_id: id.clone(),
                directory: Some(root.join("missing-server-directory")),
                pid: identity.pid,
                created: identity.created,
                bind_address: "127.0.0.1".parse().unwrap(),
                port: 25565,
            };
            fs::write(records.join(format!("{id}.json")), serde_json::to_vec(&record).unwrap()).unwrap();
            let start_error = check_previous_server(&state, &id).unwrap_err();
            assert_eq!(start_error, PROCESS_UNVERIFIED);
            let update_error = update_managed_server_inner(&state, &registry, id.clone(), ServerSettings::default())
                .await
                .err()
                .expect("update must fail closed");
            let eula_error = set_managed_server_eula_inner(&state, &registry, id.clone(), true)
                .await
                .err()
                .expect("eula change must fail closed");
            assert_eq!(update_error, start_error);
            assert_eq!(eula_error, start_error);
            drop(state);
            fs::remove_dir_all(root).unwrap();
        });
    }

    #[test]
    fn final_status_is_not_replaced_by_stopping() {
        run(async {
            let registry = ServerRegistry::default();
            for status in ["stopped", "error"] {
                let id = format!("fixture-{status}");
                let (kill, _requests) = mpsc::channel(1);
                let entry = Arc::new(OwnedServer {
                    pid: 1,
                    binding: server_binding(&ServerSettings::default(), 25565),
                    record: None,
                    alive: AtomicBool::new(true),
                    stdin: tokio::sync::Mutex::new(None),
                    kill,
                    status: Mutex::new(status.into()),
                    exit_code: Mutex::new(None),
                });
                registry.processes.lock().unwrap().insert(id.clone(), entry.clone());
                registry.stop(&id, true, &None, None).await.unwrap();
                assert_eq!(*entry.status.lock().unwrap(), status);
            }
        });
    }

    #[test]
    fn monitor_retries_transient_exit_query_errors_before_finishing() {
        run(async {
            let error = || std::io::Error::new(std::io::ErrorKind::Other, "fixture query error");
            let mut script = std::collections::VecDeque::from([
                ExitQuery::Error(error()),
                ExitQuery::Error(error()),
                ExitQuery::Running,
                ExitQuery::Exited(ChildExit { code: Some(0), success: true }),
            ]);
            let mut calls = 0u32;
            let (_tx, mut rx) = mpsc::channel(1);
            let outcome = wait_for_child_exit(
                &mut (),
                &mut rx,
                |_| {
                    calls += 1;
                    script.pop_front().unwrap_or(ExitQuery::Running)
                },
                |_| Ok(()),
                |_, _| {},
            )
            .await;
            assert!(matches!(outcome, ExitOutcome::Exited(exit) if exit == ChildExit { code: Some(0), success: true }));
            assert_eq!(calls, 4, "a transient query error must be retried, not treated as an exit");
        });
    }

    #[test]
    fn monitor_gives_up_after_repeated_exit_query_errors() {
        run(async {
            let error = || std::io::Error::new(std::io::ErrorKind::Other, "fixture query error");
            let mut script = std::collections::VecDeque::from(
                (0..EXIT_QUERY_RETRIES + 2).map(|_| ExitQuery::Error(error())).collect::<Vec<_>>(),
            );
            let mut calls = 0u32;
            let (_tx, mut rx) = mpsc::channel(1);
            let outcome = wait_for_child_exit(
                &mut (),
                &mut rx,
                |_| {
                    calls += 1;
                    script.pop_front().unwrap_or(ExitQuery::Running)
                },
                |_| Ok(()),
                |_, _| {},
            )
            .await;
            assert!(matches!(outcome, ExitOutcome::QueryFailed(_)));
            assert_eq!(calls, EXIT_QUERY_RETRIES, "only repeated query errors end monitoring");
        });
    }

    #[test]
    fn query_failed_exit_reports_error_and_keeps_the_process_record() {
        let dir = fixture_directory();
        let record = dir.join("server.json");
        fs::write(&record, b"{}").unwrap();
        let report = finish_monitored_exit(
            &ExitOutcome::QueryFailed(std::io::Error::other("fixture query failure")),
            Some(&record),
        );
        assert_eq!(report.status, "error");
        assert_eq!(report.exit_code, None);
        assert!(report.message.contains("fixture query failure"));
        assert!(record.exists(), "a failed exit query lost the process record");

        let exited = finish_monitored_exit(
            &ExitOutcome::Exited(ChildExit { code: Some(0), success: true }),
            Some(&record),
        );
        assert_eq!(exited.status, "stopped");
        assert_eq!(exited.exit_code, Some(0));
        assert!(!record.exists(), "a confirmed exit kept the process record");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn stop_signal_ends_a_child_through_wait_for_child_exit() {
        run(async {
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 60",
            ]);
            let mut child = command.spawn().unwrap();
            let (stop_tx, mut receiver) = mpsc::channel(1);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                let _ = stop_tx.send(()).await;
            });
            let outcome = tokio::time::timeout(
                Duration::from_secs(8),
                wait_for_child_exit(
                    &mut child,
                    &mut receiver,
                    query_child_exit,
                    |child| child.start_kill().map_err(|error| error.to_string()),
                    |_, _| {},
                ),
            )
            .await
            .expect("the stop signal did not end the child");
            assert!(
                matches!(outcome, ExitOutcome::Exited(_)),
                "the stopped child did not confirm its exit"
            );
        });
    }

    #[cfg(windows)]
    #[test]
    fn old_monitor_finishing_after_replacement_writes_nothing_to_new_session() {
        run(async {
            let dir = fixture_directory();
            let id = uuid::Uuid::new_v4().to_string();
            let registry = Arc::new(ServerRegistry::default());
            let (kill, _requests) = mpsc::channel(1);
            let old = Arc::new(OwnedServer {
                pid: 1,
                binding: server_binding(&ServerSettings::default(), 25565),
                record: None,
                alive: AtomicBool::new(true),
                stdin: tokio::sync::Mutex::new(None),
                kill,
                status: Mutex::new("running".into()),
                exit_code: Mutex::new(None),
            });
            registry.processes.lock().unwrap().insert(id.clone(), old.clone());
            let held_stdin = old.stdin.lock().await;
            let mut command = Command::new("powershell.exe");
            command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "exit 0"]);
            let child = command.spawn().unwrap();
            let (_kill, receiver) = mpsc::channel(1);
            let monitor = tokio::spawn({
                let registry = registry.clone();
                let old = old.clone();
                let id = id.clone();
                let dir = dir.clone();
                async move {
                    registry.monitor(child, receiver, old, id, dir, None).await;
                }
            });
            tokio::time::timeout(FIXTURE_TIMEOUT, async {
                while old.alive.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("the old monitor did not observe the child exit");
            let (kill, _requests) = mpsc::channel(1);
            let replacement = Arc::new(OwnedServer {
                pid: 2,
                binding: server_binding(&ServerSettings::default(), 25565),
                record: None,
                alive: AtomicBool::new(true),
                stdin: tokio::sync::Mutex::new(None),
                kill,
                status: Mutex::new("starting".into()),
                exit_code: Mutex::new(None),
            });
            registry.processes.lock().unwrap().insert(id.clone(), replacement.clone());
            drop(held_stdin);
            tokio::time::timeout(FIXTURE_TIMEOUT, monitor)
                .await
                .expect("the old monitor did not finish")
                .unwrap();
            let in_ring = registry.logs.lock().unwrap().get(&id).is_some_and(|rows| {
                rows.iter().any(|row| row.message.contains("服务端已退出"))
            });
            assert!(!in_ring, "the old monitor wrote its exit line into the replacement session ring");
            let saved = fs::read_to_string(dir.join("launcher-console.jsonl")).unwrap_or_default();
            assert!(
                !saved.contains("服务端已退出"),
                "the old monitor wrote its exit line into the replacement session console log"
            );
            assert_eq!(*replacement.status.lock().unwrap(), "starting");
            cleanup(&dir);
        });
    }

    struct FakeSpawnCleanup {
        kill: Option<std::io::Error>,
        queries: std::collections::VecDeque<std::io::Result<Option<()>>>,
    }

    impl SpawnCleanupTarget for FakeSpawnCleanup {
        fn start_kill(&mut self) -> std::io::Result<()> {
            match self.kill.take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
        fn try_wait(&mut self) -> std::io::Result<Option<()>> {
            self.queries.pop_front().unwrap_or(Ok(None))
        }
    }

    #[test]
    fn unconfirmed_failed_spawn_child_keeps_its_record() {
        let dir = fixture_directory();
        let record = dir.join("server.json");
        let timeout = Duration::from_millis(20);

        fs::write(&record, b"{}").unwrap();
        let mut kill_failed = FakeSpawnCleanup {
            kill: Some(std::io::Error::other("fixture kill failure")),
            queries: Default::default(),
        };
        let result = cleanup_spawned_child(&mut kill_failed, Some(&record), timeout);
        assert!(record.exists(), "a child whose kill failed lost its process record");
        assert!(
            result.is_err(),
            "a failed kill must report a cleanup failure"
        );

        fs::write(&record, b"{}").unwrap();
        let mut query_failed = FakeSpawnCleanup {
            kill: None,
            queries: std::collections::VecDeque::from([Err(std::io::Error::other("fixture query failure"))]),
        };
        let result = cleanup_spawned_child(&mut query_failed, Some(&record), timeout);
        assert!(record.exists(), "a child whose exit query failed lost its process record");
        assert!(
            result.is_err(),
            "a failed exit query must report a cleanup failure"
        );

        fs::write(&record, b"{}").unwrap();
        let mut never_exits = FakeSpawnCleanup { kill: None, queries: Default::default() };
        let result = cleanup_spawned_child(&mut never_exits, Some(&record), timeout);
        assert!(record.exists(), "a child that timed out on exit lost its process record");
        assert!(
            result.is_err(),
            "a timed out exit wait must report a cleanup failure"
        );

        let mut exited = FakeSpawnCleanup {
            kill: None,
            queries: std::collections::VecDeque::from([Ok(None), Ok(Some(()))]),
        };
        cleanup_spawned_child(&mut exited, Some(&record), timeout).unwrap();
        assert!(!record.exists(), "a confirmed exited child kept its process record");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn failed_spawn_after_process_creation_removes_its_record_and_stops_the_child() {
        let dir = fixture_directory();
        let records = dir.join("records");
        let registry = Arc::new(ServerRegistry::default());
        let poison = registry.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poison.processes.lock().unwrap();
            panic!("fixture process table lock poison");
        })
        .join();
        let id = uuid::Uuid::new_v4().to_string();
        let marker = format!("voxelight-spawn-cleanup-{}", uuid::Uuid::new_v4());
        let mut command = Command::new("powershell.exe");
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("Start-Sleep -Seconds 30; # {marker}"),
        ]);
        let result = registry.spawn_owned(
            id.clone(),
            dir.clone(),
            &records,
            server_binding(&ServerSettings::default(), 25565),
            command,
            None,
            || Ok(()),
        );
        assert_eq!(result.err().as_deref(), Some("服务端进程锁异常"));
        let record = records.join(format!("{id}.json"));
        assert!(!record.exists(), "a failed spawn left its process record behind");
        let query = format!(
            "@(Get-CimInstance Win32_Process -Filter \"Name='powershell.exe'\" | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -like '*{marker}*' }}).Count"
        );
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &query])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "0", "the failed spawn left its child running");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn server_command_errors_serialize_specific_codes() {
        // Infer the actual error type of each Tauri command without a running window.
        fn wire<A, T, E, F>(_: impl FnOnce(A) -> F, detail: &str) -> Value
        where
            F: std::future::Future<Output = Result<T, E>>,
            E: From<String> + Serialize,
        {
            serde_json::to_value(E::from(detail.to_owned())).unwrap()
        }
        let settings = wire(|(s, r, id, v)| update_managed_server(s, r, id, v, None), SETTINGS_NOT_RESTORED);
        let command = wire(|(a, s, r, id, c)| send_managed_server_command(a, s, r, id, c, None), CONSOLE_TIMEOUT);
        assert_eq!(settings["code"], "server.settingsNotRestored");
        assert_eq!(command["code"], "server.consoleTimeout");
    }

    #[test]
    fn blocked_console_times_out_and_force_stop_bypasses_stdin() {
        run(async {
            let registry = ServerRegistry::default();
            let id = "fixture";
            registry.fixture_alive(id);
            let mut entry = registry.processes.lock().unwrap().remove(id).unwrap();
            let (kill, mut requests) = mpsc::channel(1);
            Arc::get_mut(&mut entry).unwrap().kill = kill;
            registry.processes.lock().unwrap().insert(id.into(), entry.clone());
            let _locked = entry.stdin.lock().await;
            let result = tokio::time::timeout(Duration::from_secs(7), registry.stop(id, false, &None, None)).await;
            assert!(result.unwrap().unwrap_err().contains("超时"));
            tokio::time::timeout(Duration::from_secs(1), registry.stop(id, true, &None, None)).await.unwrap().unwrap();
            assert_eq!(requests.try_recv(), Ok(()));
        });
    }

    #[cfg(windows)]
    #[test]
    fn owned_fixture_process_supports_console_and_graceful_stop_without_accepting_eula() {
        run(async {
            let dir = fixture_directory();
            let registry = Arc::new(ServerRegistry::default());
            let id = uuid::Uuid::new_v4().to_string();
            let mut command = Command::new("powershell.exe");
            command.args(["-NoLogo","-NoProfile","-NonInteractive","-Command",r#"[Console]::WriteLine('Done (fixture)! For help'); while (($line = [Console]::ReadLine()) -ne $null) { if ($line -eq 'stop') { [Console]::WriteLine('SAVED_AND_STOPPED'); break }; [Console]::WriteLine('RECEIVED:' + $line) }"#]);
            registry
                .spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25565), command, None, || Ok(()))
                .unwrap();
            wait_for(|| {
                registry
                    .process(&id)
                    .unwrap()
                    .unwrap()
                    .status
                    .lock()
                    .unwrap()
                    .as_str()
                    == "running"
            })
            .await;
            registry.write_command(&id, "list", None).await.unwrap();
            wait_for(|| {
                registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                    logs.iter()
                        .any(|line| line.message.contains("RECEIVED:list"))
                })
            })
            .await;
            registry.stop(&id, false, &None, None).await.unwrap();
            wait_for(|| {
                !registry.running(&id)
                    && registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                        logs.iter()
                            .any(|line| line.message.contains("SAVED_AND_STOPPED"))
                            && logs
                                .iter()
                                .any(|line| line.message.contains("服务端已退出"))
                    })
            })
            .await;
            assert!(!dir.join("eula.txt").exists());
            assert_eq!(
                *registry
                    .process(&id)
                    .unwrap()
                    .unwrap()
                    .exit_code
                    .lock()
                    .unwrap(),
                Some(0)
            );
            cleanup(&dir);
        });
    }
    #[cfg(windows)]
    #[test]
    fn forced_stop_targets_only_the_fixture_child_owned_by_this_registry() {
        run(async {
            let dir = fixture_directory();
            let registry = Arc::new(ServerRegistry::default());
            let id = uuid::Uuid::new_v4().to_string();
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::WriteLine('FIXTURE_READY'); Start-Sleep -Seconds 60",
            ]);
            registry
                .spawn_owned(id.clone(), dir.clone(), &dir, server_binding(&ServerSettings::default(), 25565), command, None, || Ok(()))
                .unwrap();
            wait_for(|| {
                registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                    logs.iter()
                        .any(|line| line.message.contains("FIXTURE_READY"))
                })
            })
            .await;
            registry.stop(&id, true, &None, None).await.unwrap();
            wait_for(|| {
                !registry.running(&id)
                    && registry.logs.lock().unwrap().get(&id).is_some_and(|logs| {
                        logs.iter()
                            .any(|line| line.message.contains("服务端已退出"))
                    })
            })
            .await;
            assert!(!dir.join("eula.txt").exists());
            assert!(registry.stop("not-owned", true, &None, None).await.is_err());
            cleanup(&dir);
        });
    }
}
