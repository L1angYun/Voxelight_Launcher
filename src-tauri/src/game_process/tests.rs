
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
