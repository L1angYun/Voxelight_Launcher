//! The shutdown clock runs independently of Tauri, including while Windows
//! is disposing of the webview after the last callback.

use crate::exit_timing::{bounded, Timing, RENDERER_LIMIT};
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
    requested: AtomicBool,
    registered: AtomicBool,
    preparing: AtomicBool,
}

struct Watch {
    timing: Mutex<Timing>,
    logs: PathBuf,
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
    fn start(&self, logs: PathBuf, step: &'static str) -> Arc<Watch> {
        let mut watch = self.watch.lock().unwrap_or_else(|e| e.into_inner());
        watch.get_or_insert_with(|| {
            let clock = Arc::new(Watch { timing: Mutex::new(Timing::new(step, Instant::now())), logs });
            let weak = Arc::downgrade(&clock);
            // A wedged event loop or async runtime must not silence the report.
            let _ = std::thread::Builder::new().name("exit-watch".into()).spawn(move || {
                while let Some(clock) = weak.upgrade() {
                    clock.report();
                    let left = clock.timing.lock().unwrap_or_else(|e| e.into_inner()).remaining(Instant::now());
                    let Some(delay) = left else { break };
                    drop(clock);
                    std::thread::sleep(delay);
                }
            });
            clock
        }).clone()
    }

    fn expire_renderer(&self, clock: &Watch) -> bool {
        let mut watch = self.watch.lock().unwrap_or_else(|e| e.into_inner());
        if watch.as_deref().is_some_and(|current| std::ptr::eq(current, clock))
            && clock.timing.lock().unwrap_or_else(|e| e.into_inner()).renderer_expired(Instant::now())
            && self.requested.swap(false, Ordering::AcqRel)
        {
            watch.take();
            return true;
        }
        false
    }

    fn begin_preparation(&self) -> bool {
        self.registered.load(Ordering::Acquire)
            && self.requested.swap(false, Ordering::AcqRel)
            && !self.preparing.swap(true, Ordering::AcqRel)
    }

    fn cancel(&self) {
        self.requested.store(false, Ordering::Release);
        self.watch.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

pub(crate) fn step(handle: &tauri::AppHandle, name: &'static str) {
    let state = handle.state::<Arc<LauncherState>>();
    handle.state::<Exit>().start(state.data_dir.join("logs"), name).step(name);
}

/// The main window answers a native close request once its save guard agrees.
pub(crate) fn listen(window: &tauri::WebviewWindow) {
    // Never infer approval from a missing renderer. Queue an early close
    // until React has installed both its guard and its cancellation listener.
    let app = window.app_handle().clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let exit = app.state::<Exit>();
            if exit.preparing.load(Ordering::Acquire) { return; }
            let logs = app.state::<Arc<LauncherState>>().data_dir.join("logs");
            let clock = Arc::downgrade(&exit.start(logs, "renderer"));
            exit.requested.store(true, Ordering::SeqCst);
            let registered = exit.registered.load(Ordering::SeqCst);
            // Queue delivery outside the native window callback. If the page
            // never answers, withdraw this attempt without touching its data.
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if registered && app.emit_to("main", "launcher://close-requested", ()).is_err() {
                    blocked(&app);
                    return;
                }
                tokio::time::sleep(RENDERER_LIMIT).await;
                if let Some(clock) = clock.upgrade() {
                    if app.state::<Exit>().expire_renderer(&clock) {
                        let _ = app.emit_to("main", "launcher://close-blocked", ());
                    }
                }
            });
        }
    });
    let app = window.app_handle().clone();
    window.listen("launcher://close-guard-ready", move |_| {
        let exit = app.state::<Exit>();
        exit.registered.store(true, Ordering::SeqCst);
        let _ = app.emit_to("main", "launcher://close-guard-ack", exit.requested.load(Ordering::SeqCst));
    });
    let app = window.app_handle().clone();
    window.listen("launcher://close-stage", move |event| {
        let exit = app.state::<Exit>();
        if exit.preparing.load(Ordering::Acquire) { return; }
        match serde_json::from_str::<&str>(event.payload()) {
            Ok("server-lookup") => step(&app, "server-lookup"),
            Ok("renderer") => step(&app, "renderer"),
            Ok("settings") => step(&app, "settings"),
            Ok("decision") => step(&app, "decision"),
            Ok("cancel") => exit.cancel(),
            _ => {}
        }
    });
    let app = window.app_handle().clone();
    window.listen("launcher://close-approved", move |_| approve(&app));
}

fn approve(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else { return };
    let exit = app.state::<Exit>();
    if !exit.begin_preparation() {
        // A renderer can wake and answer a request that already expired.
        if !exit.preparing.load(Ordering::Acquire) {
            blocked(app);
        }
        return;
    }
    let state = app.state::<Arc<LauncherState>>().inner().clone();
    let clock = exit.start(state.data_dir.join("logs"), "save-queue");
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
    let clock = handle.state::<Exit>().start(state.data_dir.join("logs"), "exit");
    clock.step("notifications");
    crate::notifications::clear_on_exit(handle);
    clock.step("mcp-stop");
    let mcp = handle.state::<Arc<crate::assistant::McpService>>().inner().clone();
    bounded(Duration::from_millis(300), move || { mcp.stop(); });
    clock.step("download-events");
    bounded(Duration::from_millis(100), move || state.control.unbind_events());
    clock.step("tauri-cleanup");
    let due = clock.timing.lock().unwrap_or_else(|e| e.into_inner()).due(Instant::now());
    if due {
        bounded(Duration::from_millis(100), move || clock.report());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aurora_requires_registration_and_approval_for_each_close() {
        let exit = Exit::default();
        exit.requested.store(true, Ordering::Release);
        assert!(!exit.begin_preparation());
        assert!(exit.requested.load(Ordering::Acquire));
        exit.registered.store(true, Ordering::Release);
        exit.cancel();
        assert!(!exit.begin_preparation());
        exit.requested.store(true, Ordering::Release);
        assert!(exit.begin_preparation());
        assert!(!exit.begin_preparation());
    }

    #[test]
    fn aurora_close_waits_for_an_admitted_bookmark_behind_an_operation() {
        use std::{future::Future, task::{Context, Waker}};
        let directory = crate::staging::StagingDirectory::create(
            std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let state = Arc::new(LauncherState::test_fixture(
            directory.path().to_owned(), Default::default(), crate::storage::test_client(),
        ));
        let _busy = state.operation.try_lock().unwrap();
        let bookmark = || Box::pin(crate::servers::save_server_for_state(
            &state, "Aurora", None, "Aurora".into(), "localhost".into(), false,
        ));
        let mut context = Context::from_waker(Waker::noop());
        let mut queued = bookmark();
        assert!(queued.as_mut().poll(&mut context).is_pending());
        state.set_closing(true);
        let closing = state.clone();
        let (done, wait) = std::sync::mpsc::channel();
        let drain = std::thread::spawn(move || done.send(closing.wait_for_save()).unwrap());
        assert!(wait.recv_timeout(Duration::from_millis(100)).is_err());
        assert!(matches!(bookmark().as_mut().poll(&mut context), std::task::Poll::Ready(Err(_))));
        drop(queued);
        assert!(wait.recv_timeout(Duration::from_secs(5)).unwrap());
        drain.join().unwrap();
    }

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
        let clock = exit.start(directory.path().join("logs"), "settings");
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
        let clock = exit.start(directory.path().to_owned(), "settings");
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
