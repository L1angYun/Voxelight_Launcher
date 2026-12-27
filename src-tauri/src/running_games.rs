//! The games this launcher started and still watches.

use crate::{
    game_process::StopHandle, launch_files::PatchedLwjgl,
    storage::{canonical_game_directory, same_canonical_directory},
};
use serde::Serialize;
use std::{collections::HashMap, path::{Path, PathBuf}, sync::{Arc, Mutex}, time::Instant};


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
pub(crate) struct TrackedGame {
    /// Serializes record publication with the last checkpoint on exit.
    #[cfg(windows)]
    pub(crate) checkpoint: Arc<Mutex<()>>,
    pub(crate) info: RunningGame,
    pub(crate) clock: Instant,
    pub(crate) exited_at: Option<Instant>,
    pub(crate) owner: Option<Arc<StopHandle>>,
}

impl TrackedGame {
    pub(crate) fn elapsed_seconds_at(&self, at: Instant) -> u64 {
        self.exited_at.map_or(at, |exit| exit.min(at)).saturating_duration_since(self.clock).as_secs()
    }
}

#[derive(Default)]
pub struct GameRegistry {
    pub(crate) output: crate::game_output::GameLogs,
    pub(crate) publish: Mutex<()>,
    pub(crate) games: Mutex<HashMap<String, TrackedGame>>,
    /// A watcher still owns its record after publishing the exit, until the
    /// final play time is credited and the record is removed or left for retry.
    #[cfg(windows)]
    pub(crate) watched_records: Mutex<std::collections::HashSet<String>>,
    /// Failed final writes outlive the live game, with its elapsed time frozen.
    #[cfg(windows)]
    pub(crate) final_checkpoints: Mutex<HashMap<String, (RunningGame, u64)>>,
    /// A record from an earlier session is not settled yet (a scanner held it,
    /// or its process could not be checked). Its game may still be running in
    /// any folder, so every running-game check refuses until a retry settles it.
    pub(crate) unsettled: std::sync::atomic::AtomicBool,
}

impl GameRegistry {
    // Start alongside the pipe drain and carry the time the watcher observed.
    pub(crate) fn record_exit(self: &Arc<Self>, id: String, at: Instant) -> tokio::task::JoinHandle<()> {
        let registry = self.clone();
        tokio::task::spawn_blocking(move || registry.mark_exited(&id, at))
    }

    pub(crate) fn mark_exited(&self, game_id: &str, at: Instant) {
        if let Some(game) = self.games.lock().unwrap_or_else(|e| e.into_inner()).get_mut(game_id) {
            game.exited_at.get_or_insert(at);
        }
    }

    pub(crate) fn stop_handle(&self, game_id: &str) -> Result<Arc<StopHandle>, String> {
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
    pub(crate) fn list(&self) -> Vec<RunningGame> {
        self.games
            .lock()
            .map(|games| games.values().map(|game| game.info.clone()).collect())
            .unwrap_or_default()
    }
    #[cfg(test)]
    pub(crate) fn fixture_running_directory(&self, directory: &Path, instance_id: Option<&str>) {
        let game_id = "fixture-canonical-game".to_owned();
        self.games.lock().unwrap().insert(game_id.clone(), TrackedGame {
            #[cfg(windows)]
            checkpoint: Default::default(),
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
    pub(crate) fn require_instance_launch_stopped(&self, instance_id: &str) -> Result<(), String> {
        self.require_instance_stopped_with_error(instance_id, "此实例已在运行，请勿重复启动")
    }
}
impl RunningGame {
    pub(crate) fn new(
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

impl GameRegistry {
    pub(crate) fn change<T>(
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

    pub(crate) fn track(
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
            games.insert(info.game_id.clone(), TrackedGame {
                #[cfg(windows)]
                checkpoint: Default::default(),
                info, clock, exited_at: None, owner,
            });
        }, publish);
        elapsed.as_secs()
    }
}
