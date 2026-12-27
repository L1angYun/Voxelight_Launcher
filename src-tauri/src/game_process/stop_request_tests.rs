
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

#[cfg(windows)]
#[test]
fn aurora_fallback_waiter_acknowledges_repeated_close_requests() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let (directory, child) = spawn_fixture().await;
        let (mut actor, _owner) = GameProcess::new(child);
        actor.wait.errors = 2;
        let logs = crate::game_output::GameLogs::default();
        let (output, writer) = logs.start("Aurora", directory.clone(), |_| Ok(()));
        actor.observe_close(output.probe());
        let wait = tokio::spawn(actor.wait());
        assert!(logs.flush());
        assert!(logs.flush());
        assert!(!wait.is_finished());
        fs::write(directory.join("exit"), b"exit").unwrap();
        wait.await.unwrap();
        drop(output);
        writer.await.unwrap();
        fs::remove_dir_all(directory).unwrap();
    });
}
