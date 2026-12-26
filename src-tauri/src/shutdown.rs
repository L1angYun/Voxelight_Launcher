//! The shutdown clock runs independently of Tauri, including while Windows
//! is disposing of the webview after the last callback.

use crate::exit_timing::{bounded, Timing, SLOW};
use crate::state::LauncherState;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::Manager;

#[derive(Default)]
pub(crate) struct Exit {
    watch: Mutex<Option<Arc<Watch>>>,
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
}

pub(crate) fn step(handle: &tauri::AppHandle, name: &'static str) {
    let state = handle.state::<Arc<LauncherState>>();
    handle.state::<Exit>().start(state.data_dir.join("logs"), name, Duration::ZERO).step(name);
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
    #[cfg(windows)]
    {
        clock.step("game-checkpoint");
        crate::processes::checkpoint_games(&state);
    }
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
