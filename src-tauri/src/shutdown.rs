//! The shutdown clock runs independently of Tauri, including while Windows
//! is disposing of the webview after the last callback.

use crate::exit_timing::{bounded, Timing, SLOW};
use crate::{server_manager::ServerRegistry, state::LauncherState};
use std::{
    path::PathBuf,
    sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{Emitter, Listener, Manager};

#[derive(Default)]
pub(crate) struct Exit {
    watch: Mutex<Option<Arc<Watch>>>,
    preparing: AtomicBool,
}

struct Watch {
    timing: Mutex<Timing>,
    logs: PathBuf,
    start: Instant,
}

impl Watch {
    fn step(&self, name: &'static str) {
        self.timing.lock().unwrap_or_else(|e| e.into_inner()).step(name, Instant::now());
    }

    fn report(&self) {
        let line = self.timing.lock().unwrap_or_else(|e| e.into_inner()).slow_line(Instant::now());
        if let Some(line) = line {
            let record = format!("{} [warn] {line}\n", chrono::Utc::now().to_rfc3339());
            let _ = crate::process_output::append_log(&self.logs, &record);
        }
    }
}

impl Exit {
    fn start(&self, logs: PathBuf, step: &'static str, elapsed: Duration) -> Arc<Watch> {
        let mut watch = self.watch.lock().unwrap_or_else(|e| e.into_inner());
        watch.get_or_insert_with(|| {
            let now = Instant::now();
            let start = now.checked_sub(elapsed).unwrap_or(now);
            let clock = Arc::new(Watch { timing: Mutex::new(Timing::new(step, start)), logs, start });
            let weak = Arc::downgrade(&clock);
            // A wedged event loop or async runtime must not silence the report.
            let _ = std::thread::Builder::new().name("exit-watch".into()).spawn(move || {
                std::thread::sleep(SLOW.saturating_sub(start.elapsed()) + Duration::from_millis(1));
                if let Some(clock) = weak.upgrade() {
                    clock.report();
                }
            });
            clock
        }).clone()
    }

    fn cancel(&self) {
        self.watch.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

pub(crate) fn step(handle: &tauri::AppHandle, name: &'static str) {
    let state = handle.state::<Arc<LauncherState>>();
    handle.state::<Exit>().start(state.data_dir.join("logs"), name, Duration::ZERO).step(name);
}

/// The main window answers a native close request once its save guard agrees.
pub(crate) fn listen(window: &tauri::WebviewWindow) {
    // The first close can precede the renderer, including when games have
    // just been recovered. In that case only native saves need draining.
    let ready = Arc::new(AtomicBool::new(false));
    let guard = ready.clone();
    window.once("launcher://close-guard-ready", move |_| guard.store(true, Ordering::Release));
    let app = window.app_handle().clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            if !ready.load(Ordering::Acquire) {
                api.prevent_close();
                approve(&app, 0);
            }
        }
    });
    let app = window.app_handle().clone();
    window.listen("launcher://close-approved", move |event| {
        if let Ok(elapsed_ms) = serde_json::from_str::<u32>(event.payload()) {
            approve(&app, elapsed_ms);
        }
    });
}

fn approve(app: &tauri::AppHandle, elapsed_ms: u32) {
    let Some(window) = app.get_webview_window("main") else { return };
    let exit = app.state::<Exit>();
    if exit.preparing.swap(true, Ordering::AcqRel) {
        return;
    }
    let state = app.state::<Arc<LauncherState>>().inner().clone();
    let elapsed = Duration::from_millis(u64::from(elapsed_ms.min(86_400_000)));
    let clock = exit.start(state.data_dir.join("logs"), "settings", elapsed);
    clock.step("save-queue");
    tauri::async_runtime::spawn(async move {
        if !finish_window_close(&window, state, clock).await {
            blocked(window.app_handle());
        }
    });
}

/// Wait before destroying the only window. A deadline cancels the close,
/// never the write. The blocking worker cannot close a window on a late result.
async fn finish_window_close(window: &tauri::WebviewWindow, state: Arc<LauncherState>, clock: Arc<Watch>) -> bool {
    clock.step("server-start");
    // A spawn holds this gate through process creation and writing its record.
    // Stop before destroying the last recoverable window.
    let servers = window.state::<Arc<ServerRegistry>>();
    if !servers.reserve_exit() {
        return false;
    }
    if servers.any_running() {
        clock.step("server-stop");
        if !servers.shutdown(Duration::from_secs(30)).await {
            return false;
        }
    }
    clock.step("save-queue");
    let worker = clock.clone();
    state.set_closing(true);
    let writer = state.clone();
    let prepare = tauri::async_runtime::spawn_blocking(move || finish_saves(&writer, &worker));
    if !matches!(tokio::time::timeout(Duration::from_secs(5), prepare).await, Ok(Ok(true))) {
        state.set_closing(false);
        servers.cancel_exit();
        return false;
    }
    clock.step("window-destroy");
    if window.destroy().is_err() {
        state.set_closing(false);
        servers.cancel_exit();
        return false;
    }
    true
}

fn finish_saves(state: &LauncherState, clock: &Watch) -> bool {
    clock.step("profile-save");
    if !state.wait_for_save() {
        return false;
    }
    #[cfg(windows)]
    {
        clock.step("game-checkpoint");
        crate::processes::checkpoint_games(state)
    }
    #[cfg(not(windows))]
    true
}

pub(crate) fn blocked(handle: &tauri::AppHandle) {
    let exit = handle.state::<Exit>();
    exit.cancel();
    exit.preparing.store(false, Ordering::Release);
    let _ = handle.emit_to("main", "launcher://close-blocked", ());
}

pub(crate) fn destroyed(handle: &tauri::AppHandle, label: &str) {
    step(handle, "window-sessions");
    let sessions = handle.state::<Arc<crate::assistant::session::Sessions>>().inner().clone();
    let label = label.to_owned();
    bounded(Duration::from_millis(200), move || sessions.close_window(&label));
    step(handle, "window-teardown");
}

pub(crate) fn finish(handle: &tauri::AppHandle) {
    let state = handle.state::<Arc<LauncherState>>().inner().clone();
    let clock = handle.state::<Exit>().start(state.data_dir.join("logs"), "exit", Duration::ZERO);
    clock.step("notifications");
    crate::notifications::clear_on_exit(handle);
    clock.step("mcp-stop");
    let mcp = handle.state::<Arc<crate::assistant::McpService>>().inner().clone();
    bounded(Duration::from_millis(300), move || { mcp.stop(); });
    clock.step("download-events");
    bounded(Duration::from_millis(100), move || state.control.unbind_events());
    clock.step("tauri-cleanup");
    if clock.start.elapsed() > SLOW {
        bounded(Duration::from_millis(100), move || clock.report());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aurora_review_drains_the_writer_and_excludes_late_writes() {
        use std::sync::mpsc::channel;
        let directory = crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            directory.path().to_owned(), Default::default(), crate::storage::test_client(),
        ));
        let exit = Exit::default();
        let clock = exit.start(directory.path().join("logs"), "settings", Duration::ZERO);
        let writer = state.clone();
        let (entered, saving) = channel();
        let (release, held) = channel();
        let save = std::thread::spawn(move || {
            writer.update(|data| {
                entered.send(()).unwrap();
                held.recv_timeout(Duration::from_secs(10)).unwrap();
                data.config.check_for_updates = !data.config.check_for_updates;
                Ok(())
            }).unwrap();
        });
        saving.recv_timeout(Duration::from_secs(10)).unwrap();
        let (done, wait) = channel();
        state.set_closing(true);
        let closing = state.clone();
        let drain = std::thread::spawn(move || {
            assert!(finish_saves(&closing, &clock));
            done.send(()).unwrap();
        });
        assert!(wait.recv_timeout(Duration::from_millis(50)).is_err());
        release.send(()).unwrap();
        save.join().unwrap();
        drain.join().unwrap();
        wait.try_recv().unwrap();
        assert!(directory.path().join("state.json").is_file());
        assert!(state.update(|_| Ok(())).is_err());
        assert!(state.save().is_err());
        state.set_closing(false);
        state.update(|_| Ok(())).unwrap();
        state.save().unwrap();
    }

    #[test]
    fn aurora_watchdog_reports_a_blocked_exit_once_in_the_launcher_log() {
        let directory = crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let log = directory.path().join("launcher-current.log");
        let exit = Exit::default();
        let clock = exit.start(directory.path().to_owned(), "settings", Duration::from_millis(30));
        clock.step("server-stop");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if std::fs::read_to_string(&log).is_ok_and(|text| text.contains("slowest=server-stop")) {
                break;
            }
            assert!(Instant::now() < deadline, "no watch report");
            std::thread::sleep(Duration::from_millis(25));
        }
        clock.step("tauri-cleanup");
        clock.report();
        let record = std::fs::read_to_string(log).unwrap();
        eprintln!("{record}");
        assert_eq!(record.lines().count(), 1);
        assert!(record.contains("current=server-stop"));
    }
}
