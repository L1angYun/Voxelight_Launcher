use crate::path_grants::{PathGrants, PathUse};
use crate::{
    errors::{expected, AppResult},
    game_process::{StopHandle, StopResult, StopStatus},
    models::{Config, Instance, LogEvent},
    storage::{safe_join, LauncherState},
};
use serde::Serialize;
use std::{
    collections::HashMap,
    io::{self, Write},
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, RwLock},
    time::{Instant, SystemTime},
};
use tauri::{AppHandle, Emitter, State};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct PatchedLwjgl {
    pub version: String,
    pub sha256: String,
}

impl PatchedLwjgl {
    pub(crate) fn disclosure(&self) -> String {
        format!(
            "Using Voxelight patched lwjgl.dll (LWJGL {}, SHA-256 {}). Source: {}",
            self.version, self.sha256, crate::patched_lwjgl::source_url(),
        )
    }

    // The saved hash belongs to that launch, even after an update changes the
    // bundle. Ignore malformed metadata without discarding a whole game record.
    pub(crate) fn deserialize_optional<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Self>, D::Error> {
        let value = serde::Deserialize::deserialize(deserializer)?;
        Ok(serde_json::from_value::<Self>(value).ok().filter(|build| {
            build.version.split('.').count() == 3
                && build.version.split('.').all(|s| !s.is_empty() && s.len() <= 3 && s.bytes().all(|c| c.is_ascii_digit()))
                && build.sha256.len() == 64
                && build.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        }))
    }
}

#[derive(Clone, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunningGame {
    pub game_id: String,
    pub pid: u32,
    pub version_id: String,
    pub instance_id: Option<String>,
    pub game_directory: String,
    pub started_at: String,
    #[serde(default, deserialize_with = "PatchedLwjgl::deserialize_optional", skip_serializing_if = "Option::is_none")]
    pub patched_lwjgl: Option<PatchedLwjgl>,
    /// The configured root whose libraries/ and versions/ the game reads.
    /// Internal only: installs into that root must wait for the game to exit.
    #[serde(skip)]
    pub library_root: String,
}
struct TrackedGame {
    info: RunningGame,
    clock: Instant,
    exited_at: Option<Instant>,
    owner: Option<Arc<StopHandle>>,
}

impl TrackedGame {
    fn elapsed_seconds_at(&self, at: Instant) -> u64 {
        self.exited_at.map_or(at, |exit| exit.min(at)).saturating_duration_since(self.clock).as_secs()
    }
}

#[derive(Default)]
pub struct GameRegistry {
    publish: Mutex<()>,
    games: Mutex<HashMap<String, TrackedGame>>,
    /// A watcher still owns its record after publishing the exit, until the
    /// final play time is credited and the record is removed or left for retry.
    #[cfg(windows)]
    watched_records: Mutex<std::collections::HashSet<String>>,
    /// A record from an earlier session is not settled yet (a scanner held it,
    /// or its process could not be checked). Its game may still be running in
    /// any folder, so every running-game check refuses until a retry settles it.
    unsettled: std::sync::atomic::AtomicBool,
}

pub(crate) fn restrict_java_environment(command: &mut tokio::process::Command) {
    for (name, value) in std::env::vars_os() {
        if private_java_variable(&name.to_string_lossy(), &value.to_string_lossy()) {
            command.env_remove(name);
        }
    }
}

fn private_java_variable(name: &str, value: &str) -> bool {
    let name = name.to_ascii_uppercase();
    if name.starts_with("VOXELIGHT_")
        || [
            "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PASSPHRASE", "API_KEY", "APIKEY",
            "ACCESS_KEY", "PRIVATE_KEY", "CREDENTIAL", "AUTH",
        ]
        .iter()
        .any(|part| name.contains(part))
        || [
            "AWS_", "AZURE_", "GH_", "GITHUB_", "GITLAB_", "DOCKER_", "OPENAI_", "ANTHROPIC_",
            "DEEPSEEK_",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || matches!(
            name.as_str(),
            "GOOGLE_APPLICATION_CREDENTIALS"
                | "NPM_TOKEN"
                | "CARGO_REGISTRY_TOKEN"
                | "SSH_AUTH_SOCK"
        )
        || url_has_credentials(value)
    {
        return true;
    }
    if name != "PROXY" && !name.ends_with("_PROXY") {
        return false;
    }
    // Proxy environment values may omit the URL scheme.
    let authority = value.split_once("://").map_or(value, |(_, rest)| rest).trim_start_matches("//");
    authority.split(['/', '?', '#']).next().is_some_and(|host| host.contains('@'))
}

fn url_has_credentials(value: &str) -> bool {
    let value = value.trim();
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    if scheme.is_empty()
        || !scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'))
    {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority
        .rsplit_once('@')
        .is_some_and(|(userinfo, host)| !userinfo.is_empty() && !host.is_empty())
}

/// Normalize a validated game root even if the final version/instance directory
/// has not been created. Canonicalize the nearest existing ordinary ancestor.
pub(crate) fn canonical_game_directory(path: &Path) -> Result<PathBuf, String> {
    let checked = crate::instances::checked_absolute(path)?;
    canonical_existing_ancestor(&checked)
}

/// Only the configured root may follow junctions/symlinks. Descendants selected
/// by IDs or archive paths still go through checked_absolute / safe_join.
pub(crate) fn configured_game_root(path: &Path) -> Result<PathBuf, String> {
    crate::instances::validate_absolute_syntax(path)?;
    crate::storage::to_process_path(path)?;
    crate::instances::checked_absolute(&crate::storage::to_process_path(&canonical_existing_ancestor(path)?)?)
}

/// Inputs are absolute and expressed using the same prefix syntax. On Windows
/// the filesystem's canonical spelling takes precedence; fold ordinary ASCII
/// path case when comparing alternate persisted spellings.
pub(crate) fn directory_tail<'a>(child: &'a Path, parent: &Path) -> Option<&'a Path> {
    let mut child = child.components();
    for parent in parent.components() {
        let part = child.next()?;
        #[cfg(windows)]
        let equal = part.as_os_str().eq_ignore_ascii_case(parent.as_os_str());
        #[cfg(not(windows))]
        let equal = part == parent;
        if !equal { return None; }
    }
    Some(child.as_path())
}

pub(crate) fn canonical_existing_ancestor(path: &Path) -> Result<PathBuf, String> {
    let mut current = path;
    let mut missing = Vec::new();
    loop {
        match std::fs::metadata(current) {
            Ok(metadata) if metadata.is_dir() => {
                let mut identity = current.canonicalize().map_err(|e| format!("无法解析游戏目录：{e}"))?;
                for name in missing.into_iter().rev() {
                    identity.push(name);
                }
                return Ok(identity);
            }
            Ok(_) => return Err("游戏目录不是目录".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // A dangling link is not a missing directory that we may create.
                if std::fs::symlink_metadata(current).is_ok() {
                    return Err(format!("无法解析游戏目录：{error}"));
                }
                // Nothing above is left: the drive or the share itself is away.
                let (Some(name), Some(parent)) = (current.file_name(), current.parent()) else {
                    return Err(format!(
                        "{}{}", crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX, crate::errors::GAME_FOLDER_DRIVE_MISSING
                    ));
                };
                missing.push(name);
                current = parent;
            }
            Err(error) => return Err(format!("无法访问游戏目录：{error}")),
        }
    }
}

pub(crate) fn same_canonical_directory(path: &Path, active: &Path) -> bool {
    // RunningGame stores an ordinary path for display. Convert it back to
    // the identity form when comparing a process with an operation target.
    let active = active.canonicalize().unwrap_or_else(|_| active.to_path_buf());
    #[cfg(windows)]
    { path.to_string_lossy().eq_ignore_ascii_case(&active.to_string_lossy()) }
    #[cfg(not(windows))]
    { path == active }
}

impl GameRegistry {
    pub(crate) fn mark_exited(&self, game_id: &str, at: Instant) {
        if let Some(game) = self.games.lock().unwrap_or_else(|e| e.into_inner()).get_mut(game_id) {
            game.exited_at.get_or_insert(at);
        }
    }

    fn stop_handle(&self, game_id: &str) -> Result<Arc<StopHandle>, String> {
        self.games
            .lock()
            .map_err(|_| "游戏进程锁异常，为保护实例文件，已拒绝此操作")?
            .get(game_id)
            .and_then(|game| game.owner.clone())
            .ok_or_else(|| "只能结束由本启动器启动、且仍在运行的游戏进程".into())
    }

    fn require_settled(&self) -> Result<(), String> {
        if self.unsettled.load(std::sync::atomic::Ordering::Acquire) {
            return Err(crate::errors::GAME_RECOVERY_PENDING.into());
        }
        Ok(())
    }

    pub(crate) fn snapshot(&self) -> Result<Vec<RunningGame>, String> {
        self.require_settled()?;
        self.games
            .lock()
            .map(|games| games.values().map(|game| game.info.clone()).collect())
            .map_err(|_| "游戏进程锁异常，为保护实例文件，已拒绝此操作".to_owned())
    }
    fn list(&self) -> Vec<RunningGame> {
        self.games
            .lock()
            .map(|games| games.values().map(|game| game.info.clone()).collect())
            .unwrap_or_default()
    }
    #[cfg(test)]
    pub(crate) fn fixture_running_directory(&self, directory: &Path, instance_id: Option<&str>) {
        let game_id = "fixture-canonical-game".to_owned();
        self.games.lock().unwrap().insert(game_id.clone(), TrackedGame {
            clock: Instant::now(),
            exited_at: None,
            owner: None,
            info: RunningGame { game_id, pid: 12, version_id: "first-test-version".into(), instance_id: instance_id.map(str::to_owned),
                // Store the spelling as given, like register(): the comparator
                // must resolve aliases itself rather than rely on this fixture.
                game_directory: directory.display().to_string(), started_at: String::new(),
                patched_lwjgl: None, library_root: String::new() },
        });
    }

    #[cfg(test)]
    pub(crate) fn fixture_running_root(&self, library_root: &Path) {
        // Same recording path as register(), so the test covers what launch stores.
        self.track(RunningGame::new(
            "fixture-library-root-game",
            13,
            "fixture-version",
            None,
            &library_root.join("versions/fixture-version"),
            library_root,
        ), None, 0, |_| {});
    }

    /// Installs replace library files and write versions/<id> profiles in the
    /// configured root. A running JVM holds those files open (on Windows a
    /// replacement fails partway), so refuse while any game launched from the
    /// same root runs. Launching another instance is still allowed.
    pub(crate) fn require_root_stopped(&self, root: &Path) -> Result<(), String> {
        let root = canonical_game_directory(root)?;
        let games = self.snapshot()?;
        if games.iter().any(|game| {
            !game.library_root.is_empty()
                && same_canonical_directory(&root, Path::new(&game.library_root))
        }) {
            return Err(crate::errors::INSTALL_GAME_RUNNING.into());
        }
        Ok(())
    }

    pub(crate) fn require_directory_stopped(
        &self,
        directory: &Path,
        instance_id: Option<&str>,
        launch: bool,
    ) -> Result<PathBuf, String> {
        let directory = canonical_game_directory(directory)?;
        let games = self.snapshot()?;
        if games.iter().any(|game| {
            (instance_id.is_some() && game.instance_id.as_deref() == instance_id)
                || same_canonical_directory(&directory, Path::new(&game.game_directory))
        }) {
            return Err(if launch {
                "此实例已在运行，请勿重复启动".into()
            } else {
                "此实例的游戏仍在运行。请先正常退出游戏，再备份、克隆、导出或恢复实例。".into()
            });
        }
        Ok(directory)
    }

    fn require_instance_stopped_with_error(
        &self,
        instance_id: &str,
        running_error: &str,
    ) -> Result<(), String> {
        self.require_settled()?;
        let games = self
            .games
            .lock()
            .map_err(|_| "游戏进程锁异常，为保护实例文件，已拒绝此操作".to_owned())?;
        if games
            .values()
            .any(|game| game.info.instance_id.as_deref() == Some(instance_id))
        {
            Err(running_error.into())
        } else {
            Ok(())
        }
    }
    pub fn require_instance_stopped(&self, instance_id: &str) -> Result<(), String> {
        self.require_instance_stopped_with_error(
            instance_id,
            "此实例的游戏仍在运行。请先正常退出游戏，再备份、克隆、导出或恢复实例。",
        )
    }
    #[cfg(test)]
    fn require_instance_launch_stopped(&self, instance_id: &str) -> Result<(), String> {
        self.require_instance_stopped_with_error(instance_id, "此实例已在运行，请勿重复启动")
    }
}
impl RunningGame {
    fn new(
        game_id: &str,
        pid: u32,
        version: &str,
        instance_id: Option<String>,
        directory: &Path,
        library_root: &Path,
    ) -> Self {
        Self {
            game_id: game_id.into(),
            pid,
            version_id: version.into(),
            instance_id,
            game_directory: directory.to_string_lossy().into_owned(),
            started_at: chrono::Utc::now().to_rfc3339(),
            patched_lwjgl: None,
            library_root: library_root.to_string_lossy().into_owned(),
        }
    }
}

#[cfg(windows)]
#[derive(Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct GameRecord {
    game: RunningGame,
    name: String,
    library_root: String,
    created: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkpoint: Option<u64>,
}

#[cfg(windows)]
fn record_path(data: &Path, game_id: &str) -> Result<PathBuf, String> {
    safe_join(data, &format!("running-games/{game_id}.json"))
}

#[cfg(windows)]
fn save_game(
    data: &Path,
    game: &RunningGame,
    child: &tokio::process::Child,
    name: &str,
) -> Result<(), String> {
    let created = crate::process_output::scratch_owner::child_creation_time(child)
        .map_err(|e| e.to_string())?;
    let record = GameRecord {
        game: game.clone(),
        name: name.to_owned(),
        library_root: game.library_root.clone(),
        created,
        checkpoint: None,
    };
    let target = record_path(data, &game.game_id)?;
    std::fs::create_dir_all(data.join("running-games")).map_err(|e| e.to_string())?;
    write_game_record(&target, &record).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn write_game_record(target: &Path, record: &GameRecord) -> io::Result<()> {
    let bytes = serde_json::to_vec(record).map_err(io::Error::other)?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(target)?;
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(target);
        return Err(error);
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, serde::Deserialize)]
pub(crate) struct SessionFiles {
    before: Option<LaunchFiles>,
    after: Option<LaunchFiles>,
}

#[derive(Clone, Debug, Default, Serialize, serde::Deserialize)]
pub(crate) struct LaunchFiles {
    pub latest: Option<FileStamp>,
    reports: Option<std::collections::BTreeMap<String, FileStamp>>,
}

const ROUNDING: std::time::Duration = std::time::Duration::from_secs(2);

impl LaunchFiles {
    pub(crate) fn capture(directory: &Path, now: SystemTime) -> Self {
        Self { latest: latest_stamp(directory), reports: Self::reports(directory, now) }
    }

    fn reports(directory: &Path, now: SystemTime) -> Option<std::collections::BTreeMap<String, FileStamp>> {
        let mut reports = std::collections::BTreeMap::new();
        let entries = match std::fs::read_dir(safe_join(directory, "crash-reports").ok()?) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(reports),
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            let path = entry.path();
            // Older files cannot overlap the launch, even with coarse timestamps.
            if path.extension().is_some_and(|ext| ext == "txt") && entry.file_type().ok()?.is_file()
                && entry.metadata().ok()?.modified().ok()? >= now - ROUNDING
            {
                reports.insert(entry.file_name().into_string().ok()?, file_stamp(&path, DIAGNOSTIC_TAIL_BYTES)?);
            }
        }
        Some(reports)
    }

    fn unchanged(&self, path: &Path, log: bool) -> Option<bool> {
        let old = if log {
            self.latest.as_ref()
        } else {
            self.reports.as_ref()?.get(path.file_name()?.to_str()?)
        };
        let limit = if log { GAME_LOG_TAIL_BYTES } else { DIAGNOSTIC_TAIL_BYTES };
        Some(old.is_some_and(|stamp| file_stamp(path, limit).is_some_and(|now| stamp.unchanged(&now))))
    }
}

fn save_launch_history(state: &LauncherState, game: &RunningGame, files: LaunchFiles) -> Result<(), String> {
    let directory = crate::storage::display_profile_path(Path::new(&game.game_directory));
    let started = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().map_err(|e| e.to_string())?;
    state.update(|data| {
        let id = game.instance_id.as_deref();
        // The launch path may resolve a junction in the configured directory.
        let configured = data.instances.iter().find(|row| Some(row.id.as_str()) == id)
            .map(|row| row.game_directory.as_str());
        // Keep just one cutoff per previous session. On upgrade, capture any
        // earlier cutoff still visible before replacing the caller's lastPlayed.
        let mut ends = std::collections::BTreeMap::new();
        for row in &data.instances {
            if Some(row.id.as_str()) == id || row.last_played.is_none() {
                continue;
            }
            if let Some(end) = data.shared_session_ends.get(&row.id) {
                ends.insert(row.id.clone(), *end);
            } else if crate::models::same_game_folder_path(&row.game_directory, &directory)
                || configured.is_some_and(|path| crate::models::same_game_folder_path(&row.game_directory, path))
            {
                let end = next_shared_launch(data, Some(row))
                    .map(chrono::DateTime::<chrono::Utc>::from)
                    .map_or(started, |time| time.min(started));
                if end == started {
                    data.session_files.entry(row.id.clone()).or_default().after = Some(files.clone());
                }
                ends.insert(row.id.clone(), end);
            }
        }
        data.shared_session_ends = ends;
        data.session_files.retain(|id, _| data.instances.iter().any(|row| &row.id == id));
        if let Some(instance) = data.instances.iter_mut().find(|i| Some(i.id.as_str()) == id) {
            data.session_files.insert(instance.id.clone(), SessionFiles { before: Some(files), after: None });
            instance.last_played = Some(game.started_at.clone());
            instance.last_patched_lwjgl.clone_from(&game.patched_lwjgl);
        }
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn record_game(
    app: Option<&AppHandle>,
    state: &LauncherState,
    game_id: &str,
    child: tokio::process::Child,
    pid: u32,
    version: &str,
    instance: Option<&crate::models::Instance>,
    directory: &Path,
    library_root: &Path,
    patched_lwjgl: Option<PatchedLwjgl>,
    files: LaunchFiles,
    started: chrono::DateTime<chrono::Utc>,
) -> Result<(RunningGame, tokio::process::Child), String> {
    let mut game = RunningGame::new(game_id, pid, version, instance.map(|i| i.id.clone()), directory, library_root);
    game.started_at = started.to_rfc3339();
    game.patched_lwjgl = patched_lwjgl;
    #[cfg(windows)]
    if let Err(error) = save_game(&state.data_dir, &game, &child, instance.map_or(version, |i| i.name.as_str())) {
        // The launch operation still owns the directory until this process is gone.
        crate::game_process::GameProcess::abort_launch(child).await;
        return Err(format!("{}{error}", crate::errors::GAME_RECORD_FAILED_PREFIX));
    }
    if let Some(build) = &game.patched_lwjgl {
        crate::minecraft::log_optional(app, state, Some(game_id), "info", build.disclosure());
    }
    if let Err(error) = save_launch_history(state, &game, files) {
        crate::minecraft::log_optional(app, state, Some(game_id), "warn", format!("游戏已启动，但最近游玩时间保存失败：{error}"));
    }
    Ok((game, child))
}

#[cfg(windows)]
fn decode_game(path: &Path, bytes: &[u8]) -> Option<GameRecord> {
    let mut record: GameRecord = serde_json::from_slice(bytes).ok()?;
    let game = &mut record.game;
    let id = uuid::Uuid::parse_str(&game.game_id).ok()?;
    if game.game_id != id.to_string()
        || path.file_stem()?.to_str()? != game.game_id
        || game.pid == 0 || record.created == 0
        || game.instance_id.as_deref().is_some_and(str::is_empty)
    {
        return None;
    }
    crate::storage::validate_id(&game.version_id).ok()?;
    crate::instances::validate_absolute_syntax(Path::new(&game.game_directory)).ok()?;
    crate::instances::validate_absolute_syntax(Path::new(&record.library_root)).ok()?;
    let start = chrono::DateTime::parse_from_rfc3339(&game.started_at).ok()?;
    if let Some(seconds) = record.checkpoint {
        start.checked_add_signed(chrono::Duration::try_seconds(seconds.try_into().ok()?)?)?;
    }
    game.library_root.clone_from(&record.library_root);
    Some(record)
}

#[cfg(windows)]
fn read_game_record(path: &Path) -> io::Result<Option<GameRecord>> {
    let bytes = crate::storage::retry_transient_io(|| {
        crate::process_output::scratch_owner::read_marker(path, 512 * 1024)
    })?;
    Ok(bytes.and_then(|bytes| decode_game(path, &bytes)))
}

#[cfg(windows)]
fn checkpoint_game(data: &Path, game: &RunningGame, seconds: u64) -> Result<(), String> {
    if game.instance_id.is_none() || seconds == 0 {
        return Ok(());
    }
    let target = record_path(data, &game.game_id)?;
    let mut record = read_game_record(&target).map_err(|e| e.to_string())?
        .ok_or("invalid game record")?;
    if record.checkpoint.unwrap_or(0) >= seconds {
        return Ok(());
    }
    record.checkpoint = Some(seconds);
    let temp = target.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    write_game_record(&temp, &record).map_err(|e| e.to_string())?;
    if let Err(error) = crate::storage::retry_transient_io(|| std::fs::rename(&temp, &target)) {
        let _ = std::fs::remove_file(temp);
        return Err(error.to_string());
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn checkpoint_games(state: &LauncherState) {
    checkpoint_games_with(state, checkpoint_game);
}

#[cfg(windows)]
fn checkpoint_games_with(
    state: &LauncherState,
    mut save: impl FnMut(&Path, &RunningGame, u64) -> Result<(), String>,
) {
    // An exit can be waiting on this lock while an earlier record is written.
    // Sample once before locking so that wait never counts as time in game.
    let at = Instant::now();
    // Serialize with unregister so an older checkpoint cannot replace the final one.
    let games = state.games.games.lock().unwrap_or_else(|e| e.into_inner());
    for game in games.values() {
        if let Err(error) = save(&state.data_dir, &game.info, game.elapsed_seconds_at(at)) {
            eprintln!("[voxelight/game] cannot save play time checkpoint: {error}");
        }
    }
}

/// Restores the games of an earlier session from their records. Returns
/// whether every record was settled: a record that could not be read, or
/// whose process could not be checked, may belong to a live game.
#[cfg(windows)]
fn recover_records(
    state: &LauncherState,
    publish: impl Fn(Vec<RunningGame>),
    mut watch: impl FnMut(String, u32, crate::game_process::GameProcess),
) -> bool {
    let settled = recover_each_record(state, publish, &mut watch);
    state.games.unsettled.store(!settled, std::sync::atomic::Ordering::Release);
    settled
}

#[cfg(windows)]
fn recover_each_record(
    state: &LauncherState,
    publish: impl Fn(Vec<RunningGame>),
    watch: &mut impl FnMut(String, u32, crate::game_process::GameProcess),
) -> bool {
    let Ok(root) = safe_join(&state.data_dir, "running-games") else { return false };
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
        Err(error) => {
            eprintln!("[voxelight/game] cannot list game records: {error}");
            return false;
        }
    };
    let mut settled = true;
    let mut seen = std::collections::HashSet::new();
    for entry in entries {
        let Ok(entry) = entry else {
            settled = false;
            continue;
        };
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        // Check ownership before reading. A watcher could otherwise delete
        // the record and finish between the read and the ownership check.
        if let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
            if state.games.watched_records.lock().unwrap_or_else(|e| e.into_inner()).contains(id) {
                continue;
            }
        }
        let record = match read_game_record(&path) {
            Ok(record) => record,
            Err(error) => {
                eprintln!("[voxelight/game] cannot read game record: {error}");
                settled = false;
                continue;
            }
        };
        if let Some(GameRecord { game, created, checkpoint, .. }) = record {
            let seconds = checkpoint.unwrap_or(0);
            match crate::game_process::GameProcess::recover(game.pid, created) {
                Ok(Some((process, owner))) if seen.insert((game.pid, created)) => {
                    let elapsed = state.games.track(game.clone(), Some(Arc::new(owner)), seconds, &publish);
                    if let Err(error) = checkpoint_game(&state.data_dir, &game, elapsed) {
                        eprintln!("[voxelight/game] cannot save resumed checkpoint: {error}");
                    }
                    if let Err(error) = credit_playtime(state, &game, elapsed) {
                        eprintln!("[voxelight/game] cannot save resumed play time: {error}");
                    }
                    watch(game.game_id, game.pid, process);
                    continue;
                }
                Ok(None) => {
                    if let Err(error) = credit_playtime(state, &game, seconds) {
                        eprintln!("[voxelight/game] cannot save ended play time: {error}");
                        continue;
                    }
                }
                Err(error) => {
                    eprintln!("[voxelight/game] cannot verify game process: {error}");
                    settled = false;
                    continue;
                }
                _ => {}
            }
        }
        let _ = crate::storage::retry_transient_io(|| std::fs::remove_file(&path));
    }
    settled
}

#[cfg(windows)]
fn recover_games_once(app: &AppHandle, state: &Arc<LauncherState>) -> bool {
    recover_records(state, |games| {
        let _ = app.emit("launcher://games", games);
    }, |id, pid, process| {
        let (app, state) = (app.clone(), state.clone());
        tauri::async_runtime::spawn(async move {
            finish_game(&app, &state, &id, pid, process.wait().await, None, None);
        });
    })
}

#[cfg(windows)]
pub(crate) fn recover_games(app: &AppHandle, state: &Arc<LauncherState>) {
    state.games.unsettled.store(true, std::sync::atomic::Ordering::Release);
    if !recover_games_once(app, state) {
        // Retry until every record is settled; the running-game checks refuse meanwhile.
        let (app, state) = (app.clone(), Arc::downgrade(state));
        tauri::async_runtime::spawn(async move {
            let mut delay = std::time::Duration::from_secs(1);
            loop {
                tokio::time::sleep(delay).await;
                let Some(state) = state.upgrade() else { break };
                let app = app.clone();
                let settled = tauri::async_runtime::spawn_blocking(move || recover_games_once(&app, &state));
                if settled.await.unwrap_or(false) {
                    break;
                }
                delay = (delay * 2).min(std::time::Duration::from_secs(10));
            }
        });
    }
    let state = Arc::downgrade(state);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(180)).await;
            let Some(state) = state.upgrade() else { break };
            let _ = tauri::async_runtime::spawn_blocking(move || checkpoint_games(&state)).await;
        }
    });
}

pub(crate) fn register(app: &AppHandle, state: &LauncherState, game: RunningGame, owner: StopHandle) {
    state.games.track(game, Some(Arc::new(owner)), 0, |games| {
        let _ = app.emit("launcher://games", games);
    });
}

impl GameRegistry {
    fn change<T>(
        &self,
        mutate: impl FnOnce(&mut HashMap<String, TrackedGame>) -> T,
        publish: impl FnOnce(Vec<RunningGame>),
    ) -> T {
        // Keep publishers ordered while allowing event listeners to read the registry.
        let _publish = self.publish.lock().unwrap_or_else(|e| e.into_inner());
        let mut games = self.games.lock().unwrap_or_else(|e| e.into_inner());
        let result = mutate(&mut games);
        let snapshot = games.values().map(|game| game.info.clone()).collect();
        drop(games);
        publish(snapshot);
        result
    }

    fn track(
        &self,
        info: RunningGame,
        owner: Option<Arc<StopHandle>>,
        checkpoint: u64,
        publish: impl FnOnce(Vec<RunningGame>),
    ) -> u64 {
        let now = Instant::now();
        let elapsed = chrono::DateTime::parse_from_rfc3339(&info.started_at).ok()
            .and_then(|start| chrono::Utc::now().signed_duration_since(start).to_std().ok())
            .unwrap_or_default()
            .max(std::time::Duration::from_secs(checkpoint));
        let clock = now.checked_sub(elapsed).unwrap_or(now);
        #[cfg(windows)]
        self.watched_records.lock().unwrap_or_else(|e| e.into_inner()).insert(info.game_id.clone());
        self.change(|games| {
            games.insert(info.game_id.clone(), TrackedGame { info, clock, exited_at: None, owner });
        }, publish);
        elapsed.as_secs()
    }
}

/// The local play ledger keeps the newest eight weeks, matching the eight
/// weekly rings the library draws. A finished session is split at every local
/// midnight, so a late-night launch counts on both dates it really covered.
const PLAY_LEDGER_DAYS: usize = 56;

/// The first instant of the local calendar day after `from`'s. That is local
/// midnight, except that where DST repeats midnight it is the earlier one, and
/// where DST skips midnight (zones that switch at 00:00) it is the first local
/// time that exists after it, so the session is still split on the real date.
fn next_local_midnight<Tz: chrono::TimeZone>(from: &chrono::DateTime<Tz>) -> chrono::DateTime<Tz> {
    let zone = from.timezone();
    let next = from.date_naive().succ_opt().unwrap_or(from.date_naive());
    let midnight = next.and_hms_opt(0, 0, 0).expect("midnight is a valid naive time");
    // DST gaps last at most a few hours; probe forward in 15-minute steps.
    (0..=12)
        .find_map(|step| {
            zone.from_local_datetime(&(midnight + chrono::Duration::minutes(step * 15)))
                .earliest()
        })
        .unwrap_or_else(|| from.clone() + chrono::Duration::hours(24))
}

fn record_play_session<Tz: chrono::TimeZone>(
    play_days: &mut std::collections::BTreeMap<String, u64>,
    start: chrono::DateTime<Tz>,
    seconds: u64,
) {
    if seconds == 0 {
        return;
    }
    let mut remaining = seconds;
    let mut cursor = start;
    while remaining > 0 {
        let mut boundary = next_local_midnight(&cursor);
        if boundary <= cursor {
            boundary = cursor.clone() + chrono::Duration::hours(24);
        }
        let available = boundary.signed_duration_since(&cursor).num_seconds().max(1) as u64;
        let chunk = remaining.min(available);
        let key = cursor.date_naive().format("%Y-%m-%d").to_string();
        let entry = play_days.entry(key).or_insert(0);
        *entry = entry.saturating_add(chunk);
        remaining -= chunk;
        // Advance by the credited seconds, so the final date is the real end
        // of the session rather than the next midnight.
        cursor = cursor + chrono::Duration::seconds(chunk as i64);
    }
    // A delayed session may predate a newer, already credited session.
    let today = chrono::Utc::now().with_timezone(&cursor.timezone()).date_naive();
    let latest = play_days.keys().rev()
        .filter_map(|day| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        .find(|day| *day <= today)
        .unwrap_or(cursor.date_naive());
    prune_play_days(play_days, latest.max(cursor.date_naive()));
}

/// Keep only dates in the newest `PLAY_LEDGER_DAYS` window and, defensively,
/// never more than that many entries. Unparseable keys are not real history.
fn prune_play_days(
    play_days: &mut std::collections::BTreeMap<String, u64>,
    through: chrono::NaiveDate,
) {
    let cutoff = through
        .checked_sub_days(chrono::Days::new((PLAY_LEDGER_DAYS - 1) as u64))
        .unwrap_or(through);
    play_days.retain(|key, _| {
        chrono::NaiveDate::parse_from_str(key, "%Y-%m-%d")
            .map(|date| date >= cutoff && date <= through)
            .unwrap_or(false)
    });
    while play_days.len() > PLAY_LEDGER_DAYS {
        let Some(oldest) = play_days.keys().next().cloned() else {
            break;
        };
        play_days.remove(&oldest);
    }
}

/// The wall-clock start recorded when the game launched. It keeps the ledger
/// consistent with `elapsed()` even if the monotonic and wall clocks drift.
fn session_local_start(started_at: &str, seconds: u64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::parse_from_rfc3339(started_at)
        .map(|start| start.with_timezone(&chrono::Local))
        .unwrap_or_else(|_| {
            let elapsed = i64::try_from(seconds)
                .ok()
                .and_then(chrono::Duration::try_seconds)
                .unwrap_or_else(chrono::Duration::zero);
            chrono::Local::now() - elapsed
        })
}

fn credit_playtime(state: &LauncherState, game: &RunningGame, seconds: u64) -> Result<(), String> {
    let Some(id) = &game.instance_id else { return Ok(()) };
    if seconds == 0 {
        return Ok(());
    }
    state.update(|data| {
        let Some(instance) = data.instances.iter_mut().find(|i| &i.id == id) else { return Ok(()) };
        // Commit the receipt with the totals. Cleanup can fail or be interrupted.
        #[cfg(windows)]
        let previous = {
            data.credited_game_seconds.retain(|key, _| {
                !record_path(&state.data_dir, key).is_ok_and(|path| matches!(path.try_exists(), Ok(false)))
            });
            let credited = data.credited_game_seconds.entry(game.game_id.clone()).or_default();
            if *credited >= seconds {
                return Ok(());
            }
            std::mem::replace(credited, seconds)
        };
        #[cfg(not(windows))]
        let previous = 0;
        let delta = seconds - previous;
        let start = session_local_start(&game.started_at, seconds) + chrono::Duration::seconds(previous as i64);
        instance.total_play_time = instance.total_play_time.saturating_add(delta);
        record_play_session(&mut instance.play_days, start, delta);
        Ok(())
    })
}

fn unregister(
    state: &LauncherState,
    game_id: &str,
    publish: impl FnOnce(Vec<RunningGame>),
) -> Result<bool, String> {
    let removed = state.games.change(|games| {
        let game = games.remove(game_id)?;
        let seconds = game.elapsed_seconds_at(Instant::now());
        #[cfg(windows)]
        if let Err(error) = checkpoint_game(&state.data_dir, &game.info, seconds) {
            eprintln!("[voxelight/game] cannot save final play time checkpoint: {error}");
        }
        Some((game.info, seconds))
    }, publish);
    let Some((game, seconds)) = removed else { return Ok(false) };
    let credited = credit_playtime(state, &game, seconds);
    #[cfg(windows)]
    {
        if credited.is_ok() {
            if let Ok(path) = record_path(&state.data_dir, game_id) {
                let _ = crate::storage::retry_transient_io(|| std::fs::remove_file(&path));
            }
        }
        state.games.watched_records.lock().unwrap_or_else(|e| e.into_inner()).remove(game_id);
    }
    credited.map(|()| true)
}

pub(crate) fn finish_game(
    app: &AppHandle,
    state: &LauncherState,
    game_id: &str,
    pid: u32,
    exit: crate::game_process::GameExit,
    hint: Option<&str>,
    notice: Option<serde_json::Value>,
) {
    match unregister(state, game_id, |games| {
        let _ = app.emit("launcher://games", games);
    }) {
        Ok(false) => return,
        Ok(true) => {}
        Err(error) => crate::minecraft::log(app, state, "warn", format!("游戏已结束，但游玩时间保存失败：{error}")),
    }
    let code = exit.code();
    let _ = app.emit(
        "launcher://log",
        LogEvent {
            game_id: Some(game_id.into()),
            level: if code == Some(0) { "info" } else { "warn" }.into(),
            message: format!("游戏进程 {pid} 已结束，退出码 {code:?}"),
            timestamp: chrono::Utc::now().to_rfc3339(),
        },
    );
    crate::minecraft::log_optional(
        Some(app),
        state,
        Some(game_id),
        if exit.success() { "info" } else { "error" },
        format!("Minecraft PID {pid} 已退出，退出码 {code:?}"),
    );
    let mut payload = exit.event_payload(game_id, pid, hint);
    if let Some(notice) = notice {
        payload["notice"] = notice;
    }
    let _ = app.emit("launcher://game-exit", payload);
}

#[tauri::command]
pub fn list_running_games(registry: State<'_, Arc<GameRegistry>>) -> Vec<RunningGame> {
    registry.list()
}
const SUPPORTED_REPORT_LOCALES: [&str; 7] = [
    "zh-CN", "zh-TW", "en-US", "ja-JP", "ko-KR", "ru-RU", "es-ES",
];

fn interface_locale(config: &Config) -> &'static str {
    report_locale(&config.language, || crate::platform::get_system_appearance().locale)
}

fn interface_is_zh(config: &Config) -> bool {
    matches!(interface_locale(config), "zh-CN" | "zh-TW")
}

/// Mirrors the frontend's resolveLocale: only "system" follows the OS, and an
/// unknown value falls back to English like the interface does.
fn report_locale(language: &str, system_locale: impl FnOnce() -> String) -> &'static str {
    let resolved = if language == "system" {
        system_locale()
    } else {
        language.to_owned()
    };
    SUPPORTED_REPORT_LOCALES
        .iter()
        .copied()
        .find(|candidate| *candidate == resolved.as_str())
        .unwrap_or("en-US")
}

#[cfg(test)]
fn report_is_zh(language: &str, system_locale: impl FnOnce() -> String) -> bool {
    report_locale(language, system_locale) == "zh-CN"
}

pub(crate) async fn stop_game_graceful(
    registry: &GameRegistry,
    game_id: &str,
) -> Result<StopResult, String> {
    let owner = registry.stop_handle(game_id)?;
    let _single_request = owner
        .authorization
        .try_lock()
        .map_err(|_| "正在处理此游戏的结束请求")?;
    let status = owner.request(false).await?;
    Ok(StopResult { status })
}

#[tauri::command]
pub async fn stop_game(
    webview: tauri::WebviewWindow,
    state: State<'_, Arc<LauncherState>>,
    registry: State<'_, Arc<GameRegistry>>,
    game_id: String,
    force: Option<bool>,
    request_id: Option<String>,
) -> AppResult<StopResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let owner = registry.stop_handle(&game_id)?;
            let _single_request = owner
                .authorization
                .try_lock()
                .map_err(|_| "正在处理此游戏的结束请求")?;
            let status = if force.unwrap_or(false) {
                let settings = state.snapshot()?.config;
                let zh = interface_is_zh(&settings);
                confirm_and_force(&owner, || confirm_force_stop(&webview, zh)).await?
            } else {
                owner.request(false).await?
            };
            Ok(StopResult { status })
        })
        .await
}

async fn confirm_and_force<F: std::future::Future<Output = bool>>(
    owner: &StopHandle,
    confirm: impl FnOnce() -> F,
) -> Result<StopStatus, String> {
    if let Some(status) = owner.completion_status() {
        return status;
    }
    if !owner
        .force_required
        .load(std::sync::atomic::Ordering::Acquire)
    {
        return Ok(StopStatus::ForceRequired);
    }
    if !confirm().await {
        return Ok(StopStatus::Declined);
    }
    owner.request(true).await
}

async fn confirm_force_stop(webview: &tauri::WebviewWindow, zh: bool) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let (title, body, force, cancel) = if zh {
        (
            "强制结束 Minecraft？",
            "游戏未能正常退出。请优先回到游戏保存并退出。强制结束可能丢失尚未保存的进度。",
            "强制结束",
            "返回游戏",
        )
    } else {
        (
            "Force quit Minecraft?",
            "The game did not close normally. Save and quit in Minecraft if possible. Forcing it to close can lose unsaved progress.",
            "Force quit",
            "Return to game",
        )
    };
    let (response, wait) = tokio::sync::oneshot::channel();
    webview
        .dialog()
        .message(body)
        .title(title)
        .parent(webview)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            force.into(),
            cancel.into(),
        ))
        .show(move |confirmed| {
            let _ = response.send(confirmed);
        });
    wait.await.unwrap_or(false)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum DiagnosisKind {
    Memory,
    Java,
    Mods,
    Graphics,
    Directory,
    Unknown,
    Empty,
}

impl DiagnosisKind {
    fn locale_key(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Java => "java",
            Self::Mods => "mods",
            Self::Graphics => "graphics",
            Self::Directory => "directory",
            Self::Unknown => "unknown",
            Self::Empty => "empty",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diagnosis {
    kind: DiagnosisKind,
    pub log_path: Option<String>,
    pub excerpt: String,
    pub excerpt_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patched_lwjgl: Option<PatchedLwjgl>,
}

impl Diagnosis {
    pub(crate) fn has_repair_target(&self) -> bool {
        matches!(self.kind, DiagnosisKind::Mods | DiagnosisKind::Java | DiagnosisKind::Memory)
    }
}

fn classify(text: &str) -> DiagnosisKind {
    if text.is_empty() {
        return DiagnosisKind::Empty;
    }
    // Hardware and runtime inventory can name a working OpenGL backend
    // after an unrelated exception. Only classify the failure section.
    let lower = text.split("-- System Details --").next().unwrap_or_default().to_ascii_lowercase();
    if lower.contains("outofmemoryerror") || lower.contains("could not reserve enough space") {
        DiagnosisKind::Memory
    } else if lower.contains("unsupportedclassversionerror") || lower.contains("class file version")
    {
        DiagnosisKind::Java
    } else if lower.contains("modresolutionexception")
        || lower.contains("missing mandatory dependencies")
        || lower.contains("incompatible mods")
        || lower.contains("entrypointexception:")
        || lower.contains("could not execute entrypoint stage")
        || lower.contains("modloadingexception:")
        || lower.contains("mod loading has failed")
    {
        DiagnosisKind::Mods
    } else if lower.lines().any(|line| {
        line.contains("glfw error")
            || line.contains("opengl") && (line.contains("failed to create")
                || line.contains("failed to initialize") || line.contains("opengl failed")
                || line.contains("does not support opengl"))
    }) {
        DiagnosisKind::Graphics
    } else if lower.contains("accessexception")
        || lower.contains("access is denied")
        || lower.contains("accessdeniedexception")
    {
        DiagnosisKind::Directory
    } else {
        DiagnosisKind::Unknown
    }
}
const REGISTERED_SECRET_LIMIT: usize = 64;
const MIN_REGISTERED_SECRET_LEN: usize = 16;
/// An Authlib server chooses its own token format, and a game token is certainly
/// a credential, so shorter ones count too. Below this length the value is too
/// common in ordinary log text to mask.
const MIN_ACCESS_TOKEN_LEN: usize = 6;
const REDACTED_MARKER: &str = "<redacted>";

/// Short values and the offline placeholder are not credentials.
fn is_registrable_secret(value: &str) -> bool {
    value.len() >= MIN_REGISTERED_SECRET_LEN && value != "0"
}

/// Credentials that [`redact`] masks by value, least recently registered first.
#[derive(Default)]
struct SecretRegistry {
    values: Vec<String>,
}

impl SecretRegistry {
    /// The registry is bounded so a long-running process cannot grow it without
    /// limit. A value registered again becomes the newest, and the oldest one
    /// is dropped first, so the credentials of the latest launch always stay.
    fn insert(&mut self, value: &str) {
        let value = value.trim();
        if is_registrable_secret(value) {
            self.push(value);
        }
    }

    fn push(&mut self, value: &str) {
        if let Some(index) = self.values.iter().position(|secret| secret == value) {
            let existing = self.values.remove(index);
            self.values.push(existing);
            return;
        }
        if self.values.len() >= REGISTERED_SECRET_LIMIT {
            self.values.remove(0);
        }
        self.values.push(value.to_owned());
    }

    /// The access token a launch passes to the game, and the
    /// `token:<token>:<uuid>` session string that 1.7 and 1.8 clients log. An
    /// offline launch has no credential, so nothing is registered for it.
    fn insert_launch_credentials(&mut self, access_token: &str, player_uuid: &str) {
        let token = access_token.trim();
        if token.len() < MIN_ACCESS_TOKEN_LEN {
            return;
        }
        self.push(token);
        self.push(&format!("token:{token}:{player_uuid}"));
    }

    /// Longest value first, so a session string is not left as a partially
    /// replaced token.
    fn mask(&self, text: &str) -> String {
        let mut secrets: Vec<&str> = self.values.iter().map(String::as_str).collect();
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        let mut text = text.to_owned();
        for secret in secrets {
            if text.contains(secret) {
                text = text.replace(secret, REDACTED_MARKER);
            }
        }
        text
    }
}

fn secret_registry() -> &'static RwLock<SecretRegistry> {
    static SECRETS: OnceLock<RwLock<SecretRegistry>> = OnceLock::new();
    SECRETS.get_or_init(|| RwLock::new(SecretRegistry::default()))
}

/// Remember the credentials of a launch before the game can print them, so
/// [`redact`] masks them even when a log line contains a bare value without a
/// key or a recognizable token shape.
pub fn register_launch_credentials(access_token: &str, player_uuid: &str) {
    secret_registry()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert_launch_credentials(access_token, player_uuid);
}

/// Remember another credential the launcher holds (for example the Lumen API key
/// while it is in use), so anything that echoes it back is masked by value.
pub fn register_secret(value: &str) {
    secret_registry()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(value);
}

pub fn redact(text: &str) -> String {
    use std::sync::LazyLock;
    const UNQUOTED: &str = r#"[^\s,;"']+"#;
    fn secret_field(prefix: &str, unquoted: &str) -> regex::Regex {
        // Inside quotes, only an unescaped matching quote ends the value.
        regex::Regex::new(&format!(
            r#"(?i)({prefix})("(?:\\.|[^"\\\r\n])*"?|'(?:\\.|[^'\\\r\n])*'?|{unquoted})"#,
        )).expect("constant regex")
    }
    fn masked_field(captures: &regex::Captures, marker: &str) -> String {
        let quote = match captures[2].as_bytes()[0] {
            b'"' => "\"",
            b'\'' => "'",
            _ => "",
        };
        format!("{}{quote}{marker}{quote}", &captures[1])
    }
    static AUTHORIZATION: LazyLock<regex::Regex> = LazyLock::new(|| {
        // Schemes such as Digest can contain quoted values, commas and spaces.
        regex::Regex::new(r#"(?i)((?:proxy-)?authorization[ \t"':=]+)[^\r\n]+"#)
            .expect("constant regex")
    });
    static URL_USERINFO: LazyLock<regex::Regex> = LazyLock::new(|| {
        // All of the authority before its last '@' is userinfo; RFC 3986 allows
        // sub-delimiters such as , ; ' there, so they must not end the match.
        regex::Regex::new(r#"(?i)(\b(?:https?|socks4a?|socks5h?)://)[^/?#\s"]*@"#)
            .expect("constant regex")
    });
    static BARE_BEARER: LazyLock<regex::Regex> = LazyLock::new(|| {
        secret_field(r"\bbearer\s+", UNQUOTED)
    });
    static TOKEN_ARGUMENT: LazyLock<regex::Regex> = LazyLock::new(|| {
        // Vanilla passes --accessToken as a separate argument; legacy loaders
        // also print --session or comma-separated forms.
        secret_field(r#"--(?:access[_-]?token|session)["']?[\s,=]+"#, r#"[^\s,;"'\]]+"#)
    });
    static SESSION_ID: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\(Session ID is [^)]*\)").expect("constant regex")
    });
    static TOKEN_SESSION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\btoken:[^:\s]+:[0-9a-fA-F-]{32,36}").expect("constant regex")
    });
    static API_KEY: LazyLock<regex::Regex> = LazyLock::new(|| {
        // OpenAI-style keys (OpenAI, DeepSeek, Anthropic `sk-ant-`), including the partly
        // masked form a provider echoes back in an authentication error.
        regex::Regex::new(r"\bsk-[A-Za-z0-9_*-]{8,}").expect("constant regex")
    });
    static JWT: LazyLock<regex::Regex> = LazyLock::new(|| {
        // The payload and signature alone (header cut off) still rebuild a
        // token, because the header of a services token is a known constant.
        regex::Regex::new(r"\beyJ[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]{8,}){1,2}")
            .expect("constant regex")
    });
    static SECRET: LazyLock<regex::Regex> = LazyLock::new(|| {
        // Launchers also print comma-separated argument lists.
        secret_field(concat!(
            r#"(?:access[_-]?token|refresh[_-]?token)["']?[\s:=,]+"#,
            r#"|(?:client[_-]?secret|password|x-api-key)["']?[\s:=]+"#,
            r#"|--client[_-]?id["']?[\s,=]+|client[_-]?id["']?\s*[:=]\s*"#,
        ), UNQUOTED)
    });
    let text = secret_registry()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .mask(text);
    let text = URL_USERINFO.replace_all(&text, "${1}[已隐藏]@");
    let text = AUTHORIZATION.replace_all(&text, "${1}[已隐藏]");
    let text = BARE_BEARER.replace_all(&text, "${1}[已隐藏]");
    let text = TOKEN_ARGUMENT.replace_all(&text, |captures: &regex::Captures| {
        masked_field(captures, REDACTED_MARKER)
    });
    let text = SESSION_ID.replace_all(&text, "(Session ID is <redacted>)");
    let text = TOKEN_SESSION.replace_all(&text, "token:<redacted>");
    let text = API_KEY.replace_all(&text, "sk-<redacted>");
    let text = JWT.replace_all(&text, "<redacted>");
    // An exact marker left by the rules above is already masked; anything else
    // after a key, including a value that contains or starts with '<', is not.
    SECRET.replace_all(&text, |captures: &regex::Captures| {
        if captures[2].trim_matches(['"', '\'']) == REDACTED_MARKER {
            captures[0].to_owned()
        } else {
            masked_field(captures, "[已隐藏]")
        }
    }).into_owned()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewedDiagnosis {
    #[serde(flatten)]
    diagnosis: Diagnosis,
    review_hash: String,
}

fn reviewed_diagnosis(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> Result<ReviewedDiagnosis, String> {
    use sha2::{Digest, Sha256};
    let diagnosis = diagnose_instance_inner(state, version_id.to_owned(), instance_id.map(str::to_owned))?;
    // Bind the redacted content and its source to the target shown in the dialog.
    let bytes = serde_json::to_vec(&(version_id, instance_id, &diagnosis)).map_err(|error| error.to_string())?;
    Ok(ReviewedDiagnosis { diagnosis, review_hash: format!("{:x}", Sha256::digest(bytes)) })
}

#[tauri::command]
pub fn diagnose_instance(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> AppResult<ReviewedDiagnosis> {
    reviewed_diagnosis(&state, &version_id, instance_id.as_deref()).map_err(expected)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub(crate) struct FileStamp {
    modified: chrono::DateTime<chrono::Utc>,
    created: Option<chrono::DateTime<chrono::Utc>>,
    size: u64,
    tail: Option<String>,
}

impl FileStamp {
    fn unchanged(&self, other: &Self) -> bool {
        // A sharing lock can prevent sampling one tail. Losing or regaining
        // read access alone does not establish that the file was rewritten.
        self.modified == other.modified && self.created == other.created && self.size == other.size
            && self.tail.as_ref().zip(other.tail.as_ref()).is_none_or(|(a, b)| a == b)
    }
}

fn tail_hash(file: &mut std::fs::File, end: u64, limit: u64) -> Option<String> {
    // Include the byte that tells read_tail_lines whether its first line is complete.
    let count = end.min(limit + 1);
    file.seek(io::SeekFrom::Start(end - count)).ok()?;
    let mut bytes = vec![0; count as usize];
    file.read_exact(&mut bytes).ok()?;
    Some(crate::instances::sha256_bytes(&bytes))
}

fn file_stamp(path: &Path, limit: u64) -> Option<FileStamp> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || crate::resources::linked(&metadata) {
        return None;
    }
    // A replacement on a coarse filesystem can even have the same size and timestamps.
    let size = metadata.len();
    let tail = std::fs::File::open(path).ok().and_then(|mut file| tail_hash(&mut file, size, limit));
    Some(FileStamp {
        modified: metadata.modified().ok()?.into(),
        created: metadata.created().ok().map(Into::into),
        size,
        tail,
    })
}

pub(crate) fn latest_stamp(root: &Path) -> Option<FileStamp> {
    file_stamp(&safe_join(root, "logs/latest.log").ok()?, GAME_LOG_TAIL_BYTES)
}

// Some loggers append instead of rotating. Only skip the old bytes when
// the end of the previous log is still present at exactly the same offset.
fn appended_log_start(file: &mut std::fs::File, size: u64, previous: Option<&FileStamp>) -> u64 {
    if let Some(old) = previous.filter(|old| old.size <= size && old.tail.is_some()) {
        if tail_hash(file, old.size, GAME_LOG_TAIL_BYTES) == old.tail {
            return old.size;
        }
    }
    0
}

fn session_log_start(file: &mut std::fs::File, size: u64, files: Option<&SessionFiles>) -> u64 {
    let previous = files.and_then(|session| session.before.as_ref())
        .and_then(|before| before.latest.as_ref());
    appended_log_start(file, size, previous.filter(|old| old.size < size))
}

pub(crate) fn logged_graphics_start(root: &Path, previous: Option<&FileStamp>) -> bool {
    let Ok(path) = safe_join(root, "logs/latest.log") else { return false };
    let Some(now) = file_stamp(&path, GAME_LOG_TAIL_BYTES) else { return false };
    if previous.is_some_and(|old| old.unchanged(&now)) {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let boundary = appended_log_start(&mut file, now.size, previous);
    read_tail_lines_from(&mut file, now.size, DIAGNOSTIC_TAIL_BYTES, boundary)
        .is_ok_and(|text| text.lines().any(crate::minecraft::graphics_backend_line))
}

fn launch_time(instance: &Instance) -> Option<SystemTime> {
    chrono::DateTime::parse_from_rfc3339(instance.last_played.as_deref()?).ok().map(SystemTime::from)
}

// A shared directory can hold crash reports from several instances. Do not
// assign another instance's report to a launch using a different library.
fn next_shared_launch(data: &crate::models::Persisted, selected: Option<&Instance>) -> Option<SystemTime> {
    let selected = selected?;
    let start = launch_time(selected)?;
    if let Some(end) = data.shared_session_ends.get(&selected.id) {
        return Some((*end).into());
    }
    // Profiles written before session cutoffs were saved only have lastPlayed.
    data.instances.iter()
        .filter(|row| crate::models::same_game_folder_path(&row.game_directory, &selected.game_directory))
        .filter_map(launch_time)
        .filter(|time| *time > start)
        .min()
}

// Without a file inventory, an exact even second less than a second before
// launch may be a rounded-down report. Assign it to just the later session.
fn report_predates_launch(time: SystemTime, launch: SystemTime) -> bool {
    if time >= launch {
        return false;
    }
    let even_second = time.duration_since(SystemTime::UNIX_EPOCH)
        .is_ok_and(|stamp| stamp.subsec_nanos() == 0 && stamp.as_secs() % 2 == 0);
    !even_second || launch.duration_since(time).is_ok_and(|age| age.as_secs() >= 1)
}

// Inside the rounding interval, compare against the files seen immediately
// before this spawn and the first subsequent spawn in the same directory.
fn current_file(
    path: &Path, time: SystemTime, log: bool, start: Option<SystemTime>,
    end: Option<SystemTime>, files: Option<&SessionFiles>,
) -> bool {
    if let Some(start) = start {
        if start.duration_since(time).is_ok_and(|age| age > ROUNDING) {
            return false;
        }
        match files.and_then(|f| f.before.as_ref()).and_then(|f| f.unchanged(path, log)) {
            Some(true) => return false,
            None if !log && report_predates_launch(time, start) => return false,
            _ => {}
        }
    }
    if let Some(end) = end {
        if !end.duration_since(time).is_ok_and(|age| age > ROUNDING) {
            if time.duration_since(end).is_ok_and(|age| age > ROUNDING) {
                return false;
            }
            return files.and_then(|f| f.after.as_ref()).and_then(|f| f.unchanged(path, log))
                .unwrap_or_else(|| if log { time < end } else { report_predates_launch(time, end) });
        }
    }
    true
}

pub(crate) fn diagnose_instance_inner(
    state: &LauncherState,
    version_id: String,
    instance_id: Option<String>,
) -> Result<Diagnosis, String> {
    let data = state.snapshot()?;
    // A version-only diagnose still belongs to that version's instance, so the
    // dedicated directory, not the global isolation flag, is read.
    let instance = crate::minecraft::target_instance(&data, &version_id, instance_id.as_deref())?;
    let root = crate::minecraft::game_directory(&data.config, &version_id, instance)?;
    let crashes = safe_join(&root, "crash-reports")?;
    let latest = safe_join(&root, "logs/latest.log").ok().and_then(|path| {
        let metadata = path.metadata().ok()?;
        metadata.is_file().then_some((metadata.modified().ok()?, path))
    });
    let session_end = next_shared_launch(&data, instance);
    let session_start = instance.and_then(launch_time);
    // The fallback cutoff already includes the allowance for coarse timestamps.
    let fallback_start = latest.as_ref().and_then(|(time, _)| time.checked_sub(ROUNDING));
    let files = instance.and_then(|row| data.session_files.get(&row.id));
    let latest = latest.filter(|(time, path)| current_file(path, *time, true, session_start, session_end, files))
        .map(|(_, path)| path);
    let mut candidates = Vec::new();
    if let Ok(entries) = std::fs::read_dir(crashes) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "txt")
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                if let Ok(modified) = entry.metadata().and_then(|m| m.modified()) {
                    if session_start.is_none() && fallback_start.is_some_and(|start| modified < start) {
                        continue;
                    }
                    if current_file(&path, modified, false, session_start, session_end, files) {
                        candidates.push((modified, path));
                    }
                }
            }
        }
    }
    let path = candidates.into_iter().max_by_key(|(time, _)| *time).map(|(_, path)| path).or(latest);
    let (text, excerpt_truncated) = if let Some(path) = &path {
        let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let report = path.extension().is_some_and(|ext| ext == "txt");
        let boundary = if report { 0 } else { session_log_start(&mut file, size, files) };
        let text = if report && size > DIAGNOSTIC_TAIL_BYTES {
            read_large_report(&mut file, size)
        } else {
            read_tail_lines_from(&mut file, size, DIAGNOSTIC_TAIL_BYTES, boundary)
        };
        (text.map_err(|e| e.to_string())?, size - boundary > DIAGNOSTIC_TAIL_BYTES)
    } else {
        (String::new(), false)
    };
    // Classify the game text alone. Add the disclosure after tail selection
    // so a long crash report, or a crash before the first log, cannot hide it.
    let patched_lwjgl = instance.and_then(|row| row.last_patched_lwjgl.clone());
    let mut excerpt = redact(&text);
    if let Some(build) = &patched_lwjgl {
        if !excerpt.is_empty() && !excerpt.ends_with('\n') {
            excerpt.push('\n');
        }
        excerpt.push_str(&build.disclosure());
    }
    Ok(Diagnosis {
        kind: classify(&text),
        log_path: path.map(|p| p.to_string_lossy().into_owned()),
        excerpt,
        excerpt_truncated,
        patched_lwjgl,
    })
}
const DIAGNOSTIC_TAIL_BYTES: u64 = 256 * 1024;

// A crash report starts with its description and stack trace. Leave some
// room for the end of the report, dropping incomplete records at both cuts
// before redaction. Use the same decoding as the regular log reader.
fn read_large_report(file: &mut std::fs::File, size: u64) -> io::Result<String> {
    let tail = DIAGNOSTIC_TAIL_BYTES / 4;
    let mut head = read_tail_lines(file, DIAGNOSTIC_TAIL_BYTES - tail, DIAGNOSTIC_TAIL_BYTES)?;
    head.truncate(head.rfind('\n').map_or(0, |i| i + 1));
    head.push_str("[...]\n");
    head.push_str(&read_tail_lines(file, size, tail)?);
    Ok(head)
}

/// Read at most `max_bytes` from the end of a file of `size` bytes. When that
/// window starts in the middle of a line, the fragment is dropped: it is not a
/// whole log record, and a credential cut at the window edge would no longer
/// match any redaction rule.
fn read_tail_lines(file: &mut std::fs::File, size: u64, max_bytes: u64) -> io::Result<String> {
    read_tail_lines_from(file, size, max_bytes, 0)
}

fn read_tail_lines_from(file: &mut std::fs::File, size: u64, max_bytes: u64, boundary: u64) -> io::Result<String> {
    // A new session starts a new record even if the previous writer left a partial line.
    let tail_bytes = (size - boundary).min(max_bytes);
    let start = size - tail_bytes;
    let mut partial_first_line = false;
    if start > boundary {
        // The tail starts in the middle of a line only when the byte before it
        // is not a newline. At an exact line boundary the first line is whole.
        let mut previous = [0u8; 1];
        file.seek(std::io::SeekFrom::Start(start - 1))?;
        file.read_exact(&mut previous)?;
        partial_first_line = previous[0] != b'\n';
    }
    file.seek(std::io::SeekFrom::Start(start))?;
    let mut bytes = Vec::with_capacity(tail_bytes as usize);
    file.take(tail_bytes).read_to_end(&mut bytes)?;
    if partial_first_line {
        match bytes.iter().position(|&byte| byte == b'\n') {
            Some(end) => {
                bytes.drain(..=end);
            }
            None => bytes.clear(),
        }
    }
    let code_page = crate::process_output::ansi_code_page();
    Ok(bytes.split_inclusive(|&byte| byte == b'\n')
        .map(|line| crate::process_output::decode_output(line, code_page)).collect())
}

const GAME_LOG_TAIL_BYTES: u64 = 2 * 1024 * 1024;
const GAME_LOG_MAX_LINES: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum GameLogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameLogLine {
    pub time: Option<String>,
    pub thread: Option<String>,
    pub level: GameLogLevel,
    pub message: String,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameLog {
    pub path: Option<String>,
    pub lines: Vec<GameLogLine>,
    pub truncated: bool,
    // The assistant takes a second, much shorter tail that can omit the header.
    #[serde(skip)]
    pub patched_lwjgl: Option<PatchedLwjgl>,
}

/// Split one log record header from its message. A continuation line (a stack
/// frame, `Caused by:`, or a bare `...`) has no header and is appended to the
/// previous record, so its level and timestamp stay those of the record.
fn game_log_record(line: &str) -> Option<(Option<String>, Option<String>, GameLogLevel, &str)> {
    let rest = line.strip_prefix('[')?;
    let (time, rest) = rest.split_once(']')?;
    let rest = rest.trim_start().strip_prefix('[')?;
    let (thread_level, message) = rest.split_once(']')?;
    let (thread, level) = thread_level.rsplit_once('/')?;
    let level = match level.trim().to_ascii_uppercase().as_str() {
        "ERROR" | "FATAL" => GameLogLevel::Error,
        "WARN" | "WARNING" => GameLogLevel::Warn,
        "INFO" => GameLogLevel::Info,
        "DEBUG" | "TRACE" => GameLogLevel::Debug,
        _ => GameLogLevel::Other,
    };
    let message = message.strip_prefix(':').unwrap_or(message).trim_start();
    Some((
        (!time.trim().is_empty()).then(|| time.trim().to_owned()),
        (!thread.trim().is_empty()).then(|| thread.trim().to_owned()),
        level,
        message,
    ))
}

fn parse_game_log<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<GameLogLine> {
    let mut records: Vec<GameLogLine> = Vec::new();
    for line in lines {
        if let Some((time, thread, level, message)) = game_log_record(line) {
            records.push(GameLogLine {
                time,
                thread,
                level,
                message: message.to_owned(),
            });
        } else if let Some(previous) = records.last_mut() {
            previous.message.push('\n');
            previous.message.push_str(line);
        } else if !line.is_empty() {
            records.push(GameLogLine {
                time: None,
                thread: None,
                level: GameLogLevel::Other,
                message: line.to_owned(),
            });
        }
    }
    for record in &mut records {
        record.message = redact(&record.message);
        // A thread can be named after anything, and the whole line is copied.
        for field in [&mut record.time, &mut record.thread].into_iter().flatten() {
            *field = redact(field);
        }
    }
    records
}

fn read_game_log_file(root: &Path, start: Option<SystemTime>, end: Option<SystemTime>, files: Option<&SessionFiles>) -> Result<GameLog, String> {
    let path = safe_join(root, "logs/latest.log")?;
    let size = match std::fs::symlink_metadata(&path) {
        Ok(metadata) if crate::resources::linked(&metadata) => {
            return Err("日志路径包含符号链接或目录联接，拒绝读取外部目标".into());
        }
        Ok(metadata) if metadata.is_file() => {
            if (start.is_some() || end.is_some())
                && !metadata.modified().is_ok_and(|time| current_file(&path, time, true, start, end, files))
            {
                return Ok(GameLog::default());
            }
            metadata.len()
        }
        Ok(_) => return Ok(GameLog::default()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(GameLog::default()),
        Err(error) => return Err(error.to_string()),
    };
    let mut file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
    // A partial first line is not a log record and must not become a synthetic
    // first entry.
    let boundary = session_log_start(&mut file, size, files);
    let text = read_tail_lines_from(&mut file, size, GAME_LOG_TAIL_BYTES, boundary)
        .map_err(|error| error.to_string())?;
    let mut lines: Vec<&str> = text.lines().collect();
    let mut truncated = size - boundary > GAME_LOG_TAIL_BYTES;
    if lines.len() > GAME_LOG_MAX_LINES {
        let extra = lines.len() - GAME_LOG_MAX_LINES;
        lines.drain(..extra);
        truncated = true;
    }
    Ok(GameLog {
        path: Some(path.to_string_lossy().into_owned()),
        lines: parse_game_log(lines),
        truncated,
        patched_lwjgl: None,
    })
}

pub(crate) fn read_game_log_inner(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
) -> Result<GameLog, String> {
    // Resolve the directory with the same rules as diagnose_instance: a
    // registered instance controls its own directory, and a version-only
    // caller still resolves to that version's instance.
    let data = state.snapshot()?;
    let instance = crate::minecraft::target_instance(&data, version_id, instance_id)?;
    let root = crate::minecraft::game_directory(&data.config, version_id, instance)?;
    let patched = instance.and_then(|row| row.last_patched_lwjgl.as_ref());
    let start = instance.and_then(launch_time);
    let files = instance.and_then(|row| data.session_files.get(&row.id));
    let mut log = read_game_log_file(&root, start, next_shared_launch(&data, instance), files)?;
    // latest.log belongs to Minecraft. Keep the header in the launcher's
    // view and copied log, including when Minecraft never opened that file.
    if let Some(build) = patched {
        log.patched_lwjgl = Some(build.clone());
        log.lines.insert(0, GameLogLine {
            time: None,
            thread: None,
            level: GameLogLevel::Info,
            message: build.disclosure(),
        });
    }
    Ok(log)
}

#[tauri::command]
pub async fn read_game_log(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> AppResult<GameLog> {
    let state = state.inner().clone();
    let result = tokio::task::spawn_blocking(move || {
        read_game_log_inner(state.as_ref(), &version_id, instance_id.as_deref())
    })
    .await
    .map_err(|error| expected(error.to_string()))?;
    result.map_err(expected)
}

#[tauri::command]
pub fn export_diagnostics(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    review_hash: String,
    output_path: String,
) -> crate::errors::AppResult<String> {
    let output_path = crate::storage::display_profile_path(&grants.consume(PathUse::Diagnostics, &output_path, &window)?);
    let report = diagnostic_export_text(&state, &version_id, instance_id.as_deref(), &review_hash,
        &chrono::Utc::now().to_rfc3339())?;
    write_diagnostics_file(Path::new(&output_path), report.as_bytes())?;
    Ok(output_path)
}

/// The exported report text, in the interface language, from a redacted excerpt.
fn diagnostic_export_text(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    review_hash: &str,
    generated_at: &str,
) -> AppResult<String> {
    let current = reviewed_diagnosis(state, version_id, instance_id)?;
    if current.review_hash != review_hash {
        return Err(crate::errors::AppError::new("diagnostics.changed"));
    }
    // Render this exact checked value, even if more lines arrive during export.
    let diagnosis = current.diagnosis;
    Ok(render_diagnostic_report_for_locale(
        diagnosis.kind,
        interface_locale(&state.snapshot()?.config),
        version_id,
        instance_id,
        &diagnosis.excerpt,
        generated_at,
    ))
}
fn diagnostic_locale_by_code(locale: &str) -> &'static serde_json::Value {
    static REPORT_LOCALES: std::sync::LazyLock<[serde_json::Value; 7]> = std::sync::LazyLock::new(|| {
        [
            include_str!("../../src/i18n/locales/zh-CN/library.json"),
            include_str!("../../src/i18n/locales/zh-TW/library.json"),
            include_str!("../../src/i18n/locales/en-US/library.json"),
            include_str!("../../src/i18n/locales/ja-JP/library.json"),
            include_str!("../../src/i18n/locales/ko-KR/library.json"),
            include_str!("../../src/i18n/locales/ru-RU/library.json"),
            include_str!("../../src/i18n/locales/es-ES/library.json"),
        ]
        .map(|raw| serde_json::from_str(raw).expect("bundled library locale is valid JSON"))
    });
    let index = SUPPORTED_REPORT_LOCALES
        .iter()
        .position(|candidate| *candidate == locale)
        .unwrap_or(2);
    &REPORT_LOCALES[index]
}

fn diagnostic_translation_for_locale(locale: &str, keys: &[&str]) -> Option<&'static str> {
    fn lookup(locale: &str, keys: &[&str]) -> Option<&'static str> {
        keys.iter()
            .try_fold(diagnostic_locale_by_code(locale), |value, key| value.get(key))?
            .as_str()
    }
    lookup(locale, keys).or_else(|| lookup("en-US", keys))
}

#[cfg(test)]
fn render_diagnostic_report(
    kind: DiagnosisKind,
    zh: bool,
    version_id: &str,
    instance_id: Option<&str>,
    excerpt: &str,
    now: &str,
) -> String {
    render_diagnostic_report_for_locale(
        kind,
        if zh { "zh-CN" } else { "en-US" },
        version_id,
        instance_id,
        excerpt,
        now,
    )
}

fn render_diagnostic_report_for_locale(
    kind: DiagnosisKind,
    locale: &str,
    version_id: &str,
    instance_id: Option<&str>,
    excerpt: &str,
    now: &str,
) -> String {
    let label = |key| {
        diagnostic_translation_for_locale(locale, &["diagnosticReport", key])
            .expect("required diagnostic report label")
    };
    let diagnosis = |key| diagnostic_translation_for_locale(locale, &["diagnosis", kind.locale_key(), key]);
    let separator = if matches!(locale, "zh-CN" | "zh-TW" | "ja-JP") {
        "："
    } else {
        ": "
    };
    let title = diagnosis("title").expect("required diagnosis title");
    let reason = diagnosis("reason").expect("required diagnosis reason");
    let mut suggestions = diagnosis("firstSuggestion").expect("required diagnosis suggestion").to_owned();
    if let Some(second) = diagnosis("secondSuggestion") {
        suggestions.push('\n');
        suggestions.push_str(second);
    }
    let instance = instance_id.unwrap_or_else(|| label("noInstance"));
    format!(
        "Voxelight Launcher {} {}\n{}{separator}{now}\n{}{separator}{version_id}\n{}{separator}{instance}\n{}{separator}{title}\n{}{separator}{reason}\n{}{}\n{suggestions}\n\n{}{}\n{excerpt}\n",
        env!("CARGO_PKG_VERSION"),
        label("title"),
        label("time"),
        label("version"),
        label("instance"),
        label("conclusion"),
        label("reason"),
        label("suggestions"),
        separator.trim_end(),
        label("excerpt"),
        separator.trim_end(),
    )
}

fn write_diagnostics_file(destination: &Path, report: &[u8]) -> Result<(), String> {
    if !destination.is_absolute()
        || !destination.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    {
        return Err("请选择绝对路径的 .txt 诊断报告文件".into());
    }
    crate::path_grants::write_new_export(destination, |file| file.write_all(report))
        .map_err(|error| if error.kind() == io::ErrorKind::AlreadyExists {
            "报告文件已存在，请选择新文件名以保留原文件".to_owned()
        } else { error.to_string() })
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn a_game_folder_on_a_missing_drive_is_reported_as_such() {
        let letter = (b'D'..=b'Z').rev().map(char::from)
            .find(|letter| !std::path::Path::new(&format!("{letter}:\\")).exists())
            .expect("a free drive letter");
        let folder = format!("{letter}:\\games\\versions\\1.20.1");
        let error = crate::errors::expected(super::canonical_game_directory(std::path::Path::new(&folder)).unwrap_err());
        assert_eq!(error.code, "gameFolder.unavailable");
        assert_eq!(error.params["reason"], "driveMissing");
    }

    #[test]
    fn java_environment_removes_launcher_and_private_values_only() {
        for name in [
            "Voxelight_test", "MyToken", "SECRET", "db_password", "App_Api_Key", "access_key",
            "STRIPE_SECRET_KEY", "GITHUB_TOKEN_X", "AWS_SESSION_TOKEN", "AWS_REGION",
            "AZURE_CLIENT_ID", "GOOGLE_APPLICATION_CREDENTIALS", "GH_HOST", "GITHUB_TOKEN",
            "GITLAB_TOKEN", "NPM_TOKEN", "CARGO_REGISTRY_TOKEN", "DOCKER_CONFIG",
            "SSH_AUTH_SOCK", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "DEEPSEEK_API_KEY",
            "MY_PASSWD", "DB_PASSPHRASE", "APP_APIKEY", "PRIVATE_KEY_PATH", "AUTH_HEADER",
            "CREDENTIAL_STORE", "TOKENIZER",
        ] {
            assert!(private_java_variable(name, "synthetic-value"), "{name}");
        }
        assert!(private_java_variable(
            "DATABASE_URL",
            "postgres://app:secret@db.example.invalid/app"
        ));
        assert!(!private_java_variable(
            "SLACK_WEBHOOK_URL",
            "https://hooks.example.invalid/services/T/B/X?token=fixture"
        ));
        assert!(private_java_variable(
            "SLACK_WEBHOOK_URL",
            "https://user:secret@hooks.example.invalid/services/T/B/X"
        ));
        assert!(private_java_variable("SOME_ENDPOINT", "https://token@example.invalid/api"));
        assert!(private_java_variable("SOME_ENDPOINT", "https://:secret@example.invalid/api"));
        for name in ["https_proxy", "HTTP_PROXY", "All_Proxy", "proxy"] {
            assert!(private_java_variable(name, "http://name@example.org:3128"));
            assert!(private_java_variable(name, "name:pass@example.org:3128"));
            assert!(!private_java_variable(name, "http://example.org/path@host"));
        }
        for name in ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "PATH", "OTHER"] {
            assert!(!private_java_variable(name, "http://example.org/path@host"));
        }
        for (name, value) in [
            ("PATH", r"C:\Windows\System32;C:\Program Files\Java\bin"),
            ("JAVA_HOME", r"C:\Program Files\Java\jdk-21"),
            ("APPDATA", r"C:\Users\Test\AppData\Roaming"),
            ("TEMP", r"C:\Users\Test\AppData\Local\Temp"),
            ("SystemRoot", r"C:\Windows"),
        ] {
            assert!(!private_java_variable(name, value), "{name}");
        }
        let source = crate::storage::executable_source(include_str!("minecraft.rs"));
        for entry in ["fn java_probe_command(", "async fn launch_prepared("] {
            let function = source.split_once(entry).unwrap().1.split_once("\n}").unwrap().0;
            assert!(function.contains("restrict_java_environment(&mut command)"));
        }
    }

    const DIAGNOSIS_REPORTS: [(super::DiagnosisKind, &str); 7] = [
        (super::DiagnosisKind::Memory, "memory"),
        (super::DiagnosisKind::Java, "java"),
        (super::DiagnosisKind::Mods, "mods"),
        (super::DiagnosisKind::Graphics, "graphics"),
        (super::DiagnosisKind::Directory, "directory"),
        (super::DiagnosisKind::Unknown, "unknown"),
        (super::DiagnosisKind::Empty, "empty"),
    ];

    #[test]
    fn diagnostic_report_preserves_legacy_chinese_wording_for_every_kind() {
        let snapshots: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/diagnostic-report-zh-legacy.json"
        )).unwrap();
        for (kind, key) in DIAGNOSIS_REPORTS {
            let expected = snapshots[key].as_str().unwrap()
                .replace("{PACKAGE_VERSION}", env!("CARGO_PKG_VERSION"));
            let report = super::render_diagnostic_report(
                kind, true, "fixture-version", Some("fixture-instance"), "fixture-excerpt", "fixture-time",
            );
            assert_eq!(report.replace("实例：fixture-instance\n", "实例：Some(\"fixture-instance\")\n"), expected, "{key}");
        }
    }

    #[test]
    fn diagnostic_report_locale_keys_cover_every_kind_without_relying_on_fallback() {
        for code in super::SUPPORTED_REPORT_LOCALES {
            let locale = super::diagnostic_locale_by_code(code);
            let translated = |value: &serde_json::Value| value.as_str().is_some_and(|s| !s.trim().is_empty());
            for key in ["title", "time", "version", "instance", "noInstance", "conclusion",
                        "reason", "suggestions", "excerpt"] {
                assert!(translated(&locale["diagnosticReport"][key]), "{code}/{key}");
            }
            for (kind, key) in DIAGNOSIS_REPORTS {
                assert_eq!(kind.locale_key(), key);
                for field in ["title", "reason", "firstSuggestion"] {
                    assert!(translated(&locale["diagnosis"][key][field]), "{code}/{key}/{field}");
                }
                assert_eq!(translated(&locale["diagnosis"][key]["secondSuggestion"]), key != "empty");
            }
        }
    }

    #[test]
    fn diagnostic_report_english_includes_plain_instance_and_keeps_excerpt_redacted() {
        let excerpt = super::redact("access_token=fixture-credential");
        let report = super::render_diagnostic_report(
            super::DiagnosisKind::Memory, false, "1.21.1", Some("fixture-instance"), &excerpt, "fixture-time",
        );
        assert!(report.contains("Diagnostic report"), "{report}");
        assert!(report.contains("Time: fixture-time\nGame version: 1.21.1\nInstance: fixture-instance\n"));
        assert!(report.contains("Conclusion: Out of memory\n"));
        assert!(report.contains("access_token=[已隐藏]"));
        assert!(!report.contains("fixture-credential"));
    }

    #[test]
    fn a_version_only_log_and_diagnosis_use_the_instance_isolation() {
        let holder = crate::instances::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        )
        .unwrap();
        let root = holder.path().join("game");
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(root.join("logs/latest.log"), b"[12:00:00] [main/INFO]: shared directory\n").unwrap();
        std::fs::create_dir_all(root.join("crash-reports")).unwrap();
        std::fs::write(root.join("crash-reports/crash.txt"), b"shared crash\n").unwrap();
        std::fs::create_dir_all(root.join("versions/v/logs")).unwrap();
        std::fs::write(root.join("versions/v/logs/latest.log"), b"[12:00:00] [main/INFO]: instance directory\n").unwrap();
        let mut config = crate::models::Config {
            game_directory: root.to_string_lossy().into_owned(),
            ..crate::models::Config::default()
        };
        config.normalize_game_folders();
        let state = crate::storage::LauncherState::test_fixture(
            holder.path().join("data"),
            crate::models::Persisted {
                config,
                instances: vec![crate::models::Instance {
                    id: "v".into(),
                    name: "Shared V".into(),
                    version_id: "v".into(),
                    game_directory: root.to_string_lossy().into_owned(),
                    game_folder: root.to_string_lossy().into_owned(),
                    kind: "version".into(),
                    isolated: false,
                    ..Default::default()
                }],
                ..Default::default()
            },
            crate::storage::test_client(),
        );
        let log = super::read_game_log_inner(&state, "v", None).unwrap();
        let text: String = log
            .lines
            .iter()
            .map(|line| line.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("shared directory"), "{text}");
        assert!(!text.contains("instance directory"), "{text}");
        let diagnosis = super::diagnose_instance_inner(&state, "v".into(), None).unwrap();
        assert!(diagnosis.excerpt.contains("shared crash"), "{}", diagnosis.excerpt);
    }

    #[test]
    fn diagnostic_report_missing_instance_has_a_localized_label() {
        for (zh, label) in [(true, "实例：无实例"), (false, "Instance: No instance")] {
            let report = super::render_diagnostic_report(
                super::DiagnosisKind::Empty, zh, "fixture-version", None, "", "fixture-time",
            );
            assert!(report.lines().any(|line| line == label), "{report}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn r4_configured_junction_resolves_before_validation_of_instance_children() {
        struct Junction(std::path::PathBuf);
        impl Drop for Junction {
            fn drop(&mut self) { let _ = std::fs::remove_dir(&self.0); }
        }
        let owned = crate::instances::StagingDirectory::create(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/game-path-tests")
                .join(uuid::Uuid::new_v4().to_string())
        ).unwrap();
        let physical = owned.path().join("physical");
        let alias = owned.path().join("alias");
        std::fs::create_dir(&physical).unwrap();
        let junction = |alias: &std::path::Path, target: &std::path::Path| {
            let output = std::process::Command::new("cmd.exe")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(alias.to_string_lossy().replace('/', r"\"))
                .arg(target.to_string_lossy().replace('/', r"\")).output().unwrap();
            assert!(output.status.success(), "{output:?}");
            Junction(alias.to_owned())
        };
        let _root_junction = junction(&alias, &physical);
        let root = alias.join("games");
        let config = crate::models::Config {
            game_directory: root.display().to_string(), version_isolation: true, ..Default::default()
        };
        let version = crate::minecraft::game_directory(&config, "1.20.1", None).unwrap();
        assert_eq!(version, physical.join("games/versions/1.20.1"));
        let game = root.join("instances/game");
        let instance = crate::models::Instance {
            id: "game".into(), game_directory: game.display().to_string(),
            version_id: "1.20.1".into(), ..Default::default()
        };
        let resolved = crate::minecraft::game_directory(&config, "1.20.1", Some(&instance)).unwrap();
        assert_eq!(resolved, physical.join("games/instances/game"));
        std::fs::create_dir_all(resolved.parent().unwrap()).unwrap();
        let _child_junction = junction(&resolved, &physical);
        assert!(crate::minecraft::game_directory(&config, "1.20.1", Some(&instance)).is_err(),
            "links below the approved root must remain forbidden");
    }
    use super::*;
    use chrono::TimeZone;

    struct GameLogFixture {
        root: PathBuf,
        state: LauncherState,
        game: PathBuf,
    }

    impl GameLogFixture {
        fn new(contents: Option<&[u8]>) -> Self {
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/game-log-tests")
                .join(uuid::Uuid::new_v4().to_string());
            let data = root.join("data");
            let game = root.join("game");
            std::fs::create_dir_all(&data).unwrap();
            std::fs::create_dir_all(game.join("logs")).unwrap();
            if let Some(contents) = contents {
                std::fs::write(game.join("logs/latest.log"), contents).unwrap();
            }
            let state = LauncherState::test_fixture(
                data,
                crate::models::Persisted::default(),
                crate::storage::test_client(),
            );
            state.update(|profile| {
                profile.config.game_directory = game.display().to_string();
                profile.config.version_isolation = false;
                Ok(())
            }).unwrap();
            Self { root, state, game }
        }

        fn read(&self) -> Result<GameLog, String> {
            read_game_log_inner(&self.state, "1.21.1", None)
        }

        fn cleanup(self) {
            drop(self.state);
            let _ = std::fs::remove_dir_all(self.root);
        }
    }

    const PATCH_HASH: &str = "c6e89cb7f1f3cd341165755d3ad03d611282bfb8acc7686854780a6944f6e149";
    const PATCH_LINE: &str = concat!(
        "Using Voxelight patched lwjgl.dll (LWJGL 3.3.3, SHA-256 ",
        "c6e89cb7f1f3cd341165755d3ad03d611282bfb8acc7686854780a6944f6e149). ",
        "Source: https://github.com/L1angYun/Voxelight_Launcher/tree/main/third-party/lwjgl",
    );

    fn patched_session(contents: Option<&[u8]>) -> GameLogFixture {
        let fixture = GameLogFixture::new(contents);
        fixture.state.update(|data| {
            data.instances.push(serde_json::from_value(serde_json::json!({
                "id": "pack", "versionId": "1.21.1", "kind": "version",
                "gameDirectory": fixture.game, "gameFolder": fixture.game,
                "lastPlayed": (chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
                "lastPatchedLwjgl": {"version": "3.3.3", "sha256": PATCH_HASH},
            })).unwrap());
            Ok(())
        }).unwrap();
        fixture
    }

    #[test]
    fn follow_appended_startup_ignores_prior_graphics_marker() {
        let old = "[main/INFO]: LWJGL Version: 3.1.6\n";
        let fixture = GameLogFixture::new(Some(old.as_bytes()));
        let before = latest_stamp(&fixture.game);
        let path = fixture.game.join("logs/latest.log");
        let startup = format!("{old}[main/INFO]: Starting\n");
        std::fs::write(&path, &startup).unwrap();
        let stale = logged_graphics_start(&fixture.game, before.as_ref());
        std::fs::write(&path, format!("{startup}[main/INFO]: Backend library: LWJGL\n")).unwrap();
        let current = logged_graphics_start(&fixture.game, before.as_ref());
        std::fs::write(&path, "incomplete").unwrap();
        let partial = latest_stamp(&fixture.game);
        std::fs::write(&path, "incomplete[main/INFO]: LWJGL Version: 3.1.6\n").unwrap();
        let first = logged_graphics_start(&fixture.game, partial.as_ref());
        fixture.cleanup();
        assert!(!stale && current);
        assert!(first, "the first appended graphics marker is current even after a partial line");
    }

    #[test]
    fn graphics_evidence_must_come_from_the_new_launch() {
        let fixture = GameLogFixture::new(Some(b"[main/INFO]: LWJGL Version: 3.1.6"));
        let before = latest_stamp(&fixture.game);
        assert!(!logged_graphics_start(&fixture.game, before.as_ref()));
        std::fs::write(fixture.game.join("logs/latest.log"), "[main/INFO]: Backend library: LWJGL").unwrap();
        assert!(logged_graphics_start(&fixture.game, before.as_ref()));
        fixture.cleanup();
    }

    #[test]
    fn patched_lwjgl_running_record_round_trips_and_legacy_records_stay_unchanged() {
        let mut saved = serde_json::json!({
            "gameId": "test", "pid": 12, "versionId": "pack", "instanceId": "pack",
            "gameDirectory": "C:/game", "startedAt": "2026-12-01T03:00:00Z"
        });
        let read = |record| serde_json::to_value(serde_json::from_value::<RunningGame>(record).unwrap()).unwrap();
        assert_eq!(read(saved.clone()), saved);
        // A later launcher build still reports the hash of the build that actually ran.
        saved["patchedLwjgl"] = serde_json::json!({"version": "3.3.3", "sha256": "a".repeat(64)});
        assert_eq!(read(saved.clone()), saved);
    }

    #[test]
    fn patched_lwjgl_invalid_record_metadata_cannot_inject_report_lines() {
        for (version, hash) in [("3.3.3\nforged", PATCH_HASH), ("3.3.3", "bad\nhash")] {
            let game: RunningGame = serde_json::from_value(serde_json::json!({
                "gameId": "test", "pid": 12, "versionId": "pack", "instanceId": "pack",
                "gameDirectory": "C:/game", "startedAt": "2026-12-01T03:00:00Z",
                "patchedLwjgl": {"version": version, "sha256": hash},
            })).unwrap();
            assert!(serde_json::to_value(game).unwrap().get("patchedLwjgl").is_none());
        }
    }

    #[test]
    fn patched_lwjgl_game_log_header_does_not_edit_minecrafts_log() {
        let original = b"[09:00] [main/INFO]: starting\n";
        let fixture = patched_session(Some(original));
        let log = fixture.read().unwrap();
        let after = std::fs::read(fixture.game.join("logs/latest.log")).unwrap();
        fixture.cleanup();
        assert_eq!(after, original);
        assert_eq!(log.lines[0].message, PATCH_LINE);
        assert_eq!(log.lines[0].level, GameLogLevel::Info);
        assert_eq!(log.lines[1].message, "starting");
        assert_eq!(log.lines.len(), 2);
    }

    #[test]
    fn patched_lwjgl_header_does_not_label_a_previous_sessions_log() {
        let fixture = patched_session(Some(b"before this launch"));
        std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
            .set_modified((chrono::Utc::now() - chrono::Duration::minutes(2)).into()).unwrap();
        let log = fixture.read().unwrap();
        fixture.cleanup();
        assert!(log.path.is_none());
        assert_eq!(log.lines.len(), 1);
        assert_eq!(log.lines[0].message, PATCH_LINE);
    }

    #[test]
    fn patched_lwjgl_disclosure_is_scoped_to_its_session_in_a_shared_directory() {
        let fixture = patched_session(Some(b"after another instance started"));
        let reports = fixture.game.join("crash-reports");
        std::fs::create_dir(&reports).unwrap();
        std::fs::write(reports.join("first.txt"), "OutOfMemoryError").unwrap();
        std::fs::File::options().write(true).open(reports.join("first.txt")).unwrap()
            .set_modified((chrono::Utc::now() - chrono::Duration::seconds(45)).into()).unwrap();
        std::fs::write(reports.join("second.txt"), "ModResolutionException").unwrap();
        fixture.state.update(|data| {
            data.instances.push(crate::models::Instance {
                id: "other".into(), version_id: "other".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(),
                last_played: Some((chrono::Utc::now() - chrono::Duration::seconds(30)).to_rfc3339()),
                ..Default::default()
            });
            Ok(())
        }).unwrap();
        let log = fixture.read().unwrap();
        let first = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
        let second = diagnostic_export_text(&fixture.state, "other", Some("other"), &reviewed_diagnosis(&fixture.state, "other", Some("other")).unwrap().review_hash, "now").unwrap();
        fixture.cleanup();
        assert!(first.contains("OutOfMemoryError") && !first.contains("ModResolutionException"));
        assert!(second.contains("ModResolutionException") && !second.contains(PATCH_LINE));
        assert!(first.contains(PATCH_LINE));
        assert!(log.path.is_none());
        assert_eq!(log.lines[0].message, PATCH_LINE);
    }

    #[test]
    fn repeated_shared_launch_does_not_move_the_first_sessions_boundary() {
        let fixture = patched_session(Some(b"other game log"));
        let reports = fixture.game.join("crash-reports");
        std::fs::create_dir(&reports).unwrap();
        let crash = reports.join("other.txt");
        std::fs::write(&crash, "ModResolutionException").unwrap();
        let now = chrono::Utc::now();
        let at = |seconds| now - chrono::Duration::seconds(seconds);
        for file in [crash, fixture.game.join("logs/latest.log")] {
            std::fs::File::options().write(true).open(file).unwrap().set_modified(at(20).into()).unwrap();
        }
        fixture.state.update(|data| {
            data.instances.push(Instance {
                id: "other".into(), version_id: "other".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(),
                ..Default::default()
            });
            Ok(())
        }).unwrap();
        // The launched path can be canonicalized through a junction, while
        // both registered instances still refer to the same configured path.
        let resolved = fixture.root.join("resolved-game");
        let mut other = RunningGame::new("g", 1, "other", Some("other".into()), &resolved, &fixture.game);
        for seconds in [30, 10] {
            other.started_at = at(seconds).to_rfc3339();
            save_launch_history(&fixture.state, &other, LaunchFiles::default()).unwrap();
        }
        // Reopen the saved session history as a later diagnosis would.
        let profile = fixture.state.data_dir.clone();
        let saved = serde_json::from_slice(&std::fs::read(profile.join("state.json")).unwrap()).unwrap();
        drop(fixture.state);
        let state = LauncherState::test_fixture(profile, saved, crate::storage::test_client());
        let diagnosis = diagnose_instance_inner(&state, "1.21.1".into(), Some("pack".into())).unwrap();
        let report = diagnostic_export_text(&state, "1.21.1", Some("pack"), &reviewed_diagnosis(&state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
        let log = read_game_log_inner(&state, "1.21.1", Some("pack")).unwrap();
        drop(state);
        std::fs::remove_dir_all(fixture.root).unwrap();
        assert_eq!(diagnosis.excerpt, PATCH_LINE);
        assert!(report.contains(PATCH_LINE) && !report.contains("ModResolutionException"));
        assert!(log.path.is_none());
        assert_eq!(log.lines.len(), 1);
    }

    #[test]
    fn first_launch_after_upgrade_preserves_a_known_shared_boundary() {
        let fixture = patched_session(Some(b"other game log"));
        let now = chrono::Utc::now();
        std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
            .set_modified((now - chrono::Duration::seconds(20)).into()).unwrap();
        fixture.state.update(|data| {
            data.instances.push(Instance {
                id: "other".into(), version_id: "other".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(),
                last_played: Some((now - chrono::Duration::seconds(30)).to_rfc3339()),
                ..Default::default()
            });
            Ok(())
        }).unwrap();
        assert!(fixture.read().unwrap().path.is_none());
        let other = RunningGame::new("g", 1, "other", Some("other".into()), &fixture.game, &fixture.game);
        save_launch_history(&fixture.state, &other, LaunchFiles::default()).unwrap();
        let log = fixture.read().unwrap();
        fixture.cleanup();
        assert!(log.path.is_none());
    }

    #[test]
    fn patched_lwjgl_diagnosis_discloses_build_without_changing_classification_or_redaction() {
        let fixture = patched_session(Some(b"OutOfMemoryError\naccess_token=example-secret\n"));
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        fixture.cleanup();
        assert_eq!(diagnosis.kind, DiagnosisKind::Memory);
        assert!(!diagnosis.excerpt.contains("example-secret"));
        assert!(diagnosis.excerpt.lines().any(|line| line == PATCH_LINE));
        assert_eq!(serde_json::to_value(diagnosis).unwrap()["patchedLwjgl"],
            serde_json::json!({"version": "3.3.3", "sha256": PATCH_HASH}));
    }

    #[test]
    fn patched_lwjgl_crash_report_export_keeps_disclosure_when_tail_is_truncated() {
        let fixture = patched_session(None);
        let reports = fixture.game.join("crash-reports");
        std::fs::create_dir(&reports).unwrap();
        let crash = format!("{}\nModResolutionException\n", "x".repeat(DIAGNOSTIC_TAIL_BYTES as usize));
        std::fs::write(reports.join("crash.txt"), crash).unwrap();
        let report = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
        fixture.cleanup();
        assert!(report.contains("ModResolutionException"));
        assert_eq!(report.lines().filter(|line| *line == PATCH_LINE).count(), 1);
    }

    #[test]
    fn patched_lwjgl_early_crash_has_disclosure_even_before_the_first_log_file() {
        let fixture = patched_session(None);
        let log = fixture.read().unwrap();
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        let report = diagnostic_export_text(&fixture.state, "1.21.1", None, &reviewed_diagnosis(&fixture.state, "1.21.1", None).unwrap().review_hash, "now").unwrap();
        fixture.cleanup();
        assert_eq!(diagnosis.kind, DiagnosisKind::Empty);
        assert_eq!(diagnosis.excerpt, PATCH_LINE);
        assert!(report.contains(PATCH_LINE));
        assert_eq!(log.lines[0].message, PATCH_LINE);
    }

    #[test]
    fn h1_report_inventory_handles_both_rounding_directions() {
        let fixture = patched_session(None);
        let reports = fixture.game.join("crash-reports");
        std::fs::create_dir_all(&reports).unwrap();
        let write = |name: &str, second: i64| {
            let path = reports.join(name);
            std::fs::write(&path, name).unwrap();
            std::fs::File::options().write(true).open(path).unwrap()
                .set_modified(chrono::Utc.timestamp_opt(second, 0).unwrap().into()).unwrap();
        };
        fixture.state.update(|data| {
            data.instances.push(Instance {
                id: "earlier".into(), version_id: "earlier".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(),
                last_played: Some(chrono::Utc.timestamp_opt(1_699_999_990, 0).unwrap().to_rfc3339()),
                ..Default::default()
            });
            Ok(())
        }).unwrap();
        write("old.txt", 1_700_000_002);
        let mut game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
        game.started_at = chrono::Utc.timestamp_millis_opt(1_700_000_001_400).unwrap().to_rfc3339();
        let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        let files = LaunchFiles::capture(&fixture.game, start.into());
        save_launch_history(&fixture.state, &game, files).unwrap();
        let diagnose = || diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap().excerpt;
        let before = diagnose();
        write("current.txt", 1_700_000_001);
        let after = diagnose();
        let earlier = diagnose_instance_inner(&fixture.state, "earlier".into(), Some("earlier".into())).unwrap();
        fixture.cleanup();
        assert_eq!((before.as_str(), after.as_str()), ("", "current.txt"));
        assert_eq!(earlier.excerpt, "old.txt");
    }

    #[test]
    fn follow_same_stamp_rewrite_with_long_common_suffix_is_current() {
        let fixture = patched_session(Some(b""));
        let latest = fixture.game.join("logs/latest.log");
        let report = fixture.game.join("crash-reports/reused.txt");
        std::fs::create_dir_all(report.parent().unwrap()).unwrap();
        let game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
        let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        let write = |path: &Path, message: &str| {
            std::fs::write(path, format!("{message}\n{}", "same stack\n".repeat(500))).unwrap();
            std::fs::File::options().write(true).open(path).unwrap().set_modified(start.into()).unwrap();
        };
        write(&latest, "old log");
        write(&report, "old report");
        let files = LaunchFiles::capture(&fixture.game, start.into());
        save_launch_history(&fixture.state, &game, files).unwrap();
        write(&latest, "new log");
        write(&report, "new report");
        let log = fixture.read().unwrap();
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        fixture.cleanup();
        let first = log.lines.first().and_then(|line| line.message.lines().next());
        assert_eq!((first, diagnosis.excerpt.lines().next()), (Some("new log"), Some("new report")));
    }

    #[test]
    fn aurora_appended_log_starts_with_the_current_launch() {
        let old = "EntrypointException: Aurora from an earlier session\n";
        let fixture = patched_session(Some(old.as_bytes()));
        let game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
        let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        let files = LaunchFiles::capture(&fixture.game, start.into());
        save_launch_history(&fixture.state, &game, files).unwrap();
        let log = fixture.game.join("logs/latest.log");
        let current = "GLFW error 65542: OpenGL unavailable";
        std::fs::write(&log, format!("{old}{current}")).unwrap();
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        let view = fixture.read().unwrap();
        std::fs::write(&log, "A rotated file has a different start\nOutOfMemoryError: Aurora").unwrap();
        let rotated = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        fixture.cleanup();
        assert_eq!(diagnosis.kind, DiagnosisKind::Graphics);
        assert_eq!(diagnosis.excerpt.trim(), current);
        assert_eq!(view.lines.len(), 1);
        assert_eq!(view.lines[0].message, current);
        assert_eq!(rotated.kind, DiagnosisKind::Memory);
    }

    #[test]
    fn h1_rapid_fallback_ignores_unchanged_latest_log() {
        let fixture = patched_session(Some(b"previous patched launch"));
        let game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
        let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        let files = LaunchFiles::capture(&fixture.game, start.into());
        save_launch_history(&fixture.state, &game, files).unwrap();
        let stale = fixture.read().unwrap();
        fixture.state.update(|data| {
            let files = data.session_files.get_mut("pack").unwrap().before.as_mut().unwrap();
            files.latest.as_mut().unwrap().tail = None;
            Ok(())
        }).unwrap();
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        std::fs::write(fixture.game.join("logs/latest.log"), "current stock launch").unwrap();
        let current = fixture.read().unwrap();
        fixture.cleanup();
        assert!(stale.lines.is_empty() && diagnosis.excerpt.is_empty());
        assert_eq!(current.lines[0].message, "current stock launch");
    }

    #[test]
    fn original_fallback_does_not_present_the_previous_patched_log_as_its_own() {
        let fixture = patched_session(Some(b"previous patched launch"));
        let path = fixture.game.join("logs/latest.log");
        std::fs::File::options().write(true).open(&path).unwrap()
            .set_modified((chrono::Utc::now() - chrono::Duration::seconds(30)).into()).unwrap();
        assert_eq!(fixture.read().unwrap().lines[0].message, PATCH_LINE);
        let original = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
        save_launch_history(&fixture.state, &original, LaunchFiles::default()).unwrap();
        let stale = fixture.read().unwrap();
        std::fs::write(&path, "original launch").unwrap();
        let current = fixture.read().unwrap();
        fixture.cleanup();
        assert!(stale.path.is_none() && stale.lines.is_empty());
        assert_eq!(current.lines.len(), 1);
        assert_eq!(current.lines[0].message, "original launch");
    }

    #[test]
    fn diagnosis_skips_latest_log_written_before_the_session() {
        let fixture = GameLogFixture::new(Some(b"OutOfMemoryError"));
        let launch = chrono::Utc::now() - chrono::Duration::minutes(1);
        fixture.state.update(|data| {
            data.instances.push(crate::models::Instance {
                id: "pack".into(), version_id: "1.21.1".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(), last_played: Some(launch.to_rfc3339()),
                ..Default::default()
            });
            Ok(())
        }).unwrap();
        std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
            .set_modified((launch - chrono::Duration::seconds(3)).into()).unwrap();
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        let review = reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap();
        let report = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &review.review_hash, "now").unwrap();
        fixture.cleanup();
        assert_eq!(diagnosis.kind, DiagnosisKind::Empty);
        assert!(diagnosis.log_path.is_none() && diagnosis.excerpt.is_empty());
        assert!(!report.contains("OutOfMemoryError"));
    }

    #[test]
    fn diagnostic_export_never_includes_unreviewed_log_or_crash_content() {
        let fixture = GameLogFixture::new(Some(b"Reviewed log line"));
        let review = || reviewed_diagnosis(&fixture.state, "1.21.1", None).unwrap();
        let reviewed = review();
        let export = |hash: &str| diagnostic_export_text(&fixture.state, "1.21.1", None, hash, "now");
        assert!(export(&reviewed.review_hash).unwrap().contains("Reviewed log line"));
        std::fs::write(fixture.game.join("logs/latest.log"), "Reviewed log line\nUnreviewed log line").unwrap();
        assert_eq!(export(&reviewed.review_hash).unwrap_err().code, "diagnostics.changed");
        let updated = review();
        assert!(export(&updated.review_hash).unwrap().contains("Unreviewed log line"));
        let crashes = fixture.game.join("crash-reports");
        std::fs::create_dir(&crashes).unwrap();
        std::fs::write(crashes.join("new.txt"), "OutOfMemoryError: Unreviewed crash").unwrap();
        assert_eq!(export(&updated.review_hash).unwrap_err().code, "diagnostics.changed");
        let crash = review();
        assert!(export(&crash.review_hash).unwrap().contains("Unreviewed crash"));
        fixture.cleanup();
    }

    #[test]
    fn diagnosis_keeps_a_precise_crash_with_the_previous_shared_session() {
        let fixture = patched_session(Some(b"ModResolutionException"));
        let launch = chrono::Utc.timestamp_millis_opt(1_700_000_001_750).unwrap();
        fixture.state.update(|data| {
            data.instances[0].last_played = Some(launch.to_rfc3339());
            data.instances.push(Instance {
                id: "first".into(), version_id: "first".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(),
                last_played: Some((launch - chrono::Duration::seconds(10)).to_rfc3339()),
                ..Default::default()
            });
            Ok(())
        }).unwrap();
        let reports = fixture.game.join("crash-reports");
        std::fs::create_dir(&reports).unwrap();
        let crash = reports.join("first.txt");
        std::fs::write(&crash, "OutOfMemoryError").unwrap();
        std::fs::File::options().write(true).open(crash).unwrap()
            .set_modified((launch - chrono::Duration::milliseconds(1500)).into()).unwrap();
        let first = diagnose_instance_inner(&fixture.state, "first".into(), Some("first".into())).unwrap();
        let second = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
        fixture.cleanup();
        assert_eq!(first.kind, DiagnosisKind::Memory);
        assert!(!first.excerpt.contains(PATCH_LINE));
        assert_eq!(second.kind, DiagnosisKind::Mods);
        assert!(second.excerpt.contains(PATCH_LINE) && !second.excerpt.contains("OutOfMemoryError"));
    }

    #[test]
    fn diagnosis_uses_only_the_current_session_crash_report() {
        let fixture = GameLogFixture::new(Some(b"ModResolutionException"));
        let reports = fixture.game.join("crash-reports");
        std::fs::create_dir(&reports).unwrap();
        let crash = reports.join("crash.txt");
        std::fs::write(&crash, "OutOfMemoryError").unwrap();
        let previous_even = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let launch = previous_even + std::time::Duration::from_millis(400);
        let date = chrono::DateTime::<chrono::Utc>::from(launch).to_rfc3339();
        let set_time = |time| std::fs::File::options().write(true).open(&crash).unwrap().set_modified(time).unwrap();
        let diagnose = || diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap().kind;
        // Without launch history, allow only two seconds before latest.log.
        let latest = launch + ROUNDING;
        std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
            .set_modified(latest).unwrap();
        set_time(previous_even);
        assert_eq!(diagnose(), DiagnosisKind::Mods);
        set_time(latest - std::time::Duration::from_secs(3));
        assert_eq!(diagnose(), DiagnosisKind::Mods);
        set_time(latest - std::time::Duration::from_secs(2));
        assert_eq!(diagnose(), DiagnosisKind::Memory);
        fixture.state.update(|data| {
            data.instances.push(crate::models::Instance {
                id: "pack".into(), version_id: "1.21.1".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(), last_played: Some(date),
                ..Default::default()
            });
            data.instances.push(Instance {
                id: "earlier".into(), version_id: "earlier".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(),
                last_played: Some(chrono::Utc.timestamp_opt(1_699_999_990, 0).unwrap().to_rfc3339()),
                ..Default::default()
            });
            Ok(())
        }).unwrap();
        set_time(launch - std::time::Duration::from_secs(3));
        assert_eq!(diagnose(), DiagnosisKind::Mods);
        // Without a pre-launch inventory, a report at the preceding even second
        // can be the current crash rounded down from just after launch.
        set_time(previous_even);
        assert_eq!(diagnose(), DiagnosisKind::Memory);
        let earlier = diagnose_instance_inner(&fixture.state, "earlier".into(), Some("earlier".into())).unwrap();
        assert!(earlier.excerpt.is_empty());
        set_time(previous_even + std::time::Duration::from_millis(250));
        assert_eq!(diagnose(), DiagnosisKind::Mods);
        set_time(launch);
        assert_eq!(diagnose(), DiagnosisKind::Memory);
        set_time(previous_even + std::time::Duration::from_secs(2));
        assert_eq!(diagnose(), DiagnosisKind::Memory);
        fixture.cleanup();
    }

    #[test]
    fn game_log_parses_vanilla_loader_and_dated_record_shapes() {
        let fixture = GameLogFixture::new(Some(concat!(
            "[12:34:56] [Server thread/INFO]: Starting minecraft server version 1.21.1\n",
            "[12:34:56] [main/WARN] (Mod) risky option\n",
            "[23Nov2026 12:34:56.789] [Render thread/ERROR] [com.example.Mod/]: boom\n",
        ).as_bytes()));
        let log = fixture.read().unwrap();
        let path = log.path.as_deref().expect("existing log path");
        assert!(path.replace('\\', "/").ends_with("/logs/latest.log"), "{path}");
        assert!(Path::new(path).is_file(), "{path}");
        assert!(!log.truncated);
        assert_eq!(log.lines.len(), 3, "{:?}", log.lines);
        assert_eq!(log.lines[0].time.as_deref(), Some("12:34:56"));
        assert_eq!(log.lines[0].thread.as_deref(), Some("Server thread"));
        assert_eq!(log.lines[0].level, GameLogLevel::Info);
        assert_eq!(log.lines[0].message, "Starting minecraft server version 1.21.1");
        assert_eq!(log.lines[1].thread.as_deref(), Some("main"));
        assert_eq!(log.lines[1].level, GameLogLevel::Warn);
        assert_eq!(log.lines[1].message, "(Mod) risky option");
        assert_eq!(log.lines[2].time.as_deref(), Some("23Nov2026 12:34:56.789"));
        assert_eq!(log.lines[2].level, GameLogLevel::Error);
        assert_eq!(log.lines[2].message, "[com.example.Mod/]: boom");
        fixture.cleanup();
    }

    #[test]
    fn game_log_continuations_keep_the_previous_record_and_level() {
        let fixture = GameLogFixture::new(Some(concat!(
            "[12:34:56] [main/ERROR]: java.lang.RuntimeException: boom\n",
            "\tat net.minecraft.Foo.bar(Foo.java:1)\n",
            "Caused by: java.lang.IllegalStateException: bad\n",
            "[12:34:56] [main/INFO]: recovered\n",
        ).as_bytes()));
        let log = fixture.read().unwrap();
        assert_eq!(log.lines.len(), 2, "{:?}", log.lines);
        assert_eq!(log.lines[0].level, GameLogLevel::Error);
        assert_eq!(
            log.lines[0].message,
            "java.lang.RuntimeException: boom\n\tat net.minecraft.Foo.bar(Foo.java:1)\nCaused by: java.lang.IllegalStateException: bad",
        );
        assert_eq!(log.lines[1].message, "recovered");
        fixture.cleanup();
    }

    #[test]
    fn game_log_maps_fatal_to_error_and_trace_to_debug() {
        let fixture = GameLogFixture::new(Some(concat!(
            "[12:34:56] [main/FATAL]: fatal failure\n",
            "[12:34:56] [main/TRACE]: detailed trace\n",
            "[12:34:56] [main/DEBUG]: debug detail\n",
            "[12:34:56] [main/INFO]: ordinary\n",
        ).as_bytes()));
        let levels: Vec<_> = fixture.read().unwrap().lines.into_iter().map(|line| line.level).collect();
        assert_eq!(
            levels,
            [GameLogLevel::Error, GameLogLevel::Debug, GameLogLevel::Debug, GameLogLevel::Info],
        );
        fixture.cleanup();
    }

    #[test]
    fn game_log_redacts_credentials_in_every_message() {
        let fixture = GameLogFixture::new(Some(concat!(
            "[12:34:56] [main/INFO]: connecting access_token=fixture-secret-token now\n",
            "[12:34:56] [main/INFO]: open https://fixture-user:fixture-pass@example.invalid/path\n",
        ).as_bytes()));
        let log = fixture.read().unwrap();
        assert!(!log.lines[0].message.contains("fixture-secret-token"), "{:?}", log.lines);
        assert!(log.lines[0].message.contains("[已隐藏]"), "{:?}", log.lines);
        assert!(!log.lines[1].message.contains("fixture-user"), "{:?}", log.lines);
        assert!(!log.lines[1].message.contains("fixture-pass"), "{:?}", log.lines);
        assert!(log.lines[1].message.contains("example.invalid/path"), "{:?}", log.lines);
        fixture.cleanup();
    }

    #[test]
    fn game_log_redacts_the_header_fields_that_are_copied_with_a_line() {
        let fixture = GameLogFixture::new(Some(
            b"[12:34:56] [worker access_token=fixture-thread-token/INFO]: ready\n",
        ));
        let log = fixture.read().unwrap();
        let thread = log.lines[0].thread.as_deref().unwrap();
        assert!(thread.starts_with("worker") && !thread.contains("fixture-thread-token"), "{thread}");
        assert_eq!(log.lines[0].time.as_deref(), Some("12:34:56"));
        fixture.cleanup();
    }

    #[test]
    fn game_log_reads_only_the_last_two_mebibytes() {
        let mut content = String::new();
        while content.len() <= 2 * 1024 * 1024 {
            content.push_str("[12:34:56] [main/INFO]: filler line for the tail limit\n");
        }
        content.push_str("[12:34:56] [main/INFO]: tail marker\n");
        let fixture = GameLogFixture::new(Some(content.as_bytes()));
        let log = fixture.read().unwrap();
        assert!(log.truncated);
        assert_eq!(log.lines.last().map(|line| line.message.as_str()), Some("tail marker"));
        assert!(log.lines.len() <= GAME_LOG_MAX_LINES);
        fixture.cleanup();
    }

    #[test]
    fn game_log_keeps_at_most_the_last_five_thousand_lines() {
        let mut content = String::new();
        for index in 1..=GAME_LOG_MAX_LINES + 1 {
            content.push_str(&format!("[12:34:56] [main/INFO]: line {index}\n"));
        }
        let fixture = GameLogFixture::new(Some(content.as_bytes()));
        let log = fixture.read().unwrap();
        assert!(log.truncated);
        assert_eq!(log.lines.len(), GAME_LOG_MAX_LINES);
        assert_eq!(log.lines.first().map(|line| line.message.as_str()), Some("line 2"));
        assert_eq!(log.lines.last().map(|line| line.message.as_str()), Some("line 5001"));
        fixture.cleanup();
    }

    #[test]
    fn game_log_missing_file_has_no_path_and_no_lines() {
        let fixture = GameLogFixture::new(None);
        let log = fixture.read().unwrap();
        assert_eq!(log.path, None);
        assert!(log.lines.is_empty());
        assert!(!log.truncated);
        fixture.cleanup();
    }

    #[cfg(windows)]
    #[test]
    fn game_log_refuses_a_junction_at_logs() {
        let fixture = GameLogFixture::new(None);
        let target = fixture.root.join("junction-target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(
            target.join("latest.log"),
            "[12:34:56] [main/INFO]: should not be reachable\n",
        ).unwrap();
        std::fs::remove_dir(fixture.game.join("logs")).unwrap();
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(fixture.game.join("logs").to_string_lossy().replace('/', r"\"))
            .arg(target.to_string_lossy().replace('/', r"\"))
            .output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let error = fixture.read().unwrap_err();
        assert!(error.contains("符号链接") || error.contains("目录联接"), "{error}");
        std::fs::remove_dir(fixture.game.join("logs")).unwrap();
        fixture.cleanup();
    }

    #[test]
    fn diagnostics_report_accepts_mixed_case_txt_and_leaves_other_extensions_unwritten() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/diagnostic-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let not_txt = fixture.path().join("report.txt.bak");
        assert_eq!(
            write_diagnostics_file(&not_txt, b"not a report"),
            Err("请选择绝对路径的 .txt 诊断报告文件".into()),
        );
        assert!(!not_txt.exists());
        let report = fixture.path().join("Report.TxT");
        write_diagnostics_file(&report, b"diagnostics").unwrap();
        assert_eq!(std::fs::read(report).unwrap(), b"diagnostics");
    }

    #[test]
    fn diagnostics_create_new_preserves_an_existing_file() {
        let fixture = crate::instances::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/diagnostic-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let report = fixture.path().join("Existing.TXT");
        std::fs::write(&report, b"previous report").unwrap();
        assert_eq!(
            write_diagnostics_file(&report, b"replacement"),
            Err("报告文件已存在，请选择新文件名以保留原文件".into()),
        );
        assert_eq!(std::fs::read(&report).unwrap(), b"previous report");
    }

    const STOP_FIXTURE_DIR: &str = "VOXELIGHT_M09_OWNED_TEST_DIR";

    #[test]
    fn game_stop_child_fixture() {
        let Some(directory) = std::env::var_os(STOP_FIXTURE_DIR) else {
            return;
        };
        let directory = std::path::PathBuf::from(directory);
        std::fs::write(directory.join("ready"), b"owned fixture").unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        while !directory.join("exit").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::fs::write(directory.join("saved"), b"normal exit").unwrap();
    }

    #[test]
    fn registry_serializes_mutation_snapshot_and_publication() {
        use std::sync::mpsc::channel;
        let registry = GameRegistry::default();
        registry.fixture_running_directory(Path::new("one"), None);
        registry.fixture_running_root(Path::new("two"));
        let (started, first_snapshot) = channel();
        let (resume, wait) = channel();
        let (sent, events) = channel();
        std::thread::scope(|scope| {
            let first = &registry;
            let publisher = sent.clone();
            scope.spawn(move || {
                first.change(|games| games.remove("fixture-canonical-game"), |snapshot| {
                    started.send(()).unwrap();
                    wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                    publisher.send(snapshot.len()).unwrap();
                });
            });
            first_snapshot.recv().unwrap();
            assert_eq!(registry.snapshot().unwrap().len(), 1);
            let locked = registry.publish.try_lock().is_err();
            scope.spawn(|| {
                registry.change(|games| games.remove("fixture-library-root-game"), |snapshot| {
                    sent.send(snapshot.len()).unwrap();
                });
            });
            resume.send(()).unwrap();
            assert!(locked);
        });
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [1, 0]);
    }

    #[test]
    fn recording_a_patched_game_logs_once_and_supplies_the_saved_diagnostics() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let fixture = GameLogFixture::new(None);
            let instance = Instance {
                id: "pack".into(), version_id: "1.21.1".into(), kind: "version".into(),
                game_directory: fixture.game.display().to_string(), game_folder: fixture.game.display().to_string(),
                ..Default::default()
            };
            fixture.state.update(|data| {
                data.instances.push(instance.clone());
                Ok(())
            }).unwrap();
            let child = spawn_stop_fixture(&fixture.game);
            let pid = child.id().unwrap();
            let patch = PatchedLwjgl { version: "3.3.3".into(), sha256: PATCH_HASH.into() };
            let id = uuid::Uuid::new_v4().to_string();
            let (game, mut child) = record_game(
                None, &fixture.state, &id, child, pid, "1.21.1", Some(&instance), &fixture.game, &fixture.game,
                Some(patch.clone()), LaunchFiles::default(), chrono::Utc::now(),
            ).await.unwrap();
            child.kill().await.unwrap();
            let data = &fixture.state.data_dir;
            let launcher = std::fs::read_to_string(data.join("logs/launcher-current.log")).unwrap_or_default();
            let saved: crate::models::Persisted =
                serde_json::from_slice(&std::fs::read(data.join("state.json")).unwrap()).unwrap();
            let log = fixture.read().unwrap();
            let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
            let report = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
            fixture.cleanup();
            assert_eq!(launcher.lines().filter(|line| line.ends_with(&format!(" [info] {PATCH_LINE}"))).count(), 1);
            assert_eq!(saved.instances[0].last_played.as_ref(), Some(&game.started_at));
            assert_eq!(saved.instances[0].last_patched_lwjgl, Some(patch));
            assert_eq!(log.lines[0].message, PATCH_LINE);
            assert_eq!(diagnosis.excerpt, PATCH_LINE);
            assert_eq!(report.lines().filter(|line| *line == PATCH_LINE).count(), 1);
        });
    }

    #[cfg(windows)]
    #[test]
    fn recovered_game_guards_directories_and_credits_one_session() {
        use std::fs;
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let holder = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                    .join(uuid::Uuid::new_v4().to_string()),
            ).unwrap();
            let root = holder.path().join("game");
            let directory = root.join("versions/pack");
            fs::create_dir_all(&directory).unwrap();
            let instance = crate::models::Instance {
                id: "instance".into(),
                version_id: "pack".into(),
                name: "Pack".into(),
                game_directory: directory.to_string_lossy().into_owned(),
                ..Default::default()
            };
            let data = crate::models::Persisted {
                config: Config { game_directory: root.to_string_lossy().into_owned(), ..Default::default() },
                instances: vec![instance.clone()],
                ..Default::default()
            };
            let profile = holder.path().join("data");
            let state = LauncherState::test_fixture(profile.clone(), data.clone(), crate::storage::test_client());
            let child = spawn_stop_fixture(&directory);
            let pid = child.id().unwrap();
            let id = uuid::Uuid::new_v4().to_string();
            let (game, mut child) = record_game(
                None, &state, &id, child, pid, "pack", Some(&instance), &directory, &root,
                Some(PatchedLwjgl { version: "3.3.3".into(), sha256: PATCH_HASH.into() }),
                LaunchFiles::default(), chrono::Utc::now(),
            ).await.unwrap();
            let path = record_path(&profile, &id).unwrap();
            let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["name"], "Pack");
            assert_eq!(saved["game"], serde_json::to_value(&game).unwrap());
            assert_eq!(saved["game"]["patchedLwjgl"], serde_json::json!({"version":"3.3.3", "sha256":PATCH_HASH}));
            assert_eq!(saved["game"].as_object().unwrap().len(), 7);
            assert_eq!(saved.as_object().unwrap().len(), 4);
            saved["game"]["startedAt"] = (chrono::Utc::now() - chrono::Duration::seconds(30)).to_rfc3339().into();
            fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
            drop(state);

            let state = LauncherState::test_fixture(profile.clone(), data, crate::storage::test_client());
            let mut wait = None;
            recover_records(&state, |games| assert_eq!(games.len(), 1), |game_id, live_pid, actor| {
                assert_eq!((game_id.as_str(), live_pid), (id.as_str(), pid));
                wait = Some(tokio::spawn(actor.wait()));
            });
            assert_eq!(state.games.list().len(), 1);
            let resumed = state.snapshot().unwrap().instances[0].total_play_time;
            assert!((30..60).contains(&resumed), "resumed with {resumed} seconds");
            let snapshot = serde_json::to_value(&state.games.list()[0]).unwrap();
            assert_eq!(snapshot, saved["game"]);
            assert!(state.games.require_root_stopped(&root).is_err());
            assert!(state.games.require_instance_stopped("instance").is_err());
            assert!(crate::resources::require_target_stopped(&state, "pack", Some("instance")).is_err());
            for launching in [true, false] {
                assert!(state.games.require_directory_stopped(&directory, None, launching).is_err());
            }
            let owner = state.games.stop_handle(&id).unwrap();
            assert_eq!(owner.request(false).await.unwrap(), StopStatus::ForceRequired);
            assert_eq!(owner.request(true).await.unwrap(), StopStatus::Stopped);
            let exit = wait.unwrap().await.unwrap();
            assert!(exit.requested_stop);
            assert_eq!(exit.code(), child.wait().await.unwrap().code());
            state.games.games.lock().unwrap().get_mut(&id).unwrap().clock -= std::time::Duration::from_secs(10);
            assert!(unregister(&state, &id, |snapshot| assert!(snapshot.is_empty())).unwrap());
            assert!(!unregister(&state, &id, |_| {}).unwrap());
            assert!(!path.exists());
            let instance = &state.snapshot().unwrap().instances[0];
            assert!((resumed + 10..resumed + 30).contains(&instance.total_play_time));
            assert_eq!(instance.play_days.values().sum::<u64>(), instance.total_play_time);
            assert!(state.games.require_root_stopped(&root).is_ok());
            assert!(state.games.require_directory_stopped(&directory, None, false).is_ok());
            assert!(crate::resources::require_target_stopped(&state, "pack", Some("instance")).is_ok());
        });
    }

    #[cfg(windows)]
    fn ended_session() -> (crate::storage::SameRootFixture, RunningGame, PathBuf) {
        let fixture = crate::storage::SameRootFixture::new();
        let mut game = RunningGame::new(
            &uuid::Uuid::new_v4().to_string(), std::process::id(), &fixture.instance.version_id,
            Some(fixture.instance.id.clone()), &fixture.game, fixture.root(),
        );
        game.started_at = (chrono::Utc::now() - chrono::Duration::minutes(45)).to_rfc3339();
        let path = record_path(&fixture.state.data_dir, &game.game_id).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // The current process cannot have this creation time.
        let record = serde_json::json!({
            "game": game, "created": 1, "library_root": game.library_root, "name": fixture.instance.name,
        });
        std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
        (fixture, game, path)
    }

    #[cfg(windows)]
    #[test]
    fn follow_slow_first_checkpoint_does_not_credit_a_second_games_exit_delay() {
        let (fixture, game, _) = ended_session();
        let state = &fixture.state;
        let mut second = game.clone();
        second.game_id = uuid::Uuid::new_v4().to_string();
        state.games.track(game, None, 0, |_| {});
        state.games.track(second, None, 0, |_| {});
        let start = Instant::now() - std::time::Duration::from_secs(10);
        for game in state.games.games.lock().unwrap().values_mut() {
            game.clock = start;
        }
        let mut saved = Vec::new();
        let ids: Vec<_> = state.games.games.lock().unwrap().keys().cloned().collect();
        std::thread::scope(|scope| {
            checkpoint_games_with(state, |_, game, seconds| {
                saved.push(seconds);
                if saved.len() == 1 {
                    let other = ids.iter().find(|id| **id != game.game_id).unwrap();
                    let (send, captured) = std::sync::mpsc::channel();
                    scope.spawn(move || {
                        let exit = Instant::now();
                        send.send(()).unwrap();
                        state.games.mark_exited(other, exit);
                    });
                    captured.recv().unwrap();
                    // Keep the first write pending while the other exit waits on the registry.
                    std::thread::sleep(std::time::Duration::from_millis(1100));
                }
                Ok(())
            });
        });
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0], saved[1]);
    }

    #[cfg(windows)]
    #[test]
    fn h1_output_drain_time_is_not_credited_or_checkpointed() {
        let (fixture, game, path) = ended_session();
        let state = &fixture.state;
        let id = game.game_id.clone();
        state.games.track(game, None, 0, |_| {});
        let exit = state.games.games.lock().unwrap()[&id].clock + std::time::Duration::from_secs(12);
        state.games.mark_exited(&id, exit);
        checkpoint_games(state);
        let checkpoint = read_game_record(&path).unwrap().unwrap().checkpoint;
        unregister(state, &id, |_| {}).unwrap();
        assert_eq!(checkpoint, Some(12));
        assert_eq!(state.snapshot().unwrap().instances[0].total_play_time, 12);
    }

    #[cfg(windows)]
    #[test]
    fn an_ended_game_credits_only_its_last_checkpoint() {
        use std::fs;
        let (fixture, _, path) = ended_session();
        let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        saved["checkpoint"] = 1200.into();
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        recover_records(&fixture.state, |_| {}, |_, _, _| panic!("dead game restored"));
        let instance = &fixture.state.snapshot().unwrap().instances[0];
        assert_eq!(instance.total_play_time, 1200);
        assert_eq!(instance.play_days.values().sum::<u64>(), 1200);
        assert!(!path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn checkpointing_keeps_the_last_complete_game_record_until_replaced() {
        use std::{fs, os::windows::fs::OpenOptionsExt, time::Duration};
        let (fixture, game, path) = ended_session();
        let state = &fixture.state;
        let id = game.game_id.clone();
        state.games.track(game, None, 0, |_| {});
        checkpoint_games(state);
        let previous = fs::read(&path).unwrap();
        let checkpoint = decode_game(&path, &previous).unwrap().checkpoint.unwrap();
        assert!((2700..2730).contains(&checkpoint));
        state.games.games.lock().unwrap().get_mut(&id).unwrap().clock -= Duration::from_secs(20);
        let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
        checkpoint_games(state);
        drop(lock);
        assert_eq!(fs::read(&path).unwrap(), previous);
        checkpoint_games(state);
        let saved = read_game_record(&path).unwrap().unwrap();
        assert!(saved.checkpoint.unwrap() >= checkpoint + 20);
        assert_eq!(saved.name, fixture.instance.name);
        assert_eq!(state.snapshot().unwrap().instances[0].total_play_time, 0);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn replaying_a_delayed_session_preserves_later_play_days() {
        let (fixture, mut game, _) = ended_session();
        let today = chrono::Local::now().date_naive();
        let yesterday = today.pred_opt().unwrap();
        game.started_at = yesterday.and_hms_opt(12, 0, 0).unwrap().and_local_timezone(chrono::Local)
            .single().unwrap().to_rfc3339();
        fixture.state.update(|data| {
            data.instances[0].play_days.insert(today.to_string(), 180);
            data.instances[0].total_play_time = 180;
            Ok(())
        }).unwrap();
        credit_playtime(&fixture.state, &game, 300).unwrap();
        let instance = &fixture.state.snapshot().unwrap().instances[0];
        assert_eq!(instance.total_play_time, 480);
        assert_eq!(instance.play_days.get(&yesterday.to_string()), Some(&300));
        assert_eq!(instance.play_days.get(&today.to_string()), Some(&180));
    }

    #[cfg(windows)]
    #[test]
    fn recovery_during_exit_publication_does_not_credit_a_session_twice() {
        let (fixture, game, path) = ended_session();
        let state = &fixture.state;
        let id = game.game_id.clone();
        let resumed = state.games.track(game.clone(), None, 0, |_| {});
        credit_playtime(state, &game, resumed).unwrap();
        state.games.games.lock().unwrap().get_mut(&id).unwrap().clock -= std::time::Duration::from_secs(10);

        assert!(unregister(state, &id, |snapshot| {
            assert!(snapshot.is_empty());
            // A different, previously unreadable record caused a retry while
            // the watcher was publishing the exit, before its final credit.
            recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
        }).unwrap());
        let saved = state.snapshot().unwrap();
        let seconds = saved.instances[0].total_play_time;
        assert!((resumed + 10..resumed + 30).contains(&seconds), "credited {seconds} seconds");
        assert_eq!(saved.instances[0].play_days.values().sum::<u64>(), seconds);
        assert!(!path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_failed_playtime_save_keeps_the_final_session_for_one_retry() {
        use std::fs;
        let (fixture, game, path) = ended_session();
        let state = &fixture.state;
        let id = game.game_id.clone();
        state.games.track(game, None, 0, |_| {});
        let profile = state.data_dir.join("state.json");
        fs::write(&profile, b"{}").unwrap();
        assert_eq!(unregister(state, &id, |_| {}).unwrap_err(), crate::errors::STORAGE_STATE_CHANGED);
        assert!(state.games.list().is_empty());
        assert_eq!(state.snapshot().unwrap().instances[0].total_play_time, 0);
        assert!(path.exists(), "failed save discarded the game record");
        let pending = fs::read(&path).unwrap();
        recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
        assert!(path.exists());
        fs::remove_file(&profile).unwrap();
        recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
        assert!(!path.exists());
        let saved: crate::models::Persisted = serde_json::from_slice(&fs::read(&profile).unwrap()).unwrap();
        let credited = saved.instances[0].total_play_time;
        assert!((2700..2730).contains(&credited));

        // The launcher may have exited after the state write but before cleanup.
        fs::write(&path, pending).unwrap();
        let data = state.data_dir.clone();
        drop(fixture.state);
        let state = LauncherState::test_fixture(data, saved, crate::storage::test_client());
        recover_records(&state, |_| {}, |_, _, _| panic!("dead game restored"));
        let instance = &state.snapshot().unwrap().instances[0];
        assert_eq!(instance.total_play_time, credited);
        assert_eq!(instance.play_days.values().sum::<u64>(), credited);
        assert!(!path.exists());
    }

    #[cfg(windows)]
    #[test]
    fn follow_game_record_failure_stops_child_without_publishing_tagged_logs() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let holder = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                    .join(uuid::Uuid::new_v4().to_string()),
            ).unwrap();
            let data = holder.path();
            let state = LauncherState::test_fixture(data.to_owned(), Default::default(), crate::storage::test_client());
            std::fs::write(data.join("running-games"), b"conflict").unwrap();
            for _ in 0..2 {
                let patch = PatchedLwjgl { version: "3.3.3".into(), sha256: PATCH_HASH.into() };
                let child = spawn_stop_fixture(data);
                let pid = child.id().unwrap();
                let created = crate::process_output::scratch_owner::child_creation_time(&child).unwrap();
                let id = uuid::Uuid::new_v4().to_string();
                let error = record_game(None, &state, &id, child, pid, "pack", None, data, data, Some(patch),
                    LaunchFiles::default(), chrono::Utc::now()).await.err().unwrap();
                assert_eq!(crate::errors::expected(error).code, "launch.gameRecordFailed");
                assert!(crate::game_process::GameProcess::recover(pid, created).unwrap().is_none());
                assert_eq!(std::fs::read(data.join("running-games")).unwrap(), b"conflict");
            }
            let launcher = std::fs::read_to_string(data.join("logs/launcher-current.log")).unwrap_or_default();
            assert!(!launcher.contains(PATCH_HASH));
        });
    }

    #[cfg(windows)]
    #[test]
    fn dead_reused_and_damaged_game_records_are_removed_without_stopping_a_live_process() {
        use std::fs;
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let holder = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                    .join(uuid::Uuid::new_v4().to_string()),
            ).unwrap();
            let data = holder.path();
            let state = LauncherState::test_fixture(data.to_owned(), Default::default(), crate::storage::test_client());
            let mut child = spawn_stop_fixture(data);
            let pid = child.id().unwrap();
            let id = uuid::Uuid::new_v4().to_string();
            let game = RunningGame::new(&id, pid, "pack", None, data, data);
            save_game(data, &game, &child, "Pack").unwrap();
            let path = record_path(data, &id).unwrap();
            // A scanner may share delete but temporarily deny reads.
            use std::os::windows::fs::OpenOptionsExt;
            let locked = fs::OpenOptions::new().read(true).share_mode(4).open(&path).unwrap();
            recover_records(&state, |_| {}, |_, _, _| panic!("unverified record restored"));
            drop(locked);
            let mut wrong: GameRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            wrong.created += 1;
            fs::write(&path, serde_json::to_vec(&wrong).unwrap()).unwrap();
            let invalid = record_path(data, &uuid::Uuid::new_v4().to_string()).unwrap();
            fs::write(&invalid, b"{").unwrap();
            recover_records(&state, |_| {}, |_, _, _| panic!("invalid record restored"));
            assert!(!path.exists() && !invalid.exists());
            assert!(child.try_wait().unwrap().is_none());
            save_game(data, &game, &child, "Pack").unwrap();
            fs::write(data.join("exit"), b"exit").unwrap();
            assert!(child.wait().await.unwrap().success());
            recover_records(&state, |_| {}, |_, _, _| panic!("dead game restored"));
            assert!(!path.exists());
        });
    }

    #[cfg(windows)]
    #[test]
    fn an_unreadable_game_record_keeps_the_running_game_guard_until_a_retry_settles_it() {
        use std::{fs, os::windows::fs::OpenOptionsExt};
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let holder = crate::instances::StagingDirectory::create(
                Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                    .join(uuid::Uuid::new_v4().to_string()),
            ).unwrap();
            let data = holder.path();
            let directory = data.join("versions/pack");
            fs::create_dir_all(&directory).unwrap();
            let state = LauncherState::test_fixture(data.to_owned(), Default::default(), crate::storage::test_client());
            let mut child = spawn_stop_fixture(data);
            let pid = child.id().unwrap();
            let id = uuid::Uuid::new_v4().to_string();
            let game = RunningGame::new(&id, pid, "pack", Some("instance".into()), &directory, data);
            save_game(data, &game, &child, "Pack").unwrap();
            let path = record_path(data, &id).unwrap();
            // A scanner holds the record longer than the read retries last.
            let locked = fs::OpenOptions::new().read(true).share_mode(4).open(&path).unwrap();
            assert!(!recover_records(&state, |_| {}, |_, _, _| panic!("unverified record restored")));
            let pending = crate::errors::GAME_RECOVERY_PENDING;
            assert_eq!(state.games.require_root_stopped(data).unwrap_err(), pending);
            assert_eq!(state.games.require_instance_stopped("other").unwrap_err(), pending);
            for launching in [true, false] {
                assert_eq!(state.games.require_directory_stopped(&data.join("elsewhere"), None, launching).unwrap_err(), pending);
            }
            assert_eq!(state.games.snapshot().err().as_deref(), Some(pending));
            drop(locked);

            let mut watched = Vec::new();
            assert!(recover_records(&state, |_| {}, |game_id, _, actor| {
                watched.push((game_id, tokio::spawn(actor.wait())));
            }));
            assert_eq!(watched.len(), 1);
            assert!(state.games.require_root_stopped(data).is_err());
            assert!(state.games.require_instance_stopped("instance").is_err());
            assert!(state.games.require_instance_stopped("other").is_ok());
            // A later pass leaves a game it already restored alone.
            assert!(recover_records(&state, |_| {}, |_, _, _| panic!("game restored twice")));
            assert_eq!(state.games.list().len(), 1);
            fs::write(data.join("exit"), b"exit").unwrap();
            let (_, wait) = watched.pop().unwrap();
            wait.await.unwrap();
            assert!(child.wait().await.unwrap().success());
            assert!(unregister(&state, &id, |_| {}).unwrap());
            assert!(state.games.require_root_stopped(data).is_ok());
        });
    }

    #[test]
    fn m09_stop_does_not_force_a_headless_owned_child_without_explicit_consent() {
        use std::{fs, time::Duration};
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/process-tests")
                .join(uuid::Uuid::new_v4().to_string());
            fs::create_dir_all(&directory).unwrap();
            let child = spawn_stop_fixture(&directory);
            tokio::time::timeout(Duration::from_secs(2), async {
                while !directory.join("ready").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let pid = child.id().unwrap();
            let (actor, handle) = crate::game_process::GameProcess::new(child);
            let mut wait = tokio::spawn(actor.wait());
            let registry = GameRegistry::default();
            // Stale and live identities deliberately share a displayed PID in
            // this in-memory fixture. Only the exact owned identity can resolve.
            registry.games.lock().unwrap().insert(
                "owned".into(),
                TrackedGame {
                    info: RunningGame {
                        game_id: "owned".into(),
                        pid,
                        version_id: "owned-fixture".into(),
                        instance_id: None,
                        game_directory: directory.to_string_lossy().into_owned(),
                        started_at: chrono::Utc::now().to_rfc3339(),
                        patched_lwjgl: None,
                        library_root: String::new(),
                    },
                    clock: Instant::now(),
                    exited_at: None,
                    owner: Some(Arc::new(handle)),
                },
            );
            assert!(registry.stop_handle("stale").is_err());
            let owner = registry.stop_handle("owned").unwrap();
            assert_eq!(
                confirm_and_force(&owner, || async {
                    panic!("no prompt before graceful stop")
                })
                .await
                .unwrap(),
                StopStatus::ForceRequired
            );
            assert_eq!(
                owner.request(true).await.unwrap(),
                StopStatus::ForceRequired
            );
            assert_eq!(
                owner.request(false).await.unwrap(),
                StopStatus::ForceRequired
            );
            assert_eq!(
                confirm_and_force(&owner, || async { false }).await.unwrap(),
                StopStatus::Declined
            );
            assert!(tokio::time::timeout(Duration::from_millis(80), &mut wait)
                .await
                .is_err());
            assert!(!directory.join("saved").exists());
            fs::write(directory.join("exit"), b"exit").unwrap();
            assert!(wait.await.unwrap().success());
            assert_eq!(fs::read(directory.join("saved")).unwrap(), b"normal exit");
            assert_eq!(
                confirm_and_force(&owner, || async { true }).await.unwrap(),
                StopStatus::Stopped
            );
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn m09_confirmed_force_reaps_only_its_own_child() {
        use std::{fs, time::Duration};
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let first = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/process-tests")
                .join(uuid::Uuid::new_v4().to_string());
            let other = first.join("other");
            fs::create_dir_all(&other).unwrap();
            let (actor, owner) = crate::game_process::GameProcess::new(spawn_stop_fixture(&first));
            let mut unrelated = spawn_stop_fixture(&other);
            let wait = tokio::spawn(actor.wait());
            tokio::time::timeout(Duration::from_secs(2), async {
                while !first.join("ready").exists() || !other.join("ready").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(
                owner.request(false).await.unwrap(),
                StopStatus::ForceRequired
            );
            assert_eq!(
                confirm_and_force(&owner, || async { true }).await.unwrap(),
                StopStatus::Stopped
            );
            assert!(!wait.await.unwrap().success());
            assert!(unrelated.try_wait().unwrap().is_none());
            fs::write(other.join("exit"), b"exit").unwrap();
            assert!(unrelated.wait().await.unwrap().success());
            assert!(!first.join("saved").exists());
            assert!(other.join("saved").exists());
            fs::remove_dir_all(first).unwrap();
        });
    }

    fn spawn_stop_fixture(directory: &Path) -> tokio::process::Child {
        use std::process::Stdio;
        tokio::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg("processes::tests::game_stop_child_fixture")
            .env(STOP_FIXTURE_DIR, directory)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    }

    #[test]
    fn diagnostic_ipc_publishes_a_stable_kind_and_preserves_the_log_excerpt() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/diagnostic-tests").join(uuid::Uuid::new_v4().to_string());
        let data = root.join("data");
        let game = root.join("game");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(game.join("logs")).unwrap();
        let sample = "Synthetic Java fixture: java.lang.OutOfMemoryError";
        std::fs::write(game.join("logs/latest.log"), sample).unwrap();
        let state = LauncherState::test_fixture(
            data, crate::models::Persisted::default(), crate::storage::test_client(),
        );
        state.update(|profile| {
            profile.config.game_directory = game.display().to_string();
            profile.config.version_isolation = false;
            Ok(())
        }).unwrap();
        let diagnosis = reviewed_diagnosis(&state, "1.21.1", None).unwrap();
        let payload = serde_json::to_value(diagnosis).unwrap();
        assert_eq!(payload["reviewHash"].as_str().unwrap().len(), 64);
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(payload["kind"], "memory");
        assert_eq!(payload["excerpt"], sample);
        assert!(payload.get("title").is_none(), "native diagnostics should not send locale-specific titles");
    }

    #[test]
    fn c3_report_language_follows_the_interface_rule() {
        let never = || -> String { panic!("only the system preference reads the OS locale") };
        assert!(report_is_zh("zh-CN", never));
        assert!(!report_is_zh("en-US", never));
        assert!(!report_is_zh("fr-FR", never), "unknown values fall back to English like the UI");
        assert!(report_is_zh("system", || "zh-CN".into()));
        assert!(!report_is_zh("system", || "en-US".into()));
    }

    #[test]
    fn c3_exported_report_uses_the_interface_language_and_redacts_the_log() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/diagnostic-tests").join(uuid::Uuid::new_v4().to_string());
        let data = root.join("data");
        let game = root.join("game");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(game.join("logs")).unwrap();
        let secret = "fixture-export-token";
        std::fs::write(game.join("logs/latest.log"),
            format!("access_token={secret}\nSynthetic Java fixture: java.lang.OutOfMemoryError")).unwrap();
        let state = LauncherState::test_fixture(
            data, crate::models::Persisted::default(), crate::storage::test_client(),
        );
        let report = |language: &str| {
            state.update(|profile| {
                profile.config.game_directory = game.display().to_string();
                profile.config.version_isolation = false;
                profile.config.language = language.into();
                Ok(())
            }).unwrap();
            let review = reviewed_diagnosis(&state, "1.21.1", None).unwrap();
            diagnostic_export_text(&state, "1.21.1", None, &review.review_hash, "2026-11-20T00:00:00Z").unwrap()
        };
        let zh = report("zh-CN");
        let en = report("en-US");
        drop(state);
        std::fs::remove_dir_all(root).unwrap();
        assert!(zh.contains("诊断报告") && !zh.contains("Diagnostic report"), "{zh}");
        assert!(en.contains("Diagnostic report") && !en.contains("诊断报告"), "{en}");
        assert!(!zh.contains(secret) && !en.contains(secret), "the exported excerpt must be redacted");
    }

    #[test]
    fn c7_userinfo_with_sub_delimiters_is_fully_redacted() {
        for (user, pass) in [("fixture,user", "fixture-pass"), ("fixture-user", "pa;ss"), ("o'user", "p,a;s's")] {
            let clean = redact(&format!("proxy at http://{user}:{pass}@proxy.example.invalid:8080/x done"));
            assert!(!clean.contains(user) && !clean.contains(pass), "{clean}");
            assert!(clean.contains("proxy.example.invalid:8080/x"), "{clean}");
        }
    }

    #[test]
    fn diagnostics_redact_proxy_authorization_and_url_userinfo() {
        let encoded = "fixture-basic-auth-bytes";
        let userinfo = "fixture-proxy-user:fixture-proxy-pass";
        let clean = redact(&format!("Proxy-Authorization: Basic {encoded}\r\nhttps://{userinfo}@proxy.example.invalid/path"));
        assert!(!clean.contains(encoded));
        assert!(!clean.contains(userinfo));
        assert!(clean.contains("proxy.example.invalid"));
    }

    #[test]
    fn diagnostics_mask_quoted_secrets_through_the_closing_quote() {
        for (line, expected) in [
            (r#"-Dhttp.proxyPassword="one, two; \"three\" four" next"#, r#"-Dhttp.proxyPassword="[已隐藏]" next"#),
            (r#"{"password": "one two, three", "status": "ok"}"#, r#"{"password": "[已隐藏]", "status": "ok"}"#),
            (r#"client_secret='one\'s two; three' next"#, r#"client_secret='[已隐藏]' next"#),
            (r#"refresh_token, "one two, three" next"#, r#"refresh_token, "[已隐藏]" next"#),
            (r#"--accessToken "one two, three" next"#, r#"--accessToken "<redacted>" next"#),
            (r#"--session 'one two, three' next"#, r#"--session '<redacted>' next"#),
            (r#"Bearer "one two, three" next"#, r#"Bearer [已隐藏] next"#),
        ] {
            assert!(redact(line) == expected);
        }
    }

    #[test]
    fn diagnostics_keep_masking_unquoted_passwords_with_brackets_on_repeated_reads() {
        let masked = redact("password=one]two next");
        assert!(masked == "password=[已隐藏] next");
        assert!(redact(&masked) == masked);
    }

    #[test]
    fn diagnostics_mask_userinfo_for_every_proxy_scheme() {
        for scheme in ["http", "https", "socks4", "socks4a", "socks5", "SOCKS5H"] {
            let line = format!("{scheme}://Aurora:fixture,pass@proxy.invalid:1080/path");
            assert!(redact(&line) == format!("{scheme}://[已隐藏]@proxy.invalid:1080/path"), "{scheme}");
        }
    }

    #[test]
    fn diagnostics_redact_client_id_arguments_and_assignments() {
        const ID: &str = "11111111-1111-1111-1111-111111111111";
        for input in [
            format!("--clientId, {ID}"),
            format!("--clientId {ID}"),
            format!("--clientId={ID}"),
            format!("clientid={ID}"),
            format!("--CLIENTID, '{ID}']"),
            format!(r#"{{"clientId": "{ID}"}}"#),
            format!("client_id={ID}"),
            format!(r#"{{"client_id":"{ID}"}}"#),
        ] {
            let masked = redact(&input);
            assert!(!masked.contains(ID));
            assert!(masked.contains("[已隐藏]"));
        }
    }

    #[test]
    fn aurora_diagnosis_keeps_the_report_header_and_drops_partial_records() {
        let head = "Description: Aurora\nCaused by: example.Failure\n";
        let text = format!("{head}{}\nEND", "unfinished".repeat(32_000));
        let fixture = GameLogFixture::new(None);
        let dir = fixture.game.join("crash-reports");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("crash.txt"), text).unwrap();
        let report = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        assert!(report.excerpt_truncated);
        assert_eq!(report.excerpt, format!("{head}[...]\nEND"));
        fixture.cleanup();
    }

    #[test]
    fn aurora_diagnosis_distinguishes_failure_from_inventory() {
        let inventory = "\n-- System Details --\nBackend API: OpenGL 4.6\n";
        let failure = "Description: Failed to initialize Aurora";
        assert_eq!(classify(&format!("{failure}{inventory}")), DiagnosisKind::Unknown);
        assert_eq!(classify(&format!("{failure}\nnet.fabricmc.loader.api.EntrypointException: Aurora\nCaused by: java.lang.ClassNotFoundException: example.Integration{inventory}")), DiagnosisKind::Mods);
        assert_eq!(classify("Failed to load texture\nOpenGL 4.6"), DiagnosisKind::Unknown);
        assert_eq!(classify("Failed to create OpenGL context"), DiagnosisKind::Graphics);
        assert_eq!(classify("GLFW error 65542: OpenGL unavailable"), DiagnosisKind::Graphics);
    }

    #[test]
    fn diagnostics_identify_jvm_and_mod_failures_and_redact_credentials() {
        assert_eq!(
            classify("java.lang.OutOfMemoryError: Java heap space"),
            DiagnosisKind::Memory
        );
        assert_eq!(
            classify("UnsupportedClassVersionError"),
            DiagnosisKind::Java
        );
        assert_eq!(classify("ModResolutionException"), DiagnosisKind::Mods);
        assert_eq!(classify("GLFW error"), DiagnosisKind::Graphics);
        assert_eq!(classify("AccessDeniedException"), DiagnosisKind::Directory);
        assert_eq!(classify("Unclassified fixture"), DiagnosisKind::Unknown);
        assert_eq!(classify(""), DiagnosisKind::Empty);
        let value = redact("access_token=secret123 Authorization: Bearer123 password=private");
        assert!(
            !value.contains("secret123")
                && !value.contains("Bearer123")
                && !value.contains("private")
        );
    }

    const VANILLA_SESSION_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmaXh0dXJlLXVzZXIiLCJ4dWlkIjoiMDEyMyJ9.Zml4dHVyZS1zaWduYXR1cmU";
    const VANILLA_SESSION_UUID: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn redact_masks_vanilla_session_id_log_lines() {
        let line = format!(
            "[12:00:00] [Client thread/INFO]: (Session ID is token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID})"
        );
        let clean = redact(&line);
        assert!(!clean.contains(VANILLA_SESSION_TOKEN), "{clean}");
        assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9"), "{clean}");
        assert!(clean.contains("(Session ID is <redacted>)"), "{clean}");
        assert!(clean.contains("[12:00:00] [Client thread/INFO]:"), "{clean}");
    }

    #[test]
    fn redact_masks_token_session_strings_and_standalone_jwts() {
        let session = redact(&format!(
            "joined token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID}"
        ));
        assert_eq!(session, "joined token:<redacted>");
        let jwt = redact(&format!("payload {VANILLA_SESSION_TOKEN} received"));
        assert_eq!(jwt, "payload <redacted> received");
    }

    #[test]
    fn redact_masks_a_jwt_whose_header_was_cut_off() {
        let (_, payload_and_signature) = VANILLA_SESSION_TOKEN.split_once('.').unwrap();
        let fragment = format!("ImFsZyI6IkhTMjU2In0.{payload_and_signature}:{VANILLA_SESSION_UUID})");
        assert_eq!(
            redact(&fragment),
            format!("ImFsZyI6IkhTMjU2In0.<redacted>:{VANILLA_SESSION_UUID})"),
        );
    }

    #[test]
    fn redact_masks_access_token_and_session_launch_arguments() {
        // An authlib-injector token can be a bare hex string, which only the
        // argument rule recognizes.
        let token = uuid::Uuid::new_v4().simple().to_string();
        for (input, expected) in [
            (format!("--accessToken, {token}"), "--accessToken, <redacted>"),
            (format!("--accessToken {token}"), "--accessToken <redacted>"),
            (format!("--accessToken={token}"), "--accessToken=<redacted>"),
            (format!("--session {token}"), "--session <redacted>"),
            (format!("--session, {token}"), "--session, <redacted>"),
            (format!("--session={token}"), "--session=<redacted>"),
            (
                format!("[--username, Steve, --accessToken, {token}, --version, 1.8.9]"),
                "[--username, Steve, --accessToken, <redacted>, --version, 1.8.9]",
            ),
        ] {
            assert_eq!(redact(&input), expected, "{input}");
        }
    }

    #[test]
    fn redact_fully_masks_values_that_contain_or_start_with_an_angle_bracket() {
        for (input, expected) in [
            (
                "jdbc:mysql://db/mc?user=mc&password=ab<cdefgh",
                "jdbc:mysql://db/mc?user=mc&password=[已隐藏]",
            ),
            ("password=<hunter2>", "password=[已隐藏]"),
            ("x-api-key: <k3y>", "x-api-key: [已隐藏]"),
            (r#"client_secret="x<yz123""#, r#"client_secret="[已隐藏]""#),
            ("-Dhttp.proxyPassword=p<ss", "-Dhttp.proxyPassword=[已隐藏]"),
        ] {
            assert_eq!(redact(input), expected, "{input}");
        }
        // Only the exact marker left by the earlier rules is kept as it is.
        assert_eq!(redact("access_token=<redacted>"), "access_token=<redacted>");
        assert_eq!(redact("access_token=<redacted>tail"), "access_token=[已隐藏]");
    }

    #[test]
    fn redact_masks_comma_separated_token_assignments() {
        for input in [
            "access_token, fixture-access-value",
            "refresh_token, fixture-refresh-value",
        ] {
            let clean = redact(input);
            assert!(!clean.contains("fixture-"), "{clean}");
            assert!(clean.contains("[已隐藏]"), "{clean}");
        }
        assert_eq!(redact("authorization, of course"), "authorization, of course");
    }

    #[test]
    fn registered_launch_credentials_are_masked_without_a_key() {
        let token = format!("fixture-registered-token-{}", uuid::Uuid::new_v4().simple());
        let session = format!("token:{token}:{VANILLA_SESSION_UUID}");
        register_launch_credentials(&token, VANILLA_SESSION_UUID);
        assert_eq!(redact(&format!("random text {token} more")), "random text <redacted> more");
        assert_eq!(redact(&format!("random text {session} more")), "random text <redacted> more");

        let unregistered = format!("fixture-unregistered-token-{}", uuid::Uuid::new_v4());
        assert_eq!(
            redact(&format!("random text {unregistered} more")),
            format!("random text {unregistered} more"),
        );
    }

    #[test]
    fn secret_registry_ignores_short_values_and_offline_launches() {
        let mut registry = SecretRegistry::default();
        registry.insert("short-secret");
        registry.insert("0");
        registry.insert_launch_credentials("0", VANILLA_SESSION_UUID);
        assert!(registry.values.is_empty(), "{:?}", registry.values);
        // A game token is a credential whatever its length.
        let mut launched = SecretRegistry::default();
        launched.insert_launch_credentials("fx-9c21", VANILLA_SESSION_UUID);
        assert_eq!(launched.mask("the token fx-9c21 was refused"), "the token <redacted> was refused");
        assert_eq!(
            registry.mask("random text short-secret and 0 more"),
            "random text short-secret and 0 more",
        );
    }

    #[test]
    fn secret_registry_is_bounded_and_drops_the_oldest_value_first() {
        let mut registry = SecretRegistry::default();
        let fill: Vec<String> = (0..REGISTERED_SECRET_LIMIT)
            .map(|index| format!("fixture-bounded-secret-{index:04}"))
            .collect();
        for value in &fill {
            registry.insert(value);
        }
        assert_eq!(registry.values, fill);

        // A launch registers its token and then the session string; both must
        // survive in a full registry.
        let token = "fixture-bounded-launch-token";
        let session = format!("token:{token}:{VANILLA_SESSION_UUID}");
        registry.insert_launch_credentials(token, VANILLA_SESSION_UUID);
        assert_eq!(registry.values.len(), REGISTERED_SECRET_LIMIT, "the registry must stay bounded");
        assert_eq!(
            registry.values[REGISTERED_SECRET_LIMIT - 2..].to_vec(),
            vec![token.to_owned(), session.clone()],
        );
        assert_eq!(registry.values[0], fill[2], "the two oldest values are dropped");
        assert_eq!(registry.mask(&format!("{token} {session}")), "<redacted> <redacted>");
        assert_eq!(registry.mask(&fill[1]), fill[1]);

        // A value registered again becomes the newest and outlives older ones.
        registry.insert(&fill[2]);
        registry.insert("fixture-bounded-secret-next");
        assert!(registry.values.contains(&fill[2]), "{:?}", registry.values);
        assert!(!registry.values.contains(&fill[3]), "{:?}", registry.values);
    }

    #[test]
    fn launch_registers_its_credentials_before_passing_them_to_the_game() {
        let source = crate::storage::executable_source(include_str!("minecraft.rs"));
        let (_, launch) = source.split_once("async fn launch_prepared(").unwrap();
        let (launch, _) = launch.split_once("\n}").unwrap();
        let registered = launch
            .find("crate::processes::register_launch_credentials(access_token, player_uuid);")
            .expect("launch registers the token it passes to the game");
        assert!(registered < launch.find("(\"auth_access_token\", access_token)").unwrap());
        let session = launch.find("let session = legacy_session(access_token, player_uuid);").unwrap();
        assert!(registered < session && session < launch.find("(\"auth_session\", session.as_str())").unwrap());
    }

    #[test]
    fn tail_reading_drops_only_a_partial_first_line() {
        let fixture = GameLogFixture::new(Some(b"first line\nsecond line\nthird"));
        let path = fixture.game.join("logs/latest.log");
        let read = |max_bytes: usize| {
            let mut file = std::fs::File::open(&path).unwrap();
            let size = file.metadata().unwrap().len();
            read_tail_lines(&mut file, size, max_bytes as u64).unwrap()
        };
        assert_eq!(read(1024), "first line\nsecond line\nthird");
        assert_eq!(
            read("second line\nthird".len()),
            "second line\nthird",
            "a window that starts at a line keeps that line",
        );
        assert_eq!(read("cond line\nthird".len()), "third");
        assert_eq!(read("hird".len()), "");
        fixture.cleanup();
    }

    #[test]
    fn diagnostic_excerpt_starts_at_a_line_so_a_cut_session_line_leaks_nothing() {
        let (_, payload_and_signature) = VANILLA_SESSION_TOKEN.split_once('.').unwrap();
        let (payload, signature) = payload_and_signature.split_once('.').unwrap();
        // An authlib-injector token is a bare hex string and is not in the
        // registry after a launcher restart.
        let hex_token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let prefix = "[12:00:00] [Client thread/INFO]: (Session ID is ";
        let filler = "[12:00:01] [Client thread/INFO]: filler line for the diagnostic window\n";
        for (token, window_start, secrets) in [
            // The window starts inside "token:".
            (hex_token.as_str(), prefix.len() + "tok".len(), vec![hex_token.as_str()]),
            // The window starts inside the JWT header.
            (
                VANILLA_SESSION_TOKEN,
                prefix.len() + "token:eyJhb".len(),
                vec![VANILLA_SESSION_TOKEN, payload, signature],
            ),
        ] {
            let total = window_start + DIAGNOSTIC_TAIL_BYTES as usize;
            let mut content = format!("{prefix}token:{token}:{VANILLA_SESSION_UUID})\n");
            while content.len() + filler.len() < total {
                content.push_str(filler);
            }
            content.push_str(&"x".repeat(total - content.len() - 1));
            content.push('\n');
            assert_eq!(content.len(), total);

            let fixture = GameLogFixture::new(Some(content.as_bytes()));
            let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
            fixture.cleanup();
            let head: String = diagnosis.excerpt.chars().take(120).collect();
            for secret in secrets {
                assert!(!diagnosis.excerpt.contains(secret), "{head}");
            }
            assert!(diagnosis.excerpt.starts_with(filler), "{head}");
        }
    }

    #[test]
    fn game_log_and_diagnostics_redact_vanilla_session_lines() {
        let line = format!(
            "[12:00:00] [Client thread/INFO]: (Session ID is token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID})"
        );
        let records = parse_game_log([line.as_str()]);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].message, "(Session ID is <redacted>)");

        let fixture = GameLogFixture::new(Some(format!("{line}\n").as_bytes()));
        let log = fixture.read().unwrap();
        assert_eq!(log.lines.len(), 1);
        assert!(!log.lines[0].message.contains(VANILLA_SESSION_TOKEN), "{:?}", log.lines);
        assert!(log.lines[0].message.contains("(Session ID is <redacted>)"), "{:?}", log.lines);
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        assert!(!diagnosis.excerpt.contains(VANILLA_SESSION_TOKEN), "{}", diagnosis.excerpt);
        assert!(diagnosis.excerpt.contains("(Session ID is <redacted>)"), "{}", diagnosis.excerpt);
        fixture.cleanup();
    }

    #[test]
    fn a_registered_service_key_is_masked_in_any_shape() {
        let key = format!("svc-{}", uuid::Uuid::new_v4().simple());
        register_secret(&key);
        assert_eq!(redact(&format!("echo {key}!")), "echo <redacted>!");
    }

    #[test]
    fn redact_masks_provider_api_keys_and_their_echoed_fragments() {
        let echoed = "Incorrect API key provided: sk-dd7cb***********************537f. You can find your API key at https://platform.example.invalid/api-keys.";
        let clean = redact(echoed);
        assert!(!clean.contains("dd7cb") && !clean.contains("537f"), "{clean}");
        assert!(clean.contains("sk-<redacted>"), "{clean}");
        for key in ["sk-proj-AbCdEfGh12345678", "sk-ant-api03-ZyXwVu98765432", "sk-0123456789abcdef0123"] {
            assert_eq!(redact(&format!("key {key} end")), "key sk-<redacted> end", "{key}");
        }
        assert_eq!(redact("task-runner started"), "task-runner started");
        assert_eq!(redact("Desk-lamp model"), "Desk-lamp model");
    }

    #[test]
    fn redaction_leaves_ordinary_log_lines_unchanged() {
        for line in [
            "Loading tokens from mod list",
            "UUID of player Steve is 069a79f4-44e9-4726-a5be-fca90e38aaf5",
            "Pack hash: q2V4YW1wbGUtcmVzb3VyY2UtcGFjay1oYXNo==",
            "[main/INFO]: Setting user: Steve",
            "Texture property eyJ0aW1lc3RhbXAiOjE2NzAwMDAwMDB9. Loaded.",
            "at com.example.config.KeyJsonSerializer.deserialize(KeyJsonSerializer.java:42)",
            "net.example.HockeyJerseyRenderer.renderModel(HockeyJerseyRenderer.java:7)",
        ] {
            assert_eq!(redact(line), line, "{line}");
        }
        // Keep the new token rules active while checking that they do not consume
        // the ordinary text above.
        assert_eq!(
            redact(&format!(
                "(Session ID is token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID})"
            )),
            "(Session ID is <redacted>)",
        );
    }

    #[test]
    fn a_play_session_within_one_day_is_ledgered_on_that_local_date() {
        let mut days = std::collections::BTreeMap::new();
        let start = chrono::Local
            .with_ymd_and_hms(2026, 6, 15, 9, 0, 0)
            .single()
            .expect("fixture local time");
        record_play_session(&mut days, start, 3600);
        assert_eq!(days.get("2026-06-15"), Some(&3600));
        assert_eq!(days.len(), 1);
    }

    #[test]
    fn a_play_session_across_local_midnight_is_split_between_days() {
        let mut days = std::collections::BTreeMap::new();
        let start = chrono::Local
            .with_ymd_and_hms(2026, 6, 15, 23, 30, 0)
            .single()
            .expect("fixture local time");
        record_play_session(&mut days, start, 3600);
        assert_eq!(days.get("2026-06-15"), Some(&1800));
        assert_eq!(days.get("2026-06-16"), Some(&1800));
    }

    #[test]
    fn a_long_play_session_covers_every_local_day_it_spans() {
        let mut days = std::collections::BTreeMap::new();
        let start = chrono::Local
            .with_ymd_and_hms(2026, 6, 15, 22, 0, 0)
            .single()
            .expect("fixture local time");
        record_play_session(&mut days, start, 30 * 3600);
        assert_eq!(days.get("2026-06-15"), Some(&(2 * 3600)));
        assert_eq!(days.get("2026-06-16"), Some(&(24 * 3600)));
        assert_eq!(days.get("2026-06-17"), Some(&(4 * 3600)));
    }

    #[test]
    fn the_play_ledger_keeps_only_the_newest_56_days() {
        let mut days = std::collections::BTreeMap::new();
        let first = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        for offset in 0..60 {
            let date = first + chrono::Days::new(offset);
            days.insert(date.format("%Y-%m-%d").to_string(), 60);
        }
        let through = chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        prune_play_days(&mut days, through);
        assert_eq!(days.len(), 56);
        assert!(!days.contains_key("2026-01-04"));
        assert!(days.contains_key("2026-01-05"));
        assert!(days.contains_key("2026-03-01"));
    }

    /// A zone at UTC-4 that moves to UTC-3 at local midnight on 2026-09-06, so
    /// local 00:00-00:59 never happens on that date (as in America/Santiago).
    #[derive(Clone, Copy, Debug)]
    struct MidnightGapZone;

    impl MidnightGapZone {
        fn gap_start() -> chrono::NaiveDateTime {
            chrono::NaiveDate::from_ymd_opt(2026, 9, 6)
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
        }
    }

    impl chrono::TimeZone for MidnightGapZone {
        type Offset = chrono::FixedOffset;

        fn from_offset(_: &chrono::FixedOffset) -> Self {
            MidnightGapZone
        }

        fn offset_from_local_date(
            &self,
            local: &chrono::NaiveDate,
        ) -> chrono::LocalResult<chrono::FixedOffset> {
            self.offset_from_local_datetime(&local.and_hms_opt(12, 0, 0).unwrap())
        }

        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> chrono::LocalResult<chrono::FixedOffset> {
            let gap_end = Self::gap_start() + chrono::Duration::hours(1);
            if *local < Self::gap_start() {
                chrono::LocalResult::Single(chrono::FixedOffset::west_opt(4 * 3600).unwrap())
            } else if *local < gap_end {
                chrono::LocalResult::None
            } else {
                chrono::LocalResult::Single(chrono::FixedOffset::west_opt(3 * 3600).unwrap())
            }
        }

        fn offset_from_utc_date(&self, utc: &chrono::NaiveDate) -> chrono::FixedOffset {
            self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
        }

        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> chrono::FixedOffset {
            // Local midnight at UTC-4 is 04:00 UTC.
            if *utc < Self::gap_start() + chrono::Duration::hours(4) {
                chrono::FixedOffset::west_opt(4 * 3600).unwrap()
            } else {
                chrono::FixedOffset::west_opt(3 * 3600).unwrap()
            }
        }
    }

    #[test]
    fn a_session_is_split_at_the_first_real_local_time_when_dst_skips_midnight() {
        let start = MidnightGapZone
            .with_ymd_and_hms(2026, 9, 5, 23, 30, 0)
            .single()
            .expect("fixture local time");
        let boundary = next_local_midnight(&start);
        assert_eq!(
            boundary.naive_local(),
            MidnightGapZone::gap_start() + chrono::Duration::hours(1),
            "the next day starts at 01:00, the first local time that exists"
        );
        assert_eq!(boundary.signed_duration_since(&start).num_seconds(), 1800);

        let mut days = std::collections::BTreeMap::new();
        record_play_session(&mut days, start, 3600);
        assert_eq!(days.get("2026-09-05"), Some(&1800));
        assert_eq!(days.get("2026-09-06"), Some(&1800));
    }

    #[test]
    fn zero_second_sessions_never_create_a_ledger_entry() {
        let mut days = std::collections::BTreeMap::new();
        let start = chrono::Local
            .with_ymd_and_hms(2026, 6, 15, 9, 0, 0)
            .single()
            .expect("fixture local time");
        record_play_session(&mut days, start, 0);
        assert!(days.is_empty());
    }

    #[test]
    fn running_instance_guard_is_scoped_to_the_selected_instance() {
        let registry = GameRegistry::default();
        registry.games.lock().unwrap().insert(
            "owned-fixture".into(),
            TrackedGame {
                info: RunningGame {
                    game_id: "owned-fixture".into(),
                    pid: 42,
                    version_id: "fabric-test".into(),
                    instance_id: Some("running-instance".into()),
                    game_directory: "D:/fixture".into(),
                    started_at: chrono::Utc::now().to_rfc3339(),
                    patched_lwjgl: None,
                    library_root: String::new(),
                },
                clock: Instant::now(),
                exited_at: None,
                owner: None,
            },
        );
        assert!(registry
            .require_instance_stopped("running-instance")
            .is_err());
        assert!(registry.require_instance_stopped("other-instance").is_ok());
    }

    #[test]
    fn launch_guard_reports_duplicate_launch_but_preserves_registry_failures() {
        let registry = GameRegistry::default();
        registry.games.lock().unwrap().insert(
            "owned-fixture".into(),
            TrackedGame {
                info: RunningGame {
                    game_id: "owned-fixture".into(),
                    pid: 42,
                    version_id: "same-version".into(),
                    instance_id: Some("running-instance".into()),
                    game_directory: "D:/fixture".into(),
                    started_at: chrono::Utc::now().to_rfc3339(),
                    patched_lwjgl: None,
                    library_root: String::new(),
                },
                clock: Instant::now(),
                exited_at: None,
                owner: None,
            },
        );
        assert_eq!(
            registry
                .require_instance_launch_stopped("running-instance")
                .unwrap_err(),
            "此实例已在运行，请勿重复启动"
        );
        assert!(registry
            .require_instance_launch_stopped("other-instance")
            .is_ok());
        registry.games.lock().unwrap().clear();
        assert!(registry
            .require_instance_launch_stopped("running-instance")
            .is_ok());

        let poisoned = GameRegistry::default();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = poisoned.games.lock().unwrap();
            panic!("simulated registry failure");
        }));
        assert_eq!(
            poisoned
                .require_instance_launch_stopped("any-instance")
                .unwrap_err(),
            "游戏进程锁异常，为保护实例文件，已拒绝此操作"
        );
    }

    #[test]
    fn a_failed_process_registry_cannot_accidentally_allow_file_operations() {
        let registry = GameRegistry::default();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = registry.games.lock().unwrap();
            panic!("simulated registry failure");
        }));
        assert!(registry.require_instance_stopped("any-instance").is_err());
    }
}
