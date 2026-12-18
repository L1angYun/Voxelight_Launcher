use futures_util::{future::Either, pin_mut, FutureExt};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::{
    io,
    process::ExitStatus,
    time::{Duration, Instant},
};
use tokio::{
    process::Child,
    sync::{mpsc, oneshot, watch, Mutex},
};

const STOP_ERROR: &str = "无法确认或结束游戏进程";
const CLOSE_GRACE: Duration = Duration::from_secs(8);
/// An exit this soon after a delivered close request was asked for (slow world saves
/// included). A game that keeps running past it and exits later ended on its own.
const REQUESTED_STOP_WINDOW: Duration = Duration::from_secs(120);

pub(crate) const GRAPHICS_STARTUP_LIMIT: Duration = Duration::from_secs(60);

/// The exit hint for a crash while the graphics library loads; see `GameExit::graphics_load_hint`.
pub(crate) const GRAPHICS_LOAD_RACE: &str = "graphicsLibraryRace";

/// How an owned game process ended.
pub(crate) struct GameExit {
    status: Option<ExitStatus>,
    /// True when the launcher killed the game, or it exited within the window after a close
    /// request the launcher delivered, so a non-zero code is not reported as a crash.
    pub requested_stop: bool,
}

impl GameExit {
    pub fn code(&self) -> Option<i32> {
        self.status.as_ref().and_then(ExitStatus::code)
    }

    pub fn success(&self) -> bool {
        self.status.as_ref().is_some_and(ExitStatus::success)
    }

    /// Names the crash of LWJGL 3.1.6 through 3.3.4 while Windows loads `lwjgl.dll`: a thread that
    /// ends in that moment runs the library's `DllMain` before the library knows the Java VM,
    /// which ends the game with an access violation and no crash report. Threads of mods (a
    /// helper process's log readers, for one) can end there by chance, so a new start usually
    /// works. `at_risk` reflects the game's LWJGL version. A graphics log marker or a
    /// visible GLFW window sets `graphics_started` once the library has loaded.
    pub fn graphics_load_hint(&self, at_risk: bool, graphics_started: bool, elapsed: Duration) -> Option<&'static str> {
        const ACCESS_VIOLATION: i32 = 0xC000_0005_u32 as i32;
        (at_risk && elapsed < GRAPHICS_STARTUP_LIMIT && !graphics_started
            && !self.requested_stop && self.code() == Some(ACCESS_VIOLATION))
            .then_some(GRAPHICS_LOAD_RACE)
    }

    /// The launcher://game-exit payload.
    pub fn event_payload(&self, game_id: &str, pid: u32, hint: Option<&str>) -> serde_json::Value {
        let mut payload = serde_json::json!({
            "gameId": game_id,
            "pid": pid,
            "code": self.code(),
            "requestedStop": self.requested_stop,
        });
        if let Some(hint) = hint {
            payload["hint"] = hint.into();
        }
        payload
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum StopStatus {
    Stopped,
    ForceRequired,
    Declined,
}

#[derive(Serialize, Clone)]
pub(crate) struct StopResult {
    pub status: StopStatus,
}

type StopReply = Result<StopStatus, String>;

pub(crate) struct StopHandle {
    requests: mpsc::Sender<(bool, oneshot::Sender<StopReply>)>,
    pub authorization: Mutex<()>,
    pub force_required: Arc<AtomicBool>,
    completion: watch::Receiver<Option<bool>>,
}

impl StopHandle {
    pub async fn request(&self, force: bool) -> StopReply {
        let (reply, receive) = oneshot::channel();
        if self.requests.send((force, reply)).await.is_err() {
            // The actor already exited; this handle can never be retargeted.
            return self.completed();
        }
        match receive.await {
            Ok(result) => result,
            Err(_) => self.completed(),
        }
    }

    pub fn completion_status(&self) -> Option<StopReply> {
        self.completion.borrow().map(|success| {
            if success {
                Ok(StopStatus::Stopped)
            } else {
                Err(STOP_ERROR.into())
            }
        })
    }

    fn completed(&self) -> StopReply {
        self.completion_status()
            .unwrap_or_else(|| Err(STOP_ERROR.into()))
    }
}

enum GameChild {
    Spawned(Child),
    #[cfg(windows)]
    Recovered(std::os::windows::io::OwnedHandle),
}

impl GameChild {
    #[cfg(windows)]
    fn raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        use std::os::windows::io::AsRawHandle;
        match self {
            Self::Spawned(child) => child.raw_handle(),
            Self::Recovered(handle) => Some(handle.as_raw_handle()),
        }
    }

    fn start_kill(&mut self) -> io::Result<()> {
        match self {
            Self::Spawned(child) => child.start_kill(),
            #[cfg(windows)]
            Self::Recovered(handle) => {
                use std::os::windows::io::AsRawHandle;
                use windows::Win32::{Foundation::HANDLE, System::Threading::TerminateProcess};
                // Only the handle checked at startup can be terminated.
                unsafe { TerminateProcess(HANDLE(handle.as_raw_handle()), 1) }
                    .map_err(io::Error::other)
            }
        }
    }
}

#[cfg(windows)]
async fn wait_handle(child: &GameChild) -> Option<ExitStatus> {
    use std::os::windows::process::ExitStatusExt;
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::Threading::{GetExitCodeProcess, WaitForSingleObject},
    };
    // A failed query does not prove the process has exited.
    loop {
        if let Some(raw) = child.raw_handle() {
            let handle = HANDLE(raw);
            if unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
                let mut code = 0;
                return unsafe { GetExitCodeProcess(handle, &mut code) }.ok()
                    .map(|_| ExitStatus::from_raw(code));
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[derive(Default)]
struct ExitWait {
    errors: u8,
    #[cfg(test)]
    fail_wait: bool,
}

impl ExitWait {
    async fn wait(&mut self, child: &mut GameChild) -> Option<ExitStatus> {
        loop {
            #[cfg(windows)]
            if self.errors >= 2 || matches!(child, GameChild::Recovered(_)) {
                let status = wait_handle(child).await;
                return if self.errors == 0 { status } else { None };
            }
            let result = match child {
                GameChild::Spawned(process) => {
                    #[cfg(test)]
                    if self.fail_wait {
                        Err(io::Error::other("simulated wait failure"))
                    } else {
                        process.wait().await
                    }
                    #[cfg(not(test))]
                    process.wait().await
                }
                #[cfg(windows)]
                GameChild::Recovered(_) => unreachable!(),
            };
            match result {
                Ok(status) => return (self.errors == 0).then_some(status),
                Err(error) => {
                    if self.errors == 0 {
                        eprintln!("[voxelight/game] retrying child wait: {error}");
                    }
                    self.errors = self.errors.saturating_add(1);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
        }
    }
}

pub(crate) struct GameProcess {
    child: GameChild,
    pub graphics_watch: Option<(Instant, Arc<AtomicBool>)>,
    wait: ExitWait,
    requests: mpsc::Receiver<(bool, oneshot::Sender<StopReply>)>,
    force_required: Arc<AtomicBool>,
    completion: watch::Sender<Option<bool>>,
}

impl GameProcess {
    pub fn new(child: Child) -> (Self, StopHandle) {
        Self::owned(GameChild::Spawned(child))
    }

    #[cfg(windows)]
    pub async fn abort_launch(child: Child) {
        let (mut process, _) = Self::new(child);
        let _ = process.child.start_kill();
        process.wait().await;
    }

    #[cfg(windows)]
    pub fn recover(pid: u32, created: u64) -> io::Result<Option<(Self, StopHandle)>> {
        Ok(crate::process_output::scratch_owner::open_game(pid, created)?
            .map(|handle| Self::owned(GameChild::Recovered(handle))))
    }

    fn owned(child: GameChild) -> (Self, StopHandle) {
        let (sender, receiver) = mpsc::channel(1);
        let (completion, observe_completion) = watch::channel(None);
        let force_required = Arc::new(AtomicBool::new(false));
        (
            Self {
                child,
                wait: ExitWait::default(),
                graphics_watch: None,
                requests: receiver,
                force_required: force_required.clone(),
                completion,
            },
            StopHandle {
                requests: sender,
                authorization: Mutex::new(()),
                force_required,
                completion: observe_completion,
            },
        )
    }

    pub async fn wait(self) -> GameExit {
        self.wait_with(request_window_close, CLOSE_GRACE, REQUESTED_STOP_WINDOW)
            .await
    }

    async fn wait_with(
        mut self,
        request_close: impl Fn(&GameChild) -> bool,
        grace: Duration,
        stop_window: Duration,
    ) -> GameExit {
        let result = self.run(request_close, grace, stop_window).await;
        self.completion.send_replace(Some(true));
        result
    }

    async fn run(
        &mut self,
        request_close: impl Fn(&GameChild) -> bool,
        grace: Duration,
        stop_window: Duration,
    ) -> GameExit {
        let mut close_requested: Option<Instant> = None;
        let exit = |status, close_requested: Option<Instant>| GameExit {
            status,
            requested_stop: close_requested.is_some_and(|at| at.elapsed() <= stop_window),
        };
        loop {
            let mut watch_window = false;
            #[cfg(windows)]
            if let Some((start, graphics)) = &self.graphics_watch {
                if start.elapsed() < GRAPHICS_STARTUP_LIMIT && !graphics.load(Ordering::Acquire) {
                    if visit_window(&self.child, false) {
                        graphics.store(true, Ordering::Release);
                    } else {
                        watch_window = true;
                    }
                }
            }
            let request = {
                let exited = self.wait.wait(&mut self.child);
                let request = self.requests.recv();
                pin_mut!(exited, request);
                let next = futures_util::future::select(exited, request);
                let ready = if watch_window {
                    let Ok(ready) = tokio::time::timeout(Duration::from_millis(500), next).await else {
                        continue;
                    };
                    ready
                } else {
                    next.await
                };
                match ready {
                    Either::Left((status, _)) => return exit(status, close_requested),
                    Either::Right((request, _)) => request,
                }
            };
            let Some((force, reply)) = request else {
                // Losing the webview/registry must not terminate someone's running game.
                return exit(self.wait.wait(&mut self.child).await, close_requested);
            };
            if force {
                if !self.force_required.load(Ordering::Acquire) {
                    let _ = reply.send(Ok(StopStatus::ForceRequired));
                    continue;
                }
                if let Err(error) = self.child.start_kill() {
                    if let Some(status) = self.wait.wait(&mut self.child).now_or_never() {
                        let _ = reply.send(Ok(StopStatus::Stopped));
                        return exit(status, close_requested);
                    }
                    let _ = reply.send(Err(STOP_ERROR.into()));
                    eprintln!("[voxelight/game] owned stop failed: {error}");
                    continue;
                }
                let status = self.wait.wait(&mut self.child).await;
                let _ = reply.send(Ok(StopStatus::Stopped));
                return GameExit { status, requested_stop: true };
            }
            if request_close(&self.child) {
                close_requested = Some(Instant::now());
                if let Ok(status) = tokio::time::timeout(grace, self.wait.wait(&mut self.child)).await {
                    let _ = reply.send(Ok(StopStatus::Stopped));
                    return GameExit { status, requested_stop: true };
                }
            }
            self.force_required.store(true, Ordering::Release);
            let _ = reply.send(Ok(StopStatus::ForceRequired));
        }
    }
}

#[cfg(windows)]
fn request_window_close(child: &GameChild) -> bool {
    visit_window(child, true)
}

#[cfg(windows)]
fn visit_window(child: &GameChild, close: bool) -> bool {
    use windows::core::BOOL;
    use windows::Win32::{
        Foundation::{
            CloseHandle, CompareObjectHandles, HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM,
        },
        System::Threading::{
            GetProcessId, OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
            WM_CLOSE,
        },
    };

    let Some(raw) = child.raw_handle() else {
        return false;
    };
    let source = HANDLE(raw);
    let pid = unsafe { GetProcessId(source) };
    if pid == 0 {
        return false;
    }

    struct Visit {
        source: HANDLE,
        pid: u32,
        close: bool,
        found: bool,
    }

    // EnumWindows is synchronous: Visit belongs to visit_window for
    // the full callback lifetime. The associated GameChild owns the source handle.
    unsafe extern "system" fn request(hwnd: HWND, context: LPARAM) -> BOOL {
        let visit = unsafe { &mut *(context.0 as *mut Visit) };
        if !unsafe { IsWindowVisible(hwnd).as_bool() } {
            return BOOL(1);
        }
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if thread == 0 || pid != visit.pid {
            return BOOL(1);
        }
        // A loader can show a Swing splash before LWJGL loads. Only a GLFW
        // window confirms graphics, but all owned windows can receive WM_CLOSE.
        if !visit.close {
            let mut class = [0u16; 64];
            let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
            if !class[..len].iter().copied().eq("GLFW30".encode_utf16()) {
                return BOOL(1);
            }
        }
        // Access by PID here only checks the window's owner against the actual
        // child handle; a numeric PID is never used for process termination.
        let Ok(owner) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return BOOL(1);
        };
        let matches = unsafe { CompareObjectHandles(visit.source, owner).as_bool() };
        let _ = unsafe { CloseHandle(owner) };
        let mut checked = 0;
        if matches
            && unsafe { WaitForSingleObject(visit.source, 0) } == WAIT_TIMEOUT
            && unsafe { GetWindowThreadProcessId(hwnd, Some(&mut checked)) } == thread
            && checked == visit.pid
            && (!visit.close || unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok() })
        {
            visit.found = true;
        }
        BOOL(1)
    }

    let mut visit = Visit {
        source,
        pid,
        close,
        found: false,
    };
    let _ = unsafe { EnumWindows(Some(request), LPARAM((&mut visit as *mut Visit) as isize)) };
    visit.found
}

#[cfg(not(windows))]
fn request_window_close(_: &GameChild) -> bool {
    // A stdio pipe is not a Minecraft client quit protocol. Let the player exit
    // in-game, or explicitly confirm force against the handle owned here.
    false
}

#[cfg(test)]
mod stop_request_tests {
    use super::*;
    use std::{fs, path::Path, process::Stdio};

    const SLEEP_FIXTURE_DIR: &str = "VOXELIGHT_STOP_FLAG_TEST_DIR";

    #[test]
    fn stop_flag_child_fixture() {
        let Some(directory) = std::env::var_os(SLEEP_FIXTURE_DIR) else {
            return;
        };
        let directory = std::path::PathBuf::from(directory);
        fs::write(directory.join("ready"), b"stop flag fixture").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        while !directory.join("exit").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    async fn spawn_fixture() -> (std::path::PathBuf, Child) {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/process-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        let child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "game_process::stop_request_tests::stop_flag_child_fixture"])
            .env(SLEEP_FIXTURE_DIR, &directory)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !directory.join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        (directory, child)
    }

    const GRACE: Duration = Duration::from_millis(20);
    const WINDOW: Duration = Duration::from_secs(60);

    #[cfg(windows)]
    #[test]
    fn failed_wait_keeps_stop_available_until_confirmed_exit() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for force in [false, true] {
                let (directory, child) = spawn_fixture().await;
                let (mut actor, owner) = GameProcess::new(child);
                actor.wait.fail_wait = true;
                let mut wait = tokio::spawn(actor.wait_with(|_| false, GRACE, WINDOW));
                assert!(tokio::time::timeout(Duration::from_millis(200), &mut wait).await.is_err());
                assert!(owner.completion_status().is_none());
                if force {
                    assert_eq!(owner.request(false).await.unwrap(), StopStatus::ForceRequired);
                    assert_eq!(owner.request(true).await.unwrap(), StopStatus::Stopped);
                } else {
                    fs::write(directory.join("exit"), b"exit").unwrap();
                }
                let exit = tokio::time::timeout(Duration::from_secs(3), wait).await.unwrap().unwrap();
                assert_eq!(exit.requested_stop, force);
                assert!(exit.event_payload("game", 42, None)["code"].is_null());
                assert_eq!(owner.request(false).await.unwrap(), StopStatus::Stopped);
                fs::remove_dir_all(directory).unwrap();
            }
        });
    }

    #[test]
    fn a_confirmed_force_stop_reports_a_requested_stop() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (directory, child) = spawn_fixture().await;
            let (actor, owner) = GameProcess::new(child);
            let wait = tokio::spawn(actor.wait_with(|_| false, GRACE, WINDOW));
            assert_eq!(owner.request(false).await.unwrap(), StopStatus::ForceRequired);
            assert_eq!(owner.request(true).await.unwrap(), StopStatus::Stopped);
            let exit = wait.await.unwrap();
            assert!(!exit.success());
            assert!(exit.requested_stop);
            let payload = exit.event_payload("g-1", 42, None);
            assert_eq!(payload["gameId"], "g-1");
            assert_eq!(payload["pid"], 42);
            assert_eq!(payload["code"], serde_json::json!(exit.code()));
            assert_eq!(payload["requestedStop"], true);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn an_exit_soon_after_a_delivered_close_request_is_requested() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (directory, child) = spawn_fixture().await;
            let (actor, owner) = GameProcess::new(child);
            let wait = tokio::spawn(actor.wait_with(|_| true, GRACE, WINDOW));
            assert_eq!(owner.request(false).await.unwrap(), StopStatus::ForceRequired);
            fs::write(directory.join("exit"), b"exit").unwrap();
            let exit = wait.await.unwrap();
            assert!(exit.success());
            assert!(exit.requested_stop);
            assert_eq!(exit.event_payload("g-2", 7, None)["requestedStop"], true);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn a_game_that_outlives_its_close_request_window_exits_on_its_own() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (directory, child) = spawn_fixture().await;
            let (actor, owner) = GameProcess::new(child);
            let wait = tokio::spawn(actor.wait_with(|_| true, GRACE, Duration::from_millis(100)));
            // The close request reached the game, it kept running and the user declined force.
            assert_eq!(owner.request(false).await.unwrap(), StopStatus::ForceRequired);
            tokio::time::sleep(Duration::from_millis(400)).await;
            fs::write(directory.join("exit"), b"exit").unwrap();
            let exit = wait.await.unwrap();
            assert!(!exit.requested_stop);
            assert_eq!(exit.event_payload("g-3", 8, None)["requestedStop"], false);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[test]
    fn an_exit_after_an_undelivered_close_request_is_not_requested() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (directory, child) = spawn_fixture().await;
            let (actor, owner) = GameProcess::new(child);
            let wait = tokio::spawn(actor.wait_with(|_| false, GRACE, WINDOW));
            assert_eq!(owner.request(false).await.unwrap(), StopStatus::ForceRequired);
            fs::write(directory.join("exit"), b"exit").unwrap();
            assert!(!wait.await.unwrap().requested_stop);
            fs::remove_dir_all(directory).unwrap();
        });
    }

    #[cfg(windows)]
    #[test]
    fn h1_a_silent_gameplay_crash_must_not_restart_java() {
        use std::os::windows::process::ExitStatusExt;
        let crash = GameExit {
            status: Some(ExitStatus::from_raw(0xC000_0005)),
            requested_stop: false,
        };
        let elapsed = Duration::from_secs(300);
        assert_eq!(crash.graphics_load_hint(true, false, elapsed), None, "silent after {elapsed:?}");
    }

    #[cfg(windows)]
    #[test]
    fn an_access_violation_before_the_graphics_backend_names_the_library_load_race() {
        use std::os::windows::process::ExitStatusExt;
        let exit = |code: u32, requested_stop| GameExit { status: Some(ExitStatus::from_raw(code)), requested_stop };
        let crash = exit(0xC000_0005, false);
        assert_eq!(crash.graphics_load_hint(true, false, Duration::from_secs(3)), Some(GRAPHICS_LOAD_RACE));
        let payload = crash.event_payload("g-5", 10, crash.graphics_load_hint(true, false, Duration::from_secs(3)));
        assert_eq!(payload["hint"], "graphicsLibraryRace");
        // The backend line came, so the library had loaded; or this LWJGL checks first.
        assert_eq!(crash.graphics_load_hint(true, true, Duration::from_secs(3)), None);
        assert_eq!(crash.graphics_load_hint(false, false, Duration::from_secs(3)), None);
        assert_eq!(exit(0xC000_0005, true).graphics_load_hint(true, false, Duration::from_secs(3)), None);
        assert_eq!(exit(1, false).graphics_load_hint(true, false, Duration::from_secs(3)), None);
        assert!(exit(1, false).event_payload("g-6", 11, None).get("hint").is_none());
    }

    #[test]
    fn an_exit_without_a_stop_request_is_not_requested() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let (directory, child) = spawn_fixture().await;
            let (actor, _owner) = GameProcess::new(child);
            let wait = tokio::spawn(actor.wait_with(|_| true, GRACE, WINDOW));
            fs::write(directory.join("exit"), b"exit").unwrap();
            let exit = wait.await.unwrap();
            assert!(exit.success());
            assert!(!exit.requested_stop);
            assert_eq!(exit.event_payload("g-4", 9, None)["requestedStop"], false);
            fs::remove_dir_all(directory).unwrap();
        });
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{fs, path::Path, process::Stdio};

    const GUI_FIXTURE_DIR: &str = "VOXELIGHT_M09_GUI_TEST_DIR";
    const GUI_FIXTURE_CLASS: &str = "VOXELIGHT_GUI_TEST_CLASS";

    #[test]
    fn close_window_child_fixture() {
        let Some(directory) = std::env::var_os(GUI_FIXTURE_DIR) else {
            return;
        };
        use windows::{
            core::w,
            Win32::{
                Foundation::{HWND, LPARAM, LRESULT, WPARAM},
                UI::WindowsAndMessaging::{
                    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
                    PostQuitMessage, RegisterClassW, TranslateMessage, HCURSOR, MSG, PM_REMOVE,
                    WM_CLOSE, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_EX_TOOLWINDOW,
                    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
                },
            },
        };

        unsafe extern "system" fn window(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            match msg {
                WM_CLOSE => {
                    if let Some(directory) = std::env::var_os(GUI_FIXTURE_DIR) {
                        let _ = fs::write(Path::new(&directory).join("close"), b"WM_CLOSE");
                    }
                    let _ = unsafe { DestroyWindow(hwnd) };
                    LRESULT(0)
                }
                WM_DESTROY => {
                    unsafe { PostQuitMessage(0) };
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
            }
        }

        let class = match std::env::var(GUI_FIXTURE_CLASS).unwrap().as_str() {
            "GLFW30" => w!("GLFW30"),
            "SunAwtFrame" => w!("SunAwtFrame"),
            _ => panic!("unexpected fixture class"),
        };
        let registration = WNDCLASSW {
            lpfnWndProc: Some(window),
            hCursor: HCURSOR::default(),
            lpszClassName: class,
            ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassW(&registration) }, 0);
        let _window = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class,
                w!("Voxelight test fixture"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                -30_000,
                -30_000,
                128,
                128,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        fs::write(Path::new(&directory).join("ready"), b"owned GUI fixture").unwrap();
        let timeout = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < timeout {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() } {
                if message.message == WM_QUIT {
                    return;
                }
                let _ = unsafe { TranslateMessage(&message) };
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("fixture did not receive its close request");
    }

    #[test]
    fn m09_close_requests_are_delivered_to_an_owned_gui_and_allow_normal_exit() {
        check_owned_window("GLFW30", true);
    }

    #[test]
    fn follow_swing_loader_window_keeps_graphics_retry_armed_and_allows_stop() {
        check_owned_window("SunAwtFrame", false);
    }

    fn check_owned_window(class: &str, expect_graphics: bool) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/process-tests")
                .join(uuid::Uuid::new_v4().to_string());
            fs::create_dir_all(&directory).unwrap();
            let child = tokio::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "game_process::tests::close_window_child_fixture"])
                .env(GUI_FIXTURE_DIR, &directory)
                .env(GUI_FIXTURE_CLASS, class)
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let (mut actor, owner) = GameProcess::new(child);
            let graphics = Arc::new(AtomicBool::new(false));
            actor.graphics_watch = Some((Instant::now(), graphics.clone()));
            // Start the watcher after creation so its first probe sees the visible window.
            tokio::time::timeout(Duration::from_secs(2), async {
                while !directory.join("ready").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let wait = tokio::spawn(actor.wait_with(
                request_window_close,
                Duration::from_secs(2),
                REQUESTED_STOP_WINDOW,
            ));
            assert!(!directory.join("close").exists(), "observing the window must not close it");
            assert_eq!(owner.request(false).await.unwrap(), StopStatus::Stopped);
            let exit = wait.await.unwrap();
            assert!(exit.success());
            assert!(exit.requested_stop);
            assert_eq!(fs::read(directory.join("close")).unwrap(), b"WM_CLOSE");
            fs::remove_dir_all(directory).unwrap();
            assert_eq!(graphics.load(Ordering::Acquire), expect_graphics, "{class}");
        });
    }
}
