use crate::{
    crash_findings::{self, Cause, Evidence, Finding},
    errors::{AppResult, expected},
    game_process::{StopHandle, StopResult, StopStatus},
    launch_files::{DIAGNOSTIC_TAIL_BYTES, FileStamp, GAME_LOG_TAIL_BYTES, LaunchFiles, PatchedLwjgl, ROUNDING, SessionFiles, file_stamp, tail_hash},
    models::{Config, Instance, LogEvent},
    path_grants::{PathGrants, PathUse},
    redaction::redact,
    running_games::{GameRegistry, RunningGame},
    state::LauncherState, storage::safe_join,
};
use serde::Serialize;
use std::{io::{self, Read, Seek, Write}, path::{Path, PathBuf}, sync::Arc, time::{Instant, SystemTime}};
use tauri::{AppHandle, Emitter, State};

#[cfg(windows)]
pub(crate) mod spawn_reservation;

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
    let temp = target.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    write_game_record(&temp, &record).map_err(|e| e.to_string())?;
    if let Err(error) = crate::storage::retry_transient_io(|| crate::storage::publish_archive_file(&temp, &target)) {
        let _ = std::fs::remove_file(temp);
        return Err(error.to_string());
    }
    Ok(())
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

fn save_launch_history(
    state: &LauncherState, admission: &crate::state::FileWrite, game: &RunningGame, files: LaunchFiles,
) -> Result<(), String> {
    let directory = crate::storage::display_profile_path(Path::new(&game.game_directory));
    let started = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().map_err(|e| e.to_string())?;
    state.update_admitted(admission, |data| {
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
            } else if crate::models::same_game_folder_path(session_directory(data, row), &directory)
                || configured.is_some_and(|path| crate::models::same_game_folder_path(session_directory(data, row), path))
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
            data.session_files.insert(instance.id.clone(), SessionFiles { directory: Some(directory), before: Some(files), after: None });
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
    admission: &crate::state::FileWrite,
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
        if let Ok(path) = record_path(&state.data_dir, game_id) {
            spawn_reservation::clear(&path.with_extension("pending"));
        }
        return Err(format!("{}{error}", crate::errors::GAME_RECORD_FAILED_PREFIX));
    }
    #[cfg(windows)]
    if let Ok(path) = record_path(&state.data_dir, game_id) {
        spawn_reservation::clear(&path.with_extension("pending"));
    }
    if let Some(build) = &game.patched_lwjgl {
        crate::launcher_log::log_optional(app, state, Some(game_id), "info", build.disclosure());
    }
    if let Err(error) = save_launch_history(state, admission, &game, files) {
        crate::launcher_log::log_optional(app, state, Some(game_id), "warn", format!("游戏已启动，但最近游玩时间保存失败：{error}"));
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
    crate::storage::validate_absolute_syntax(Path::new(&game.game_directory)).ok()?;
    crate::storage::validate_absolute_syntax(Path::new(&record.library_root)).ok()?;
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
pub(crate) fn checkpoint_games(state: &LauncherState) -> bool {
    checkpoint_games_with(state, checkpoint_game)
}

#[cfg(windows)]
fn checkpoint_games_with(
    state: &LauncherState,
    mut save: impl FnMut(&Path, &RunningGame, u64) -> Result<(), String>,
) -> bool {
    let mut complete = true;
    // Sample once. Slow storage for one game must not block controls for another.
    let at = Instant::now();
    let snapshot: Vec<_> = state.games.games.lock().unwrap_or_else(|e| e.into_inner())
        .values().map(|game| (game.info.clone(), game.elapsed_seconds_at(at), game.checkpoint.clone()))
        .collect();
    for (info, seconds, gate) in snapshot {
        let _guard = gate.lock().unwrap_or_else(|e| e.into_inner());
        // Finalization may have retired this record while we waited.
        if !state.games.games.lock().unwrap_or_else(|e| e.into_inner())
            .get(&info.game_id).is_some_and(|game| Arc::ptr_eq(&game.checkpoint, &gate))
        {
            continue;
        }
        if let Err(error) = save(&state.data_dir, &info, seconds) {
            complete = false;
            eprintln!("[voxelight/game] cannot save play time checkpoint: {error}");
        }
    }
    retry_final_checkpoints_with(state, save) && complete
}

#[cfg(windows)]
pub(crate) fn retry_final_checkpoints(state: &LauncherState) -> bool {
    retry_final_checkpoints_with(state, checkpoint_game)
}

#[cfg(windows)]
fn retry_final_checkpoints_with(
    state: &LauncherState,
    mut save: impl FnMut(&Path, &RunningGame, u64) -> Result<(), String>,
) -> bool {
    let mut pending = state.games.final_checkpoints.lock().unwrap_or_else(|e| e.into_inner());
    pending.retain(|_, (game, seconds)| save(&state.data_dir, game, *seconds).is_err());
    pending.is_empty()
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
    let mut reservations = Vec::new();
    let mut verified = std::collections::HashSet::new();
    for entry in entries {
        let Ok(entry) = entry else {
            settled = false;
            continue;
        };
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "pending") {
            reservations.push(path);
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        // Check ownership before reading. A watcher could otherwise delete
        // the record and finish between the read and the ownership check.
        if let Some(id) = path.file_stem().and_then(|s| s.to_str()) {
            let watched = state.games.watched_records.lock().unwrap_or_else(|e| e.into_inner()).contains(id);
            if watched {
                verified.insert(id.to_owned());
                continue;
            }
            // A delayed startup retry must not collect a stale record while
            // this session still owns its more recent final checkpoint.
            if state.games.final_checkpoints.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id) {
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
                    verified.insert(game.game_id.clone());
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
    // A crash can leave both files in either directory order. The verified
    // child itself keeps the parent-PID check positive for its own launch.
    for path in reservations {
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else { continue };
        if uuid::Uuid::parse_str(id).is_err() { continue; }
        if verified.contains(id) {
            spawn_reservation::clear(&path);
        } else {
            settled &= !spawn_reservation::pending(&path);
        }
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
            let exit = process.wait().await;
            let at = Instant::now();
            tauri::async_runtime::spawn_blocking(move || {
                state.games.mark_exited(&id, at);
                finish_game(&app, &state, &id, pid, exit, None, None, None);
            });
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
        // Folder-based IDs can be reused. A launch predating this instance
        // belongs to a previous occupant, including records from older builds.
        if let (Ok(created), Ok(started)) = (
            chrono::DateTime::parse_from_rfc3339(&instance.created_at),
            chrono::DateTime::parse_from_rfc3339(&game.started_at),
        ) {
            if created > started {
                return Ok(());
            }
        }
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
    #[cfg(windows)]
    let gate = {
        let games = state.games.games.lock().unwrap_or_else(|e| e.into_inner());
        let Some(game) = games.get(game_id) else { return Ok(false) };
        game.checkpoint.clone()
    };
    #[cfg(windows)]
    let _guard = gate.lock().unwrap_or_else(|e| e.into_inner());
    let (game, seconds) = {
        let games = state.games.games.lock().unwrap_or_else(|e| e.into_inner());
        let Some(game) = games.get(game_id) else { return Ok(false) };
        (game.info.clone(), game.elapsed_seconds_at(Instant::now()))
    };
    #[cfg(windows)]
    if let Err(error) = checkpoint_game(&state.data_dir, &game, seconds) {
        // Queue before removal so close always sees the game or its final record.
        state.games.final_checkpoints.lock().unwrap_or_else(|e| e.into_inner())
            .insert(game_id.to_owned(), (game.clone(), seconds));
        eprintln!("[voxelight/game] cannot save final play time checkpoint: {error}");
    }
    if state.games.change(|games| games.remove(game_id), publish).is_none() {
        return Ok(false);
    }
    let credited = credit_playtime(state, &game, seconds);
    #[cfg(windows)]
    {
        if credited.is_ok() {
            state.games.final_checkpoints.lock().unwrap_or_else(|e| e.into_inner()).remove(game_id);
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
    output: Option<crate::game_output::OutputStatus>,
) {
    match unregister(state, game_id, |games| {
        let _ = app.emit("launcher://games", games);
    }) {
        Ok(false) => return,
        Ok(true) => {}
        Err(error) => crate::launcher_log::log(app, state, "warn", format!("游戏已结束，但游玩时间保存失败：{error}")),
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
    crate::launcher_log::log_optional(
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
    if let Some(output) = output {
        payload["output"] = serde_json::json!(output);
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
    fn of(cause: Cause) -> Self {
        match cause {
            Cause::HeapMemory | Cause::SystemMemory => Self::Memory,
            Cause::JavaTooOld | Cause::JavaTooNew | Cause::JavaOption => Self::Java,
            Cause::Graphics | Cause::GraphicsDriver => Self::Graphics,
            Cause::NoAccess | Cause::DiskFull => Self::Directory,
            Cause::NativeCrash | Cause::NativeLibrary | Cause::NoError => Self::Unknown,
            _ => Self::Mods,
        }
    }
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
    /// The text that explains it, in `library:diagnosis`.
    topic: String,
    /// What the evidence names, when a rule is sure enough.
    #[serde(skip_serializing_if = "Option::is_none")]
    finding: Option<Finding>,
    pub log_path: Option<String>,
    pub excerpt: String,
    pub excerpt_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub patched_lwjgl: Option<PatchedLwjgl>,
    /// The instance's own Java arguments. Their values stay on this computer.
    #[serde(skip)]
    jvm_arguments: String,
}

impl Diagnosis {
    /// What leaves this computer: Lumen's answer from the tool, and a saved report.
    pub(crate) fn shared(mut self) -> Self {
        let values = crash_findings::ArgumentValues::of(&self.jvm_arguments);
        self.finding = self.finding.as_ref().map(|finding| finding.shared(&values));
        self.excerpt = crate::redaction::shared_log(&values.leave_out(&self.excerpt));
        self
    }
    pub(crate) fn has_repair_target(&self) -> bool {
        match &self.finding {
            Some(finding) => finding.cause.repairable(),
            None => matches!(self.kind, DiagnosisKind::Mods | DiagnosisKind::Java | DiagnosisKind::Memory),
        }
    }
}

fn classify(text: &str) -> DiagnosisKind {
    if text.is_empty() {
        return DiagnosisKind::Empty;
    }
    // Hardware and runtime inventory can name a working OpenGL backend
    // after an unrelated exception. Only classify the failure section.
    let lower = crash_findings::without_chat(text.split("-- System Details --").next().unwrap_or_default()).to_ascii_lowercase();
    let exhausted = lower.split("outofmemoryerror").skip(1).any(|rest| !rest.starts_with(": requested array size"));
    if exhausted || lower.contains("could not reserve enough space") {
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
pub async fn diagnose_instance(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> AppResult<ReviewedDiagnosis> {
    let state = state.inner().clone();
    // Naming a mod can open every JAR in its folder.
    tokio::task::spawn_blocking(move || reviewed_diagnosis(&state, &version_id, instance_id.as_deref()))
        .await.map_err(|error| expected(error.to_string()))?.map_err(expected)
}

/// The newest hs_err file of this session, reduced to the lines about the
/// fault. The rest lists the command line and the environment.
fn native_report(root: &Path, start: Option<SystemTime>, end: Option<SystemTime>, files: Option<&SessionFiles>) -> Option<(PathBuf, String)> {
    let (_, path) = std::fs::read_dir(root).ok()?.flatten().filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !crate::launch_files::native_crash_file(&name) || !entry.file_type().ok()?.is_file() { return None; }
        let modified = entry.metadata().ok()?.modified().ok()?;
        start?;
        current_file(&entry.path(), modified, false, start, end, files).then(|| (modified, entry.path()))
    }).max_by_key(|(time, _)| *time)?;
    let mut bytes = Vec::new();
    std::fs::File::open(&path).ok()?.take(DIAGNOSTIC_TAIL_BYTES).read_to_end(&mut bytes).ok()?;
    // Half a line cannot be masked.
    if bytes.len() as u64 == DIAGNOSTIC_TAIL_BYTES { bytes.truncate(bytes.iter().rposition(|&byte| byte == b'\n').unwrap_or(0)); }
    let text = crash_findings::native_excerpt(&crate::process_output::decode_output(&bytes, crate::process_output::ansi_code_page()));
    (!text.is_empty()).then_some((path, text))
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
        .is_ok_and(|text| text.lines().any(crate::launcher_log::graphics_backend_line))
}

fn launch_time(instance: &Instance) -> Option<SystemTime> {
    chrono::DateTime::parse_from_rfc3339(instance.last_played.as_deref()?).ok().map(SystemTime::from)
}

fn session_directory<'a>(data: &'a crate::models::Persisted, row: &'a Instance) -> &'a str {
    data.session_files.get(&row.id).and_then(|files| files.directory.as_deref())
        .unwrap_or(&row.game_directory)
}

// The stored path is only an identity check. Never open files through it.
fn matches_session(root: &Path, files: Option<&SessionFiles>) -> bool {
    files.and_then(|files| files.directory.as_deref()).is_none_or(|saved| {
        crate::models::same_game_folder_path(saved, &crate::storage::display_profile_path(root))
    })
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
        .filter(|row| crate::models::same_game_folder_path(session_directory(data, row), session_directory(data, selected)))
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
    let instance = crate::instance_paths::target_instance(&data, &version_id, instance_id.as_deref())?;
    let root = crate::instance_paths::game_directory(&data.config, &version_id, instance)?;
    let files = instance.and_then(|row| data.session_files.get(&row.id));
    let same = matches_session(&root, files);
    let latest = same.then(|| safe_join(&root, "logs/latest.log").ok()).flatten().and_then(|path| {
        let metadata = path.metadata().ok()?;
        metadata.is_file().then_some((metadata.modified().ok()?, path))
    });
    let session_end = next_shared_launch(&data, instance);
    let session_start = instance.and_then(launch_time);
    // The fallback cutoff already includes the allowance for coarse timestamps.
    let fallback_start = latest.as_ref().and_then(|(time, _)| time.checked_sub(ROUNDING));
    let latest = latest.filter(|(time, path)| current_file(path, *time, true, session_start, session_end, files))
        .map(|(_, path)| path);
    let mut candidates = Vec::new();
    let crashes = same.then(|| safe_join(&root, "crash-reports")).transpose()?;
    if let Some(entries) = crashes.and_then(|path| std::fs::read_dir(path).ok()) {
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
    let crash = candidates.into_iter().max_by_key(|(time, _)| *time).map(|(_, path)| path);
    let read = |path: &Path| -> Result<(String, bool), String> {
        let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let report = path.extension().is_some_and(|ext| ext == "txt");
        let boundary = if report { 0 } else { session_log_start(&mut file, size, files) };
        let text = if report && size > DIAGNOSTIC_TAIL_BYTES {
            read_large_report(&mut file, size)
        } else {
            read_tail_lines_from(&mut file, size, DIAGNOSTIC_TAIL_BYTES, boundary)
        };
        Ok((text.map_err(|e| e.to_string())?, size - boundary > DIAGNOSTIC_TAIL_BYTES))
    };
    let (report, report_cut) = crash.as_deref().map(read).transpose()?.unwrap_or_default();
    let (log, log_cut) = latest.as_deref().map(read).transpose()?.unwrap_or_default();
    let native = same.then(|| native_report(&root, session_start, session_end, files)).flatten();
    let output = instance.and_then(|row| crate::java_output::read(&state.data_dir, &row.id, row.last_played.as_deref()?));
    let (native_text, output_text) = (native.as_ref().map_or("", |(_, text)| text), output.as_ref().map_or("", |(_, text)| text));
    let normal = |text: &str| crate::redaction::redact(&text.replace("\r\n", "\n"));
    let jvm_arguments = instance.and_then(|row| row.jvm_arguments.as_deref()).unwrap_or(&data.config.jvm_arguments);
    let installed = crate::storage::configured_game_root(Path::new(&data.config.game_directory)).ok()
        .map(|root| crate::version_context::loader_context_for(state, &root, &version_id).0);
    let loader = crate::memory::overview_loader(instance.map_or("", |row| &row.loader), installed).unwrap_or_default();
    let finding = crash_findings::find(&Evidence {
        report: &normal(&report), log: &normal(&log), output: &normal(output_text), native: &normal(native_text),
        jvm_arguments: &normal(jvm_arguments), loader: &loader,
    }, &root);
    let (mut text, excerpt_truncated) = if crash.is_some() { (report, report_cut) } else { (log, log_cut) };
    let own = match (&crash, &latest) {
        (None, None) => output_text,
        (None, Some(_)) => crash_findings::beside_log(&text, output_text),
        (Some(_), _) => crash_findings::java_words(output_text),
    };
    let mut append = |title: &str, part: &str| {
        if part.is_empty() { return; }
        if !text.is_empty() { text.push_str(&format!("\n--- {title} ---\n")); }
        text.push_str(part);
    };
    if let Some((path, part)) = &native {
        append(&path.file_name().unwrap_or_default().to_string_lossy(), part);
    }
    append("Java", own);
    let path = crash.or(latest).or(output.map(|(path, _)| path)).or(native.map(|(path, _)| path));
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
    let kind = finding.as_ref().map_or_else(|| classify(&text), |finding| DiagnosisKind::of(finding.cause));
    Ok(Diagnosis {
        topic: finding.as_ref().map_or_else(|| kind.locale_key().to_owned(), Finding::topic),
        kind,
        finding,
        log_path: path.map(|p| p.to_string_lossy().into_owned()),
        excerpt,
        excerpt_truncated,
        patched_lwjgl,
        jvm_arguments: jvm_arguments.to_owned(),
    })
}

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
        Ok(metadata) if crate::storage::linked(&metadata) => {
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
    let instance = crate::instance_paths::target_instance(&data, version_id, instance_id)?;
    let root = crate::instance_paths::game_directory(&data.config, version_id, instance)?;
    let patched = instance.and_then(|row| row.last_patched_lwjgl.as_ref());
    let start = instance.and_then(launch_time);
    let files = instance.and_then(|row| data.session_files.get(&row.id));
    let mut log = if matches_session(&root, files) {
        read_game_log_file(&root, start, next_shared_launch(&data, instance), files)?
    } else {
        GameLog::default()
    };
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
pub async fn export_diagnostics(
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    review_hash: String,
    output_path: String,
) -> crate::errors::AppResult<String> {
    let output_path = crate::storage::display_profile_path(&grants.consume(PathUse::Diagnostics, &output_path, &window)?);
    let state = state.inner().clone();
    // It diagnoses again, which can open every JAR.
    tokio::task::spawn_blocking(move || {
        let report = diagnostic_export_text(&state, &version_id, instance_id.as_deref(), &review_hash,
            &chrono::Utc::now().to_rfc3339())?;
        write_diagnostics_file(Path::new(&output_path), report.as_bytes())?;
        Ok(output_path)
    }).await.map_err(|error| expected(error.to_string()))?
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
    let diagnosis = current.diagnosis.shared();
    Ok(render_diagnostic_report_for_locale(
        &diagnosis.topic,
        diagnosis.finding.as_ref(),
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
        kind.locale_key(),
        None,
        if zh { "zh-CN" } else { "en-US" },
        version_id,
        instance_id,
        excerpt,
        now,
    )
}

fn render_diagnostic_report_for_locale(
    topic: &str,
    finding: Option<&Finding>,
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
    let fill = |text: &str| finding.map_or_else(|| text.to_owned(), |finding| finding.fill(text));
    let diagnosis = |key| diagnostic_translation_for_locale(locale, &["diagnosis", topic, key]).map(fill);
    let separator = if matches!(locale, "zh-CN" | "zh-TW" | "ja-JP") {
        "："
    } else {
        ": "
    };
    let title = diagnosis("title").expect("required diagnosis title");
    let mut reason = diagnosis("reason").expect("required diagnosis reason");
    if let Some(file) = finding.filter(|finding| finding.other_file().is_some())
        .and_then(|finding| Some(finding.fill(diagnostic_translation_for_locale(locale, &["diagnosisFile"])?)))
    {
        reason = format!("{reason}\n{file}");
    }
    if let Some(finding) = finding.filter(|finding| !finding.items.is_empty()) {
        let heading = diagnostic_translation_for_locale(locale, &["diagnosisLoaderLines"]).unwrap_or_default();
        reason = format!("{reason}\n{heading}{}\n{}", separator.trim_end(), finding.items.join("\n"));
    }
    let mut suggestions = diagnosis("firstSuggestion").expect("required diagnosis suggestion");
    if let Some(second) = diagnosis("secondSuggestion") {
        suggestions.push('\n');
        suggestions.push_str(&second);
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
mod tests;
