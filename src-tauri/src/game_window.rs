// Game window foreground hand-off on Windows.
//
// Java is spawned in the background, so Windows refuses its first attempt to
// take the foreground and the game opens behind the maximized launcher. While
// the launcher itself is the foreground process, allow the game process to set
// the foreground window, and watch for its first visible top-level window as a
// fallback. If the player switched to another program in the meantime, the
// foreground belongs to that program and is never taken away from it.

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TopLevelWindow {
    pub handle: isize,
    pub pid: u32,
    pub visible: bool,
}

/// Whether the game window should be brought forward right now. Only the
/// launcher's own foreground window authorizes the hand-off.
pub(crate) fn should_raise_game(
    foreground_pid: Option<u32>,
    launcher_pid: u32,
    game_pid: u32,
) -> bool {
    game_pid != 0
        && launcher_pid != 0
        && launcher_pid != game_pid
        && foreground_pid == Some(launcher_pid)
}

/// The first visible top-level window belonging to `pid`, in enumeration
/// (top-to-bottom) order. Kept generic so tests can supply a fake enumerator.
pub(crate) fn find_window_by_pid<I>(windows: I, pid: u32) -> Option<isize>
where
    I: IntoIterator<Item = TopLevelWindow>,
{
    if pid == 0 {
        return None;
    }
    windows
        .into_iter()
        .find(|window| window.visible && window.pid == pid && window.handle != 0)
        .map(|window| window.handle)
}

fn raised_window_present(windows: &[TopLevelWindow], pid: u32, handle: isize) -> bool {
    handle != 0
        && windows
            .iter()
            .any(|window| window.visible && window.pid == pid && window.handle == handle)
}

/// How long the watcher waits for a first window before giving up.
const WINDOW_WAIT_LIMIT: Duration = Duration::from_secs(10 * 60);
/// The watcher polls quickly during the usual start-up time, then slowly.
const FAST_POLL_WINDOW: Duration = Duration::from_secs(30);
const FAST_POLL_INTERVAL: Duration = Duration::from_millis(30);
const SLOW_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// After raising a window, watch this long for the game replacing it.
const FOLLOW_UP_WINDOW: Duration = Duration::from_secs(60);

pub(crate) fn poll_interval(elapsed: Duration) -> Duration {
    if elapsed < FAST_POLL_WINDOW {
        FAST_POLL_INTERVAL
    } else {
        SLOW_POLL_INTERVAL
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WatchAction {
    Wait(Duration),
    Raise { handle: isize, next_poll: Duration },
    Stop,
}

/// The window hand-off state machine. It knows nothing about Win32, so tests
/// can drive it with fake clocks, window lists and foreground owners.
#[derive(Debug)]
pub(crate) struct WindowWatch {
    game_pid: u32,
    launcher_pid: u32,
    raised: Option<isize>,
    raised_at: Option<Duration>,
    stopped: bool,
}

impl WindowWatch {
    pub(crate) fn new(game_pid: u32, launcher_pid: u32) -> Self {
        Self {
            game_pid,
            launcher_pid,
            raised: None,
            raised_at: None,
            stopped: game_pid == 0 || launcher_pid == 0 || game_pid == launcher_pid,
        }
    }

    #[cfg(test)]
    pub(crate) fn stopped(&self) -> bool {
        self.stopped
    }

    /// Advance the watcher with one observation. `Raise` is returned only when
    /// the launcher owns the foreground; the caller performs the Win32 call and
    /// polls again after `next_poll`.
    pub(crate) fn observe(
        &mut self,
        elapsed: Duration,
        process_alive: bool,
        windows: &[TopLevelWindow],
        foreground_pid: Option<u32>,
    ) -> WatchAction {
        if self.stopped {
            return WatchAction::Stop;
        }
        if !process_alive {
            self.stopped = true;
            return WatchAction::Stop;
        }
        let poll = poll_interval(elapsed);
        if let Some(raised) = self.raised {
            if elapsed.saturating_sub(self.raised_at.unwrap_or(elapsed)) >= FOLLOW_UP_WINDOW {
                self.stopped = true;
                return WatchAction::Stop;
            }
            // A still-visible raised window needs no second raise. Once it is
            // gone, a newer visible top-level window of the same process gets
            // its one hand-off while the launcher is in front.
            if raised_window_present(windows, self.game_pid, raised) {
                return WatchAction::Wait(poll);
            }
            if let Some(handle) = find_window_by_pid(windows.iter().copied(), self.game_pid) {
                if handle != raised
                    && should_raise_game(foreground_pid, self.launcher_pid, self.game_pid)
                {
                    self.raised = Some(handle);
                    return WatchAction::Raise { handle, next_poll: poll };
                }
            }
            return WatchAction::Wait(poll);
        }
        if elapsed >= WINDOW_WAIT_LIMIT {
            self.stopped = true;
            return WatchAction::Stop;
        }
        if let Some(handle) = find_window_by_pid(windows.iter().copied(), self.game_pid) {
            if should_raise_game(foreground_pid, self.launcher_pid, self.game_pid) {
                self.raised = Some(handle);
                self.raised_at = Some(elapsed);
                return WatchAction::Raise { handle, next_poll: poll };
            }
        }
        WatchAction::Wait(poll)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::time::Instant;
    use windows::core::BOOL;
    use windows::Win32::{
        Foundation::{HANDLE, HWND, LPARAM, WAIT_TIMEOUT},
        System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        },
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, EnumWindows, GetForegroundWindow,
            GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow,
        },
    };

    fn foreground_pid() -> Option<u32> {
        let window = unsafe { GetForegroundWindow() };
        if window.0.is_null() {
            return None;
        }
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        (thread != 0 && pid != 0).then_some(pid)
    }

    fn enumerate_top_level_windows() -> Vec<TopLevelWindow> {
        unsafe extern "system" fn collect(window: HWND, context: LPARAM) -> BOOL {
            let windows = unsafe { &mut *(context.0 as *mut Vec<TopLevelWindow>) };
            let mut pid = 0;
            let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
            if thread != 0 && pid != 0 {
                windows.push(TopLevelWindow {
                    handle: window.0 as isize,
                    pid,
                    visible: unsafe { IsWindowVisible(window).as_bool() },
                });
            }
            BOOL(1)
        }

        let mut windows = Vec::new();
        let _ = unsafe {
            EnumWindows(
                Some(collect),
                LPARAM((&mut windows as *mut Vec<TopLevelWindow>) as isize),
            )
        };
        windows
    }

    /// The game process handle opened once, so PID reuse cannot keep the
    /// watcher alive or point it at another process.
    struct ProcessHandle(OwnedHandle);

    impl ProcessHandle {
        fn open(pid: u32) -> Option<Self> {
            let handle = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    pid,
                )
            }
            .ok()?;
            // OpenProcess returned a newly owned handle, closed by OwnedHandle.
            Some(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
        }

        fn is_alive(&self) -> bool {
            let waited = unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), 0) };
            waited == WAIT_TIMEOUT
        }
    }

    /// Grant the game process foreground rights while the launcher is in front.
    pub(crate) fn allow_game_foreground(game_pid: u32) {
        let launcher_pid = std::process::id();
        if !should_raise_game(foreground_pid(), launcher_pid, game_pid) {
            return;
        }
        let _ = unsafe { AllowSetForegroundWindow(game_pid) };
    }

    /// Watch the game process until its window has been handed off or it exits,
    /// keeping watch briefly in case the game replaces that window, and never
    /// taking the foreground from another program.
    pub(crate) fn watch_game_window(game_pid: u32) {
        if game_pid == 0 {
            return;
        }
        let launcher_pid = std::process::id();
        let _ = std::thread::Builder::new()
            .name("voxelight-game-window".into())
            .spawn(move || {
                let process = ProcessHandle::open(game_pid);
                let mut watch = WindowWatch::new(game_pid, launcher_pid);
                let start = Instant::now();
                loop {
                    let elapsed = start.elapsed();
                    let alive = process.as_ref().is_some_and(ProcessHandle::is_alive);
                    let windows = if alive {
                        enumerate_top_level_windows()
                    } else {
                        Vec::new()
                    };
                    match watch.observe(elapsed, alive, &windows, foreground_pid()) {
                        WatchAction::Stop => break,
                        WatchAction::Wait(poll) => std::thread::sleep(poll),
                        WatchAction::Raise { handle, next_poll } => {
                            let _ = unsafe {
                                SetForegroundWindow(HWND(handle as *mut core::ffi::c_void))
                            };
                            std::thread::sleep(next_poll);
                        }
                    }
                }
            });
    }
}

#[cfg(windows)]
pub(crate) use platform::{allow_game_foreground, watch_game_window};

#[cfg(not(windows))]
pub(crate) fn allow_game_foreground(_game_pid: u32) {}

#[cfg(not(windows))]
pub(crate) fn watch_game_window(_game_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(handle: isize, pid: u32) -> TopLevelWindow {
        TopLevelWindow { handle, pid, visible: true }
    }

    #[test]
    fn raises_the_game_only_when_the_launcher_is_foreground() {
        assert!(should_raise_game(Some(100), 100, 200));
        assert!(!should_raise_game(Some(300), 100, 200), "another app is in front");
        assert!(!should_raise_game(Some(200), 100, 200), "the game already won foreground");
        assert!(!should_raise_game(None, 100, 200), "no foreground window is not the launcher");
        assert!(!should_raise_game(Some(100), 100, 0), "missing game pid");
        assert!(!should_raise_game(Some(100), 100, 100), "launcher and game cannot share a pid");
    }

    #[test]
    fn window_lookup_uses_the_fake_enumerator_and_skips_other_or_hidden_windows() {
        let windows = [
            TopLevelWindow { handle: 11, pid: 300, visible: true },
            TopLevelWindow { handle: 12, pid: 200, visible: false },
            TopLevelWindow { handle: 13, pid: 200, visible: true },
            TopLevelWindow { handle: 14, pid: 200, visible: true },
        ];
        assert_eq!(find_window_by_pid(windows, 200), Some(13));
        assert_eq!(find_window_by_pid(windows, 400), None);
        assert_eq!(find_window_by_pid(windows, 0), None);
        assert_eq!(
            find_window_by_pid(
                [TopLevelWindow { handle: 0, pid: 200, visible: true }],
                200,
            ),
            None
        );
    }

    #[test]
    fn raises_a_window_that_appears_after_forty_seconds() {
        let mut watch = WindowWatch::new(200, 100);
        assert_eq!(
            watch.observe(Duration::from_secs(1), true, &[], Some(100)),
            WatchAction::Wait(FAST_POLL_INTERVAL)
        );
        assert_eq!(
            watch.observe(Duration::from_secs(40), true, &[], Some(100)),
            WatchAction::Wait(SLOW_POLL_INTERVAL),
            "after thirty seconds the watcher still polls, just less often"
        );
        let windows = [window(51, 200)];
        assert_eq!(
            watch.observe(Duration::from_secs(40), true, &windows, Some(100)),
            WatchAction::Raise { handle: 51, next_poll: SLOW_POLL_INTERVAL }
        );
    }

    #[test]
    fn raises_a_new_window_after_the_first_one_is_gone() {
        let mut watch = WindowWatch::new(200, 100);
        let first = [window(51, 200)];
        assert_eq!(
            watch.observe(Duration::from_secs(1), true, &first, Some(100)),
            WatchAction::Raise { handle: 51, next_poll: FAST_POLL_INTERVAL }
        );
        // While the raised window is visible a newer sibling does not steal its raise.
        let both = [window(52, 200), window(51, 200)];
        assert_eq!(
            watch.observe(Duration::from_secs(2), true, &both, Some(100)),
            WatchAction::Wait(FAST_POLL_INTERVAL)
        );
        let second = [window(52, 200)];
        assert_eq!(
            watch.observe(Duration::from_secs(3), true, &second, Some(100)),
            WatchAction::Raise { handle: 52, next_poll: FAST_POLL_INTERVAL }
        );
    }

    #[test]
    fn never_raises_while_another_program_is_in_front() {
        let mut watch = WindowWatch::new(200, 100);
        let first = [window(51, 200)];
        assert_eq!(
            watch.observe(Duration::from_secs(1), true, &first, Some(300)),
            WatchAction::Wait(FAST_POLL_INTERVAL)
        );
        // Returning to the launcher later is again allowed to hand the window over.
        assert_eq!(
            watch.observe(Duration::from_secs(2), true, &first, Some(100)),
            WatchAction::Raise { handle: 51, next_poll: FAST_POLL_INTERVAL }
        );
        // A replacement window is not raised while the user is in another program.
        let second = [window(52, 200)];
        assert_eq!(
            watch.observe(Duration::from_secs(3), true, &second, Some(300)),
            WatchAction::Wait(FAST_POLL_INTERVAL)
        );
        assert_eq!(
            watch.observe(Duration::from_secs(4), true, &second, Some(100)),
            WatchAction::Raise { handle: 52, next_poll: FAST_POLL_INTERVAL }
        );
    }

    #[test]
    fn stops_when_the_process_exits_or_the_follow_up_ends() {
        let mut watch = WindowWatch::new(200, 100);
        let windows = [window(51, 200)];
        assert_eq!(
            watch.observe(Duration::from_secs(1), false, &windows, Some(100)),
            WatchAction::Stop,
            "an exited process is not waited on"
        );
        assert!(watch.stopped());

        let mut watch = WindowWatch::new(200, 100);
        assert_eq!(
            watch.observe(Duration::from_secs(1), true, &windows, Some(100)),
            WatchAction::Raise { handle: 51, next_poll: FAST_POLL_INTERVAL }
        );
        assert_eq!(
            watch.observe(Duration::from_secs(60), true, &windows, Some(100)),
            WatchAction::Wait(SLOW_POLL_INTERVAL)
        );
        assert_eq!(
            watch.observe(Duration::from_secs(61), true, &windows, Some(100)),
            WatchAction::Stop
        );

        let mut watch = WindowWatch::new(200, 100);
        assert_eq!(
            watch.observe(Duration::from_secs(10 * 60), true, &[], Some(100)),
            WatchAction::Stop,
            "the wait is capped"
        );
    }
}
