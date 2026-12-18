// Game window foreground hand-off on Windows.
//
// Java is spawned in the background, so Windows refuses its first attempt to
// take the foreground and the game opens behind the maximized launcher. While
// the launcher itself is the foreground process, allow the game process to set
// the foreground window, and watch for its first visible top-level window as a
// fallback. If the player switched to another program in the meantime, the
// foreground belongs to that program and is never taken away from it.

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

#[cfg(windows)]
mod platform {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::core::BOOL;
    use windows::Win32::{
        Foundation::{HWND, LPARAM},
        UI::WindowsAndMessaging::{
            AllowSetForegroundWindow, EnumWindows, GetForegroundWindow,
            GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow,
        },
    };

    const WINDOW_WAIT: Duration = Duration::from_secs(30);
    const POLL_INTERVAL: Duration = Duration::from_millis(30);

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

    /// Grant the game process foreground rights while the launcher is in front.
    pub(crate) fn allow_game_foreground(game_pid: u32) {
        let launcher_pid = std::process::id();
        if !should_raise_game(foreground_pid(), launcher_pid, game_pid) {
            return;
        }
        let _ = unsafe { AllowSetForegroundWindow(game_pid) };
    }

    /// Wait for the game's first visible top-level window and, if the launcher
    /// is still in front, bring it forward once.
    pub(crate) fn watch_game_window(game_pid: u32) {
        if game_pid == 0 {
            return;
        }
        let launcher_pid = std::process::id();
        let _ = std::thread::Builder::new()
            .name("voxelight-game-window".into())
            .spawn(move || {
                let deadline = Instant::now() + WINDOW_WAIT;
                while Instant::now() < deadline {
                    let windows = enumerate_top_level_windows();
                    if let Some(handle) = find_window_by_pid(windows, game_pid) {
                        if should_raise_game(foreground_pid(), launcher_pid, game_pid) {
                            let _ = unsafe {
                                SetForegroundWindow(HWND(handle as *mut core::ffi::c_void))
                            };
                        }
                        return;
                    }
                    std::thread::sleep(POLL_INTERVAL);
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
}
