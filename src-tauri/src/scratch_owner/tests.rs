
use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/scratch-owner-tests")
            .join(Uuid::new_v4().to_string());
        fs::create_dir_all(&path).unwrap();
        Self(crate::storage::to_process_path(&path.canonicalize().unwrap()).unwrap())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(game: &Path) -> PathBuf {
    let dir = game
        .join(".launcher-temp")
        .join(format!("run-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("launcher.args"), b"fixture").unwrap();
    dir
}

#[test]
fn a3b_sweep_removes_only_exact_names_with_valid_confirmed_owners() {
    let fixture = Fixture::new();
    let game = &fixture.0;
    let markerless = run(game);
    let mut oversized = br#"{"pid":3,"created":42}"#.to_vec();
    oversized.resize(257, b' ');
    let invalid = [
        br#"{"pid":0,"created":1}"#.as_slice(),
        br#"{"pid":3,"created":0}"#,
        br#"{"pid":3,"created":null}"#,
        br#"{"pid":3}"#,
        br#"{"pid":3,"created":1,"unexpected":true}"#,
        br#"{"pid":3"#,
        &oversized,
    ];
    let malformed: Vec<_> = invalid
        .into_iter()
        .map(|bytes| {
            let path = run(game);
            fs::write(path.join(MARKER), bytes).unwrap();
            path
        })
        .collect();
    let live = run(game);
    write_owner(
        &live,
        Owner {
            pid: 1,
            created: 42,
        },
    )
    .unwrap();
    let unknown = run(game);
    write_owner(
        &unknown,
        Owner {
            pid: 2,
            created: 42,
        },
    )
    .unwrap();
    let dead = run(game);
    write_owner(
        &dead,
        Owner {
            pid: 3,
            created: 42,
        },
    )
    .unwrap();
    // The size limit is inclusive: a valid marker of exactly 256 bytes counts.
    let boundary = run(game);
    let mut exact = br#"{"pid":3,"created":42}"#.to_vec();
    exact.resize(256, b' ');
    fs::write(boundary.join(MARKER), &exact).unwrap();
    let root = game.join(".launcher-temp");
    let other_names = [
        "run-not-a-uuid".to_string(),
        format!("run-{}", Uuid::new_v4().simple()),
        "loader-tmp".into(),
        "server-tmp".into(),
    ];
    let unrelated: Vec<_> = other_names
        .into_iter()
        .map(|name| {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            write_owner(
                &path,
                Owner {
                    pid: 3,
                    created: 42,
                },
            )
            .unwrap();
            path
        })
        .collect();
    sweep_root(game, |owner| match owner.pid {
        1 => Liveness::Alive,
        2 => Liveness::Unknown,
        3 => Liveness::Stale,
        other => panic!("inspected an invalid fixture owner: {other}"),
    });
    assert!(!dead.exists());
    assert!(!boundary.exists(), "a 256-byte stale marker is still a valid owner");
    for path in [markerless, live, unknown]
        .into_iter()
        .chain(malformed)
        .chain(unrelated)
    {
        assert!(
            path.is_dir(),
            "{} was not owned by a confirmed stale run",
            path.display()
        );
    }
}


#[test]
fn a3b_retries_retired_runs_but_preserves_ambiguous_quarantines() {
    let fixture = Fixture::new();
    let game = &fixture.0;
    let root = game.join(".launcher-temp");
    let capture = |pid: Option<u32>| {
        let live = run(game);
        if let Some(pid) = pid {
            write_owner(&live, Owner { pid, created: 42 }).unwrap();
        }
        let retired = root.join(format!(".stale-{}", Uuid::new_v4()));
        fs::create_dir(&retired).unwrap();
        fs::rename(&live, retired.join(live.file_name().unwrap())).unwrap();
        retired
    };
    let stale = capture(Some(3));
    let live = capture(Some(1));
    let unknown = capture(Some(2));
    let markerless = capture(None);
    let foreign = capture(Some(3));
    fs::write(foreign.join("unrelated.txt"), b"retain").unwrap();
    let empty = root.join(format!(".stale-{}", Uuid::new_v4()));
    fs::create_dir(&empty).unwrap();

    sweep_root(game, |owner| match owner.pid {
        1 => Liveness::Alive,
        2 => Liveness::Unknown,
        3 => Liveness::Stale,
        other => panic!("unexpected owner {other}"),
    });
    assert!(!stale.exists());
    for path in [live, unknown, markerless, foreign, empty] {
        assert!(path.is_dir(), "{} should be retained", path.display());
    }
}

#[test]
fn a3b_root_entry_caps_do_not_count_unrelated_names_or_compete_with_retries() {
    // Vary the iterator directly so the test does not depend on native
    // filesystem directory enumeration order.
    let names = (0..MAX_RUN_ENTRIES_PER_ROOT * 2)
        .map(|i| PathBuf::from(format!("unrelated-{i}")))
        .chain(
            (0..MAX_RUN_ENTRIES_PER_ROOT + 1)
                .map(|_| PathBuf::from(format!(".stale-{}", Uuid::new_v4()))),
        )
        .chain(
            (0..MAX_RUN_ENTRIES_PER_ROOT + 1)
                .map(|_| PathBuf::from(format!("run-{}", Uuid::new_v4()))),
        );
    let named: Vec<_> = root_candidates(names).collect();
    assert_eq!(
        named.iter().filter(|entry| run_name(entry)).count(),
        MAX_RUN_ENTRIES_PER_ROOT
    );
    assert_eq!(
        named.iter().filter(|entry| quarantine_name(entry)).count(),
        MAX_RUN_ENTRIES_PER_ROOT
    );
}

#[cfg(windows)]
#[test]
fn a3b_liveness_detects_exited_child_while_std_child_holds_process_handle() {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;

    // std::process::Child retains its Windows process handle after wait(),
    // until Drop. This reaches the signaled-handle branch of liveness().
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--list")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let handle = HANDLE(child.as_raw_handle());
    let owner = Owner {
        pid: child.id(),
        created: win32::creation_time(handle).unwrap(),
    };
    assert!(child.wait().unwrap().success());
    assert_eq!(win32::creation_time(handle).unwrap(), owner.created);
    assert_eq!(win32::liveness(owner), Liveness::Stale);
    drop(child);
}

#[test]
fn a3b_rechecks_owner_after_probe_before_claiming_name() {
    let fixture = Fixture::new();
    let game = &fixture.0;
    let path = run(game);
    write_owner(
        &path,
        Owner {
            pid: 1,
            created: 42,
        },
    )
    .unwrap();
    let replacement = Owner {
        pid: 2,
        created: 43,
    };
    sweep_root(game, |_| {
        fs::remove_file(path.join(MARKER)).unwrap();
        write_owner(&path, replacement).unwrap();
        Liveness::Stale
    });
    assert_eq!(read_owner(&path), Some(replacement));
    assert!(path.join("launcher.args").is_file());
}

#[test]
fn f2_retry_rechecks_quarantine_after_probe() {
    let fixture = Fixture::new();
    let game = &fixture.0;
    let root = game.join(".launcher-temp");
    let stale = Owner {
        pid: 3,
        created: 42,
    };
    let capture = || {
        let live = run(game);
        write_owner(&live, stale).unwrap();
        let quarantine = root.join(format!(".stale-{}", Uuid::new_v4()));
        fs::create_dir(&quarantine).unwrap();
        let captured = quarantine.join(live.file_name().unwrap());
        fs::rename(&live, &captured).unwrap();
        (quarantine, captured)
    };

    // The marker is replaced while the probe runs: the run now has another owner.
    let (quarantine, captured) = capture();
    let replacement = Owner {
        pid: 4,
        created: 43,
    };
    retry_retired_run(&quarantine, &|_| {
        fs::remove_file(captured.join(MARKER)).unwrap();
        write_owner(&captured, replacement).unwrap();
        Liveness::Stale
    });
    assert_eq!(read_owner(&captured), Some(replacement));
    assert!(captured.join("launcher.args").is_file());

    // Another run joins the quarantine while the probe runs: it is no longer
    // a quarantine holding exactly the run that was probed.
    let (quarantine, captured) = capture();
    let sibling = quarantine.join(format!("run-{}", Uuid::new_v4()));
    retry_retired_run(&quarantine, &|_| {
        fs::create_dir(&sibling).unwrap();
        Liveness::Stale
    });
    assert!(captured.join("launcher.args").is_file());
    assert!(sibling.is_dir());
    assert!(quarantine.is_dir());
}

#[test]
fn a3b_startup_discovers_shared_isolated_and_registered_roots_only() {
    use crate::models::{Config, Instance, Persisted};

    let fixture = Fixture::new();
    let root = fixture.0.join("shared");
    let version = root.join("versions/1.21.10");
    let previous_instance = fixture.0.join("previous/instances/test");
    let unregistered = root.join("instances/unknown");
    let nested = version.join("nested");
    for game in [&version, &previous_instance, &unregistered, &nested] {
        run(game);
    }
    let mut data = Persisted {
        config: Config {
            game_directory: root.to_string_lossy().into_owned(),
            version_isolation: true,
            ..Config::default()
        },
        instances: vec![Instance {
            version_id: "1.21.10".into(),
            game_directory: previous_instance.to_string_lossy().into_owned(),
            ..Instance::default()
        }],
        ..Persisted::default()
    };
    let mut scanned = Vec::new();
    sweep_candidates(&data, |game| scanned.push(game.to_owned()));
    assert_eq!(
        scanned,
        vec![root.clone(), version, previous_instance.clone()]
    );
    data.config.version_isolation = false;
    scanned.clear();
    sweep_candidates(&data, |game| scanned.push(game.to_owned()));
    assert_eq!(scanned, vec![root, previous_instance]);
}

#[cfg(windows)]
#[test]
fn a3b_real_win32_creation_time_distinguishes_reused_pid() {
    use windows::Win32::System::Threading::GetCurrentProcess;

    let fixture = Fixture::new();
    assert!(win32::local_fixed_drive(&fixture.0));
    assert!(!win32::local_fixed_drive(Path::new(
        r"\\example.invalid\share\game"
    )));
    let live = run(&fixture.0);
    let reused = run(&fixture.0);
    // GetCurrentProcess returns a pseudo-handle; do not close it.
    let created = win32::creation_time(unsafe { GetCurrentProcess() }).unwrap();
    let owner = Owner {
        pid: std::process::id(),
        created,
    };
    assert!(owner.valid());
    write_owner(&live, owner).unwrap();
    write_owner(
        &reused,
        Owner {
            created: created + 1,
            ..owner
        },
    )
    .unwrap();
    sweep_root(&fixture.0, win32::liveness);
    assert!(live.is_dir());
    assert!(
        !reused.exists(),
        "PID still exists but belongs to a different process instance"
    );
}

#[cfg(windows)]
#[test]
fn a3b_records_live_child_time_once_and_detects_confirmed_exit() {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let fixture = Fixture::new();
            let scratch = super::super::LaunchScratch::create(&fixture.0).unwrap();
            let scratch_path = scratch.java_temp().unwrap().parent().unwrap().to_owned();
            // A child test binary printing its test list is hermetic and exits promptly.
            let mut child = tokio::process::Command::new(std::env::current_exe().unwrap())
                .arg("--list")
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let pid = child.id().unwrap();
            let created = win32::creation_time(windows::Win32::Foundation::HANDLE(
                child.raw_handle().unwrap(),
            ))
            .unwrap();
            scratch.record_owner(&child, pid).unwrap();
            assert_eq!(read_owner(&scratch_path), Some(Owner { pid, created }));
            assert_eq!(
                scratch.record_owner(&child, pid).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert!(child.wait().await.unwrap().success());
            assert_eq!(win32::liveness(Owner { pid, created }), Liveness::Stale);
            drop(scratch);
            assert!(!scratch_path.exists());
        });
}

#[cfg(windows)]
#[test]
fn a3b_sweep_does_not_follow_run_or_temp_junction() {
    struct Junction(PathBuf);
    impl Drop for Junction {
        fn drop(&mut self) {
            let _ = fs::remove_dir(&self.0);
        }
    }
    fn junction(path: PathBuf, target: &Path) -> Junction {
        let output = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&path)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Junction(path)
    }

    let fixture = Fixture::new();
    let outside_game = fixture.0.join("outside");
    let outside_run = run(&outside_game);
    write_owner(
        &outside_run,
        Owner {
            pid: 1,
            created: 42,
        },
    )
    .unwrap();

    let game = fixture.0.join("game");
    let temp = game.join(".launcher-temp");
    fs::create_dir_all(&temp).unwrap();
    let _run_link = junction(temp.join(outside_run.file_name().unwrap()), &outside_run);
    let redirected_game = fixture.0.join("redirected");
    fs::create_dir(&redirected_game).unwrap();
    let _temp_link = junction(
        redirected_game.join(".launcher-temp"),
        &outside_game.join(".launcher-temp"),
    );

    sweep_root(&game, |_| panic!("followed run junction"));
    sweep_root(&redirected_game, |_| {
        panic!("followed .launcher-temp junction")
    });
    assert!(outside_run.join("launcher.args").is_file());
    assert!(outside_run.join(MARKER).is_file());
}
