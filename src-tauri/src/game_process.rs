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
async fn wait_handle(child: &GameChild, probe: Option<&crate::game_output::Probe>) -> Option<ExitStatus> {
    use std::os::windows::process::ExitStatusExt;
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0},
        System::Threading::{GetExitCodeProcess, WaitForSingleObject},
    };
    // A failed query does not prove the process has exited.
    let mut requested = 0;
    loop {
        if let Some(raw) = child.raw_handle() {
            let handle = HANDLE(raw);
            if unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0 {
                let mut code = 0;
                return unsafe { GetExitCodeProcess(handle, &mut code) }.ok()
                    .map(|_| ExitStatus::from_raw(code));
            }
        }
        let interval = Duration::from_millis(250);
        if let Some(probe) = probe {
            probe.idle(requested);
            if let Ok(generation) = tokio::time::timeout(interval, close_request(probe, requested)).await {
                requested = generation;
            }
        } else {
            tokio::time::sleep(interval).await;
        }
    }
}

#[derive(Default)]
struct ExitWait {
    output: Option<Arc<crate::game_output::Probe>>,
    errors: u8,
    #[cfg(test)]
    fail_wait: bool,
}

async fn close_request(probe: &crate::game_output::Probe, observed: u64) -> u64 {
    std::future::poll_fn(|cx| {
        let generation = probe.register(cx);
        if generation > observed {
            std::task::Poll::Ready(generation)
        } else {
            std::task::Poll::Pending
        }
    }).await
}

impl ExitWait {
    // Re-check the owned child on every close request. A completed child can
    // still have a pending async wait notification on Windows.
    async fn spawned(&self, child: &mut Child) -> io::Result<ExitStatus> {
        let Some(probe) = &self.output else { return child.wait().await };
        let mut observed = 0;
        loop {
            let request = close_request(probe, observed);
            let generation = {
                let exited = child.wait();
                pin_mut!(exited, request);
                match futures_util::future::select(exited, request).await {
                    Either::Left((result, _)) => return result,
                    Either::Right((generation, _)) => generation,
                }
            };
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            probe.idle(generation);
            observed = generation;
        }
    }

    async fn wait(&mut self, child: &mut GameChild) -> Option<ExitStatus> {
        loop {
            #[cfg(windows)]
            if self.errors >= 2 || matches!(child, GameChild::Recovered(_)) {
                let status = wait_handle(child, self.output.as_deref()).await;
                return if self.errors == 0 { status } else { None };
            }
            let result = match child {
                GameChild::Spawned(process) => {
                    #[cfg(test)]
                    if self.fail_wait {
                        Err(io::Error::other("simulated wait failure"))
                    } else {
                        self.spawned(process).await
                    }
                    #[cfg(not(test))]
                    self.spawned(process).await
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

    pub(crate) fn observe_close(&mut self, probe: Arc<crate::game_output::Probe>) {
        self.wait.output = Some(probe);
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
            SC_CLOSE, WM_CLOSE, WM_SYSCOMMAND,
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
        let mut class = [0u16; 64];
        let len = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
        let class = &class[..len];
        // A loader can show a Swing splash before LWJGL loads. Only a GLFW
        // window confirms graphics.
        if !visit.close && !class.iter().copied().eq("GLFW30".encode_utf16()) {
            return BOOL(1);
        }
        // LWJGL 2 sets its close flag on SC_CLOSE. A direct WM_CLOSE can destroy
        // the window while leaving the game's render loop running.
        let (message, param) = if class.iter().copied().eq("LWJGL".encode_utf16()) {
            (WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize))
        } else {
            (WM_CLOSE, WPARAM(0))
        };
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
            && (!visit.close || unsafe { PostMessageW(Some(hwnd), message, param, LPARAM(0)).is_ok() })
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
mod stop_request_tests;

#[cfg(all(test, windows))]
mod tests;
