//! C4c: the update helper, the install gate and the staging sweep.

use crate::{
    process_identity::{ExecutableUse, Identity, Liveness},
    updates::{*, helper::{self, Deps, Inputs, Outcome, inputs_from, installer_file_name, run, staging_name, validate_staging}, install::{self, Activity, busy_reason}, sweep::sweep},
};
use std::{cell::RefCell, collections::HashMap, path::{Path, PathBuf}, time::{Duration, SystemTime}};

const BYTES: &[u8] = b"installer for the hand-off";

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

/// A fake updates root with one staged installer.
struct Stage {
    root: crate::staging::StagingDirectory,
    directory: PathBuf,
    installer: PathBuf,
}

impl Stage {
    fn new() -> Self {
        let root = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/update-handoff-tests").join(uuid::Uuid::new_v4().simple().to_string()),
        )
        .unwrap();
        let directory = root.path().join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir(&directory).unwrap();
        let installer = directory.join(installer_name((0, 7, 0)));
        std::fs::write(&installer, BYTES).unwrap();
        Self { root, directory, installer }
    }
    fn inputs(&self) -> Inputs {
        Inputs {
            parent: Identity { pid: 4242, created: 99 },
            installer: self.installer.clone(),
            size: BYTES.len() as u64,
            sha256: sha(BYTES),
            relaunch: PathBuf::from("C:/Program/voxelight-launcher.exe"),
            error_text: "update failed".into(),
            logs_text: "logs:".into(),
            profile: vec![("VOXELIGHT_LAUNCHER_DATA_DIR".into(), "D:/profile".into())],
        }
    }
    fn names(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(&self.directory)
            .map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        names
    }
}

/// Records every call; behaviour is set per test.
type Env = Vec<(std::ffi::OsString, std::ffi::OsString)>;

struct FakeDeps {
    alive: bool,
    exits: bool,
    exit_code: Result<i32, Option<i32>>,
    pauses: RefCell<Vec<Duration>>,
    during_install: Option<Box<dyn Fn()>>,
    readers: std::cell::Cell<usize>,
    others: Result<ExecutableUse, String>,
    parent_exited_during_dialog: bool,
    restart_failed: bool,
    reason: RefCell<Option<&'static str>>,
    no_environment: bool,
    calls: RefCell<Vec<String>>,
    installer_args: RefCell<Vec<String>>,
    installer_destination: RefCell<Option<PathBuf>>,
    installer_env: RefCell<Option<Env>>,
    relaunch_env: RefCell<Option<Env>>,
    message: RefCell<String>,
    /// Runs while "waiting for the parent", for example to tamper with the file.
    during_wait: Option<Box<dyn Fn()>>,
    /// Runs when READY is reported.
    during_ready: Option<Box<dyn Fn()>>,
}

impl FakeDeps {
    fn working() -> Self {
        Self {
            alive: true,
            exits: true,
            exit_code: Ok(0),
            pauses: Default::default(),
            during_install: None,
            readers: Default::default(),
            others: Ok(ExecutableUse::Free),
            parent_exited_during_dialog: false,
            restart_failed: false,
            reason: RefCell::default(),
            no_environment: false,
            calls: RefCell::default(),
            installer_args: RefCell::default(),
            installer_destination: RefCell::default(),
            installer_env: RefCell::default(),
            relaunch_env: RefCell::default(),
            message: RefCell::default(),
            during_wait: None,
            during_ready: None,
        }
    }
    fn called(&self, name: &str) -> bool {
        self.calls.borrow().iter().any(|call| call == name)
    }
}

impl Deps for FakeDeps {
    fn own(&self) -> Option<Identity> {
        Some(Identity { pid: 7, created: 8 })
    }
    fn parent_alive(&self, _: Identity) -> bool {
        self.alive
    }
    fn wait_parent(&self, _: Identity, _: Duration) -> bool {
        self.calls.borrow_mut().push("wait".into());
        if let Some(during) = &self.during_wait {
            during();
        }
        self.exits || (self.parent_exited_during_dialog && self.called("error"))
    }
    fn pause(&self, duration: Duration) {
        self.pauses.borrow_mut().push(duration);
    }
    fn others_running(&self, _: &Path, _: Option<Identity>, limit: Duration) -> Result<ExecutableUse, String> {
        assert!(limit <= Duration::from_secs(4));
        if self.readers.get() > 0 {
            self.readers.set(self.readers.get() - 1);
            return Ok(ExecutableUse::Busy);
        }
        self.others.clone()
    }
    fn user_environment(&self) -> Option<Env> {
        if self.no_environment {
            return None;
        }
        Some(vec![
            ("Path".into(), "C:/Windows;C:/Users/me/bin".into()),
            ("JAVA_HOME".into(), "C:/Java".into()),
            ("VOXELIGHT_UPD_SHA256".into(), "leaked".into()),
        ])
    }
    fn run_installer(&self, _: &Path, args: &[&str], destination: Option<&Path>, environment: Option<&[(std::ffi::OsString, std::ffi::OsString)]>) -> Result<i32, Option<i32>> {
        self.calls.borrow_mut().push("installer".into());
        *self.installer_args.borrow_mut() = args.iter().map(|arg| arg.to_string()).collect();
        *self.installer_destination.borrow_mut() = destination.map(Path::to_owned);
        *self.installer_env.borrow_mut() = environment.map(<[_]>::to_vec);
        if let Some(during) = &self.during_install {
            during();
        }
        self.exit_code
    }
    fn ready(&self) {
        self.calls.borrow_mut().push("ready".into());
        if let Some(during) = &self.during_ready {
            during();
        }
    }
    fn not_ready(&self) {
        self.calls.borrow_mut().push("not_ready".into());
    }
    fn show_error(&self, message: &str) {
        self.calls.borrow_mut().push("error".into());
        *self.message.borrow_mut() = message.to_owned();
    }
    fn relaunch(&self, _: &Path, environment: &[(std::ffi::OsString, std::ffi::OsString)], stage: &str) -> bool {
        self.calls.borrow_mut().push("relaunch".into());
        *self.relaunch_env.borrow_mut() = Some(environment.to_vec());
        *self.reason.borrow_mut() = helper::failure_code(&format!("--update-failed={stage}"));
        !self.restart_failed
    }
}

#[test]
fn hand_off_values_are_validated() {
    let stage = Stage::new();
    let inputs = stage.inputs();
    let values = |overrides: &[(&str, &str)]| {
        let mut values: HashMap<String, String> = [
            (helper::env::PARENT_PID, inputs.parent.pid.to_string()),
            (helper::env::PARENT_CREATED, inputs.parent.created.to_string()),
            (helper::env::INSTALLER, inputs.installer.display().to_string()),
            (helper::env::SIZE, inputs.size.to_string()),
            (helper::env::SHA256, inputs.sha256.clone()),
            (helper::env::RELAUNCH, inputs.relaunch.display().to_string()),
            (helper::env::ERROR, inputs.error_text.clone()),
            (helper::env::LOGS, inputs.logs_text.clone()),
            (helper::env::DATA_DIR, "D:/profile".to_owned()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        for (name, value) in overrides {
            values.insert(name.to_string(), value.to_string());
        }
        move |name: &str| values.get(name).cloned().filter(|value| value != "<missing>")
    };
    assert_eq!(inputs_from(values(&[])).unwrap(), inputs);
    for bad in [
        (helper::env::PARENT_PID, "0"),
        (helper::env::PARENT_PID, "-4"),
        (helper::env::PARENT_PID, "4294967296"),
        (helper::env::PARENT_CREATED, "0"),
        (helper::env::SIZE, "0"),
        (helper::env::SIZE, &(MAX_INSTALLER_BYTES + 1).to_string()),
        (helper::env::SHA256, &sha(BYTES)[1..]),
        (helper::env::SHA256, &"g".repeat(64)),
        (helper::env::ERROR, ""),
        (helper::env::LOGS, &"x".repeat(4097)),
        (helper::env::INSTALLER, "<missing>"),
    ] {
        assert!(inputs_from(values(&[bad])).is_err(), "{bad:?}");
    }
}

#[test]
fn staging_identity_is_exact() {
    assert!(installer_file_name("VoxelightLauncher-0.7.0-x64-setup.exe"));
    assert!(installer_file_name("VoxelightLauncher-0.7.0-beta.2-x64-setup.exe"));
    assert!(installer_file_name("VoxelightLauncher-0.7.0-rc.1-x64-setup.exe"));
    for bad in [
        "VoxelightLauncher-v0.7.0-x64-setup.exe",
        "VoxelightLauncher-v0.7.0-beta.1-x64-setup.exe",
        "VoxelightLauncher-0.7.0-beta.0-x64-setup.exe",
        "VoxelightLauncher-0.7.0-dev.1-x64-setup.exe",
        "VoxelightLauncher-0.7-x64-setup.exe",
        "other.exe",
        "VoxelightLauncher-0.7.0-x64-setup.exe.bat",
    ] {
        assert!(!installer_file_name(bad), "{bad}");
    }
    assert!(staging_name(&"a".repeat(32)));
    for bad in ["A".repeat(32), "a".repeat(31), format!("{}-", "a".repeat(31)), "g".repeat(32)] {
        assert!(!staging_name(&bad), "{bad}");
    }
    let stage = Stage::new();
    assert_eq!(validate_staging(&stage.installer, stage.root.path()), Ok(()));
    assert!(validate_staging(&stage.installer, &stage.root.path().join("elsewhere")).is_err(), "another root");
    let renamed = stage.directory.join("other.exe");
    std::fs::write(&renamed, BYTES).unwrap();
    assert!(validate_staging(&renamed, stage.root.path()).is_err(), "another file name");
    let bad_dir = stage.root.path().join("not-a-guid");
    std::fs::create_dir(&bad_dir).unwrap();
    std::fs::write(bad_dir.join(installer_name((0, 7, 0))), BYTES).unwrap();
    assert!(validate_staging(&bad_dir.join(installer_name((0, 7, 0))), stage.root.path()).is_err(), "a non-guid folder");
    assert!(validate_staging(&stage.directory.join(installer_name((0, 8, 0))), stage.root.path()).is_err(), "a missing file");
}

#[test]
fn a_successful_install_runs_exactly_the_update_switches_and_cleans_up() {
    let stage = Stage::new();
    let deps = FakeDeps::working();
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Installed);
    assert_eq!(*deps.calls.borrow(), ["ready", "wait", "installer"]);
    assert_eq!(*deps.installer_args.borrow(), ["/P", "/UPDATE", "/R"]);
    assert!(!stage.directory.exists(), "installer, owner marker and folder are gone: {:?}", stage.names());
    let deps = FakeDeps { exit_code: Ok(3010), ..FakeDeps::working() };
    let stage = Stage::new();
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Installed, "3010 means reboot required");
}

#[test]
fn the_update_is_installed_where_the_running_launcher_is_installed() {
    // Moved from the folder the registry remembers: without a destination,
    // NSIS would install a second copy in its default folder instead.
    let stage = Stage::new();
    let installation = stage.root.path().join("moved Voxelight");
    std::fs::create_dir_all(installation.join("licenses")).unwrap();
    for name in ["voxelight-launcher.exe", "uninstall.exe", "licenses/THIRD_PARTY_NOTICES.md"] {
        std::fs::write(installation.join(name), b"installed").unwrap();
    }
    let inventory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../licenses/dependency-inventory.json");
    std::fs::copy(inventory, installation.join("licenses/dependency-inventory.json")).unwrap();
    let mut inputs = stage.inputs();
    inputs.relaunch = installation.join("voxelight-launcher.exe");
    let deps = FakeDeps::working();
    assert_eq!(run(&inputs, stage.root.path(), &deps), Outcome::Installed);
    assert_eq!(*deps.installer_args.borrow(), ["/P", "/UPDATE", "/R"]);
    let expected: PathBuf = installation.components().collect();
    assert_eq!(*deps.installer_destination.borrow(), Some(expected));

    // A folder the installer did not write (no uninstaller) is never made one.
    let stage = Stage::new();
    let loose = stage.root.path().join("loose");
    std::fs::create_dir(&loose).unwrap();
    std::fs::write(loose.join("voxelight-launcher.exe"), b"launcher").unwrap();
    let mut inputs = stage.inputs();
    inputs.relaunch = loose.join("voxelight-launcher.exe");
    let deps = FakeDeps::working();
    assert_eq!(run(&inputs, stage.root.path(), &deps), Outcome::Installed);
    assert_eq!(*deps.installer_destination.borrow(), None);
    std::fs::create_dir(loose.join("uninstall.exe")).unwrap();
    assert_eq!(helper::install_destination(&inputs.relaunch), None, "a folder named like the uninstaller");
    assert_eq!(helper::install_destination(Path::new("voxelight-launcher.exe")), None, "a relative path");
}

#[test]
fn a_loose_launcher_cannot_redirect_the_update_into_another_app() {
    // Other NSIS installers also write uninstall.exe. Installing there would overwrite it.
    let stage = Stage::new();
    let other = stage.root.path().join("Other App");
    std::fs::create_dir_all(other.join("licenses")).unwrap();
    std::fs::write(other.join("voxelight-launcher.exe"), b"loose copy").unwrap();
    std::fs::write(other.join("uninstall.exe"), b"another program's uninstaller").unwrap();
    let launcher = other.join("voxelight-launcher.exe");
    assert_eq!(helper::install_destination(&launcher), None, "only another program's uninstaller");
    std::fs::write(other.join("licenses/THIRD_PARTY_NOTICES.md"), b"notices").unwrap();
    assert_eq!(helper::install_destination(&launcher), None, "without the dependency inventory");
    std::fs::create_dir(other.join("licenses/dependency-inventory.json")).unwrap();
    assert_eq!(helper::install_destination(&launcher), None, "a folder named like the inventory");
    std::fs::remove_dir(other.join("licenses/dependency-inventory.json")).unwrap();
    let inventory = other.join("licenses/dependency-inventory.json");
    std::fs::write(&inventory, b"invalid").unwrap();
    assert_eq!(helper::install_destination(&launcher), None, "unreadable inventory format");
    std::fs::write(&inventory, br#"{"project":"Other App"}"#).unwrap();
    assert_eq!(helper::install_destination(&launcher), None, "another program's inventory");
    std::fs::write(&inventory, br#"{"project":"Voxelight Launcher","version":"0.6.0"}"#).unwrap();
    let expected: PathBuf = other.components().collect();
    assert_eq!(helper::install_destination(&launcher), Some(expected), "an older Voxelight installation");
    std::fs::remove_file(other.join("licenses/THIRD_PARTY_NOTICES.md")).unwrap();
    assert_eq!(helper::install_destination(&launcher), None, "without third-party notices");
}

/// Voxelight's installer writes the files the helper takes as proof of an
/// installation: they are bundle resources.
#[test]
fn the_installation_proof_files_are_bundle_resources() {
    let config: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let resources = &config["bundle"]["resources"];
    assert_eq!(resources["../THIRD_PARTY_NOTICES.md"], "licenses/THIRD_PARTY_NOTICES.md");
    assert_eq!(resources["../licenses/dependency-inventory.json"], "licenses/dependency-inventory.json");
    let template = include_str!("../../installer/windows/installer.nsi");
    assert!(template.contains(r#"WriteUninstaller "$INSTDIR\uninstall.exe""#));
}

/// Licenses ask for their text to come with the program. The installer carries one file for nearly all.
#[test]
fn every_collected_license_is_installed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config: serde_json::Value = serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
    let resources = config["bundle"]["resources"].as_object().unwrap();
    assert_eq!(resources["gen/THIRD_PARTY_LICENSES.txt"], "licenses/THIRD_PARTY_LICENSES.txt");
    assert!(resources.len() < 10, "a few files, not one for every package");
    let joined = std::fs::read_to_string(root.join("gen/THIRD_PARTY_LICENSES.txt")).unwrap();
    let inventory: serde_json::Value =
        serde_json::from_str(include_str!("../../../licenses/dependency-inventory.json")).unwrap();
    let mut folders = vec!["licenses".to_owned()];
    let mut names: Vec<String> = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(root.join("..").join(&folder)).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{folder}/{}", entry.file_name().to_str().unwrap());
            if entry.file_type().unwrap().is_dir() { folders.push(name) } else { names.push(name) }
        }
    }
    let listed = inventory["packages"].as_array().unwrap().iter()
        .flat_map(|package| package["notices"].as_array().unwrap())
        .map(|name| name.as_str().unwrap().to_owned());
    names.extend(listed);
    assert!(names.len() > 1000);
    let rule = format!("\n{}\n", "=".repeat(80));
    let parts: Vec<_> = joined.split(&rule).collect();
    for name in names {
        if resources.contains_key(&format!("../{name}")) {
            continue;
        }
        let text = std::fs::read_to_string(root.join("..").join(&name)).unwrap().replace("\r\n", "\n");
        let at = parts.iter().position(|part| part.lines().any(|line| line == name)).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(parts[at + 1].trim(), text.trim(), "{name}");
    }
}

#[cfg(windows)]
#[test]
fn the_installer_destination_is_the_last_argument_and_unquoted() {
    let stage = Stage::new();
    let checkout = stage.root.path().join("用户 R&D");
    std::fs::create_dir(&checkout).unwrap();
    // Only echo fixed ASCII arguments. cmd.exe interprets metacharacters in
    // %* and encodes its output using the console's code page.
    let probe = checkout.join("probe.cmd");
    std::fs::write(&probe, "@echo(%*\r\n").unwrap();
    let destination = Path::new(r"C:\Program Files\Voxelight Launcher");
    let output = helper::installer_command(&probe, &helper::INSTALLER_ARGS, Some(destination), None).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.trim_ascii_end(), br"/P /UPDATE /R /D=C:\Program Files\Voxelight Launcher");
    let output = helper::installer_command(&probe, &helper::INSTALLER_ARGS, None, None).output().unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout.trim_ascii_end(), b"/P /UPDATE /R");
}

#[test]
fn an_installer_failure_keeps_the_log_reports_it_and_starts_the_old_launcher() {
    let stage = Stage::new();
    let deps = FakeDeps { exit_code: Ok(2), ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
    assert_eq!(*deps.calls.borrow(), ["ready", "wait", "installer", "relaunch"]);
    assert_eq!(stage.names(), ["helper.log"], "only the failure log is kept");
    let log = std::fs::read_to_string(stage.directory.join("helper.log")).unwrap();
    assert!(log.contains("stage=installer-exit") && log.contains("installer_exit_code=2"), "{log}");
    assert_eq!(*deps.reason.borrow(), Some("update.installerFailed"));
    assert_eq!(helper::failure_code("--update-failed=untrusted"), None);
}

#[test]
fn helper_and_sweep_remove_only_known_download_parts() {
    for hand_off in [true, false] {
        let stage = Stage::new();
        for name in ["download.bin", "download-1.bin", "download-2.bin", "download-other.bin"] {
            std::fs::write(stage.directory.join(name), b"partial").unwrap();
        }
        if hand_off {
            assert_eq!(run(&stage.inputs(), stage.root.path(), &FakeDeps::working()), Outcome::Installed);
        } else {
            sweep(stage.root.path(), |_| Liveness::Stale, SystemTime::now() + Duration::from_secs(7200));
        }
        assert_eq!(stage.names(), ["download-other.bin"], "hand_off={hand_off}");
    }
}

#[test]
fn aurora_shows_the_native_error_with_the_log_if_windows_refuses_to_reopen() {
    for exit_code in [Ok(1), Err(Some(1260))] {
        let stage = Stage::new();
        let deps = FakeDeps { exit_code, restart_failed: true, ..FakeDeps::working() };
        assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
        assert_eq!(*deps.calls.borrow(), ["ready", "wait", "installer", "relaunch", "error"]);
        let message = deps.message.borrow().clone();
        assert!(message.starts_with("update failed\n\nlogs:\n") && message.contains("helper.log"), "{message}");
    }
}

#[test]
fn missing_child_environment_refuses_the_hand_off_before_ready() {
    let stage = Stage::new();
    let deps = FakeDeps { no_environment: true, ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Refused);
    assert_eq!(*deps.calls.borrow(), ["not_ready"]);
    assert_eq!(stage.names(), [installer_name((0, 7, 0))]);
}

#[test]
fn nothing_is_installed_while_the_parent_keeps_running() {
    let stage = Stage::new();
    let deps = FakeDeps { exits: false, ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
    assert!(!deps.called("installer"));
    assert!(!deps.called("relaunch"), "the old launcher is still running");
    assert!(deps.called("error"));
}

#[test]
fn aurora_reopens_if_the_parent_finishes_after_the_deadline() {
    let stage = Stage::new();
    let deps = FakeDeps { exits: false, parent_exited_during_dialog: true, ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
    assert_eq!(*deps.calls.borrow(), ["ready", "wait", "error", "wait", "relaunch"]);
    assert_eq!(*deps.reason.borrow(), Some("update.closeTimeout"));
}

#[test]
fn a_bad_installer_or_a_changed_parent_is_refused_before_ready() {
    let stage = Stage::new();
    let mut inputs = stage.inputs();
    inputs.sha256 = sha(b"other");
    let deps = FakeDeps::working();
    assert_eq!(run(&inputs, stage.root.path(), &deps), Outcome::Refused);
    assert_eq!(*deps.calls.borrow(), ["not_ready"]);
    assert!(stage.installer.exists(), "a refused hand-off leaves the staged files to the parent");

    let deps = FakeDeps { alive: false, ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Refused);
    assert_eq!(*deps.calls.borrow(), ["not_ready"]);

    let mut outside = stage.inputs();
    outside.installer = stage.root.path().join(installer_name((0, 7, 0)));
    std::fs::write(&outside.installer, BYTES).unwrap();
    assert_eq!(run(&outside, stage.root.path(), &FakeDeps::working()), Outcome::Refused);
}

#[test]
fn the_helper_records_its_own_identity_before_ready() {
    let stage = Stage::new();
    let directory = stage.directory.clone();
    let seen = std::rc::Rc::new(RefCell::new(None));
    let record = seen.clone();
    let deps = FakeDeps {
        exits: false,
        // Read at the moment READY is reported, not later.
        during_ready: Some(Box::new(move || {
            *record.borrow_mut() = std::fs::read(directory.join("owner.json")).ok();
        })),
        ..FakeDeps::working()
    };
    run(&stage.inputs(), stage.root.path(), &deps);
    let owner: Identity = serde_json::from_slice(&seen.borrow().clone().expect("owner.json exists when READY is reported")).unwrap();
    assert_eq!(owner, Identity { pid: 7, created: 8 });
}

#[cfg(windows)]
#[test]
fn the_installer_cannot_be_replaced_while_the_helper_waits() {
    let stage = Stage::new();
    let installer = stage.installer.clone();
    let blocked = std::rc::Rc::new(RefCell::new(false));
    let record = blocked.clone();
    let deps = FakeDeps {
        during_wait: Some(Box::new(move || {
            *record.borrow_mut() = std::fs::OpenOptions::new().write(true).open(&installer).is_err();
        })),
        ..FakeDeps::working()
    };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Installed);
    assert!(*blocked.borrow(), "writers are denied between the checks and the install");
}

fn owner_file(directory: &Path, owner: Identity) {
    std::fs::write(directory.join(helper::OWNER), serde_json::to_vec(&owner).unwrap()).unwrap();
}

#[test]
fn the_sweep_removes_only_known_files_of_finished_hand_offs() {
    let stage = Stage::new();
    let root = stage.root.path().to_owned();
    let dead = Identity { pid: 1, created: 1 };
    let alive = Identity { pid: 2, created: 2 };
    let liveness = |who: Identity| match who.pid {
        1 => Liveness::Stale,
        2 => Liveness::Alive,
        _ => Liveness::Unknown,
    };
    // A finished hand-off with a foreign file inside.
    owner_file(&stage.directory, dead);
    std::fs::write(stage.directory.join(helper::HELPER_EXE), b"copy").unwrap();
    std::fs::write(stage.directory.join("user-notes.txt"), b"keep").unwrap();
    // A running helper, an unknown one, an unowned young folder and a foreign folder.
    let folder = |owner: Option<Identity>| {
        let directory = root.join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join(installer_name((0, 7, 0))), BYTES).unwrap();
        if let Some(owner) = owner {
            owner_file(&directory, owner);
        }
        directory
    };
    let running = folder(Some(alive));
    let unknown = folder(Some(Identity { pid: 3, created: 3 }));
    let young = folder(None);
    let foreign = root.join("not-ours");
    std::fs::create_dir(&foreign).unwrap();
    std::fs::write(foreign.join(installer_name((0, 7, 0))), BYTES).unwrap();

    sweep(&root, liveness, SystemTime::now());
    assert_eq!(stage.names(), ["user-notes.txt"], "only known names are removed");
    for kept in [&running, &unknown, &young] {
        assert!(kept.join(installer_name((0, 7, 0))).exists(), "{}", kept.display());
    }
    assert!(foreign.join(installer_name((0, 7, 0))).exists());

    // An unowned folder is removed once it is an hour old.
    sweep(&root, liveness, SystemTime::now() + Duration::from_secs(2 * 60 * 60));
    assert!(!young.exists());
    assert!(running.exists() && foreign.exists());
}

#[cfg(windows)]
fn creation_time(child: &std::process::Child) -> u64 {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{FILETIME, HANDLE};
    use windows::Win32::System::Threading::GetProcessTimes;
    let (mut created, mut exit, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    unsafe { GetProcessTimes(HANDLE(child.as_raw_handle()), &mut created, &mut exit, &mut kernel, &mut user) }.unwrap();
    (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)
}

/// The launcher self-update helper is killed after installation. The next
/// startup sweep removes only the files owned by that hand-off.
#[cfg(windows)]
#[test]
fn a_hand_off_killed_after_installing_is_cleaned_up_by_a_later_start() {
    let stage = Stage::new();
    let root = stage.root.path().to_owned();
    std::fs::write(stage.directory.join(helper::HELPER_EXE), b"copy of the old launcher").unwrap();
    std::fs::write(stage.directory.join("download.bin"), b"part").unwrap();
    // A folder that is not a staging folder, holding the same names.
    let installer = installer_name((0, 7, 0));
    let foreign = root.join("not-ours");
    std::fs::create_dir(&foreign).unwrap();
    for name in [helper::HELPER_EXE, helper::OWNER, installer.as_str()] {
        std::fs::write(foreign.join(name), b"user file").unwrap();
    }
    // A real process stands in for the helper and records itself as owner.
    let mut helper_process = std::process::Command::new("ping.exe")
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    owner_file(&stage.directory, Identity { pid: helper_process.id(), created: creation_time(&helper_process) });

    // The launcher the installer started (/R) sweeps while the helper still runs.
    sweep(&root, crate::process_identity::liveness, SystemTime::now());
    assert_eq!(stage.names().len(), 4, "a running helper keeps its files: {:?}", stage.names());

    helper_process.kill().unwrap();
    helper_process.wait().unwrap();
    // The next start, at once: no age needed for a dead owner.
    sweep(&root, crate::process_identity::liveness, SystemTime::now());
    assert!(!stage.directory.exists(), "left: {:?}", stage.names());
    for name in [helper::HELPER_EXE, helper::OWNER, installer.as_str()] {
        assert!(foreign.join(name).exists(), "{name} outside a staging folder is kept");
    }

    // A helper that finished cleans up all but its own running copy; a later
    // start removes that once the folder is an hour old.
    let stage = Stage::new();
    std::fs::write(stage.directory.join(helper::HELPER_EXE), b"copy of the old launcher").unwrap();
    std::fs::write(stage.directory.join("user-notes.txt"), b"keep").unwrap();
    assert_eq!(run(&stage.inputs(), stage.root.path(), &FakeDeps::working()), Outcome::Installed);
    assert_eq!(stage.names(), [helper::HELPER_EXE, "user-notes.txt"]);
    sweep(stage.root.path(), |_| Liveness::Alive, SystemTime::now());
    assert_eq!(stage.names(), [helper::HELPER_EXE, "user-notes.txt"], "the helper may still be exiting");
    sweep(stage.root.path(), |_| Liveness::Alive, SystemTime::now() + Duration::from_secs(2 * 60 * 60));
    assert_eq!(stage.names(), ["user-notes.txt"], "only the update's own file goes");
}

#[test]
fn a_failure_log_is_kept_for_a_week() {
    let stage = Stage::new();
    let root = stage.root.path().to_owned();
    owner_file(&stage.directory, Identity { pid: 1, created: 1 });
    std::fs::write(stage.directory.join(helper::LOG), b"stage=installer-exit").unwrap();
    let stale = |_: Identity| Liveness::Stale;
    sweep(&root, stale, SystemTime::now());
    assert_eq!(stage.names(), ["helper.log"]);
    sweep(&root, stale, SystemTime::now() + Duration::from_secs(8 * 24 * 60 * 60));
    assert!(!stage.directory.exists());
}

#[test]
fn install_waits_for_games_servers_tasks_and_downloads() {
    assert_eq!(busy_reason(Activity::default()), None);
    assert_eq!(busy_reason(Activity { games: 1, ..Activity::default() }), Some("update.gameRunning"));
    assert_eq!(busy_reason(Activity { servers: true, ..Activity::default() }), Some("update.serverRunning"));
    assert_eq!(busy_reason(Activity { tasks: true, ..Activity::default() }), Some("update.tasksRunning"));
    assert_eq!(busy_reason(Activity { update_download: true, ..Activity::default() }), Some("update.downloading"));

    let stage = Stage::new();
    let state = LauncherState::test_fixture(stage.root.path().join("profile"), Default::default(), crate::storage::test_client());
    let service = UpdateService::default();
    let servers = crate::server_manager::ServerRegistry::default();
    assert_eq!(activity(&state, &service, &servers).unwrap(), Activity::default());
    state.games.fixture_running_root(&stage.root.path().join("game"));
    assert_eq!(activity(&state, &service, &servers).unwrap().games, 1);
    let task = state.control.begin("install", "1.21.1", "fixture").unwrap();
    assert!(activity(&state, &service, &servers).unwrap().tasks);
    state.control.finish(&task, None);
    service.download_state.store(RUNNING, std::sync::atomic::Ordering::SeqCst);
    assert!(activity(&state, &service, &servers).unwrap().update_download);
    assert!(!activity(&state, &service, &servers).unwrap().servers);
    servers.fixture_alive("fixture-server");
    assert!(activity(&state, &service, &servers).unwrap().servers);
    assert!(servers.try_hold().is_some(), "the server lock is free while no operation runs");
    drop(state);
}

#[test]
fn the_helper_copy_never_replaces_a_file_and_the_command_carries_only_fixed_values() {
    let stage = Stage::new();
    let package = super::manifest::Package {
        version: (0, 7, 0).into(),
        tag: "v0.7.0".into(),
        file_name: installer_name((0, 7, 0)),
        size: BYTES.len() as u64,
        sha256: sha(BYTES),
        source: Source::GitHub,
    };
    let fake = super::download::StagedUpdate::for_test(stage.directory.clone(), stage.installer.clone(), package);
    let source = stage.root.path().join("launcher.exe");
    std::fs::write(&source, b"launcher binary").unwrap();
    let copy = install::copy_helper(&source, &fake).unwrap();
    assert_eq!(copy.file_name().unwrap(), helper::HELPER_EXE);
    assert_eq!(std::fs::read(&copy).unwrap(), b"launcher binary");
    assert!(install::copy_helper(&source, &fake).is_err(), "an existing helper copy is never replaced");

    let parent = Identity { pid: 11, created: 12 };
    let command = install::helper_command(&copy, &fake, parent, &source, "error text", "logs text");
    let args: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
    assert_eq!(args, [helper::ARGUMENT]);
    let envs: HashMap<String, String> = command
        .get_envs()
        .filter_map(|(key, value)| Some((key.to_string_lossy().into_owned(), value?.to_string_lossy().into_owned())))
        .collect();
    assert_eq!(envs[helper::env::PARENT_PID], "11");
    assert_eq!(envs[helper::env::PARENT_CREATED], "12");
    assert_eq!(envs[helper::env::SHA256], sha(BYTES));
    assert_eq!(envs[helper::env::SIZE], BYTES.len().to_string());
    assert_eq!(PathBuf::from(&envs[helper::env::INSTALLER]), stage.installer);
    let allowed = ["SystemRoot", "SystemDrive", "PATH", "LOCALAPPDATA", "TEMP", "TMP", "USERPROFILE"];
    assert!(
        envs.keys().all(|key| key.starts_with("VOXELIGHT_UPD_") || allowed.iter().any(|name| name.eq_ignore_ascii_case(key))),
        "{envs:?}"
    );
    fake.hand_off();
}

#[cfg(windows)]
#[test]
fn the_hand_off_accepts_only_a_ready_line() {
    let run_cmd = |script: &str| {
        let mut command = std::process::Command::new("cmd.exe");
        command.args(["/D", "/C", script]).stdout(std::process::Stdio::piped());
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(install::hand_off(command))
    };
    assert_eq!(run_cmd("echo READY"), Ok(()));
    assert!(run_cmd("echo ERROR").is_err());
    assert!(run_cmd("exit 1").is_err());
}

#[test]
fn aurora_waits_for_a_short_lived_reader_before_installing() {
    let stage = Stage::new();
    let deps = FakeDeps { readers: 2.into(), ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Installed);
    assert!(deps.called("installer"));
    assert_eq!(*deps.pauses.borrow(), [Duration::from_millis(200); 2]);
}

#[test]
fn aurora_reopens_even_when_a_reader_stays_after_the_abort() {
    let stage = Stage::new();
    let deps = FakeDeps { readers: 1000.into(), ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
    assert!(!deps.called("installer"));
    assert!(deps.called("relaunch"));
    let pauses = deps.pauses.borrow();
    assert_eq!(pauses.len(), 20);
    assert!(pauses.iter().all(|&delay| delay == Duration::from_millis(200)));
    assert_eq!(pauses.iter().sum::<Duration>(), Duration::from_secs(4));
    assert_eq!(*deps.reason.borrow(), Some("update.fileBusy"));
}

#[test]
fn another_launcher_from_the_same_folder_stops_the_install() {
    let stage = Stage::new();
    let deps = FakeDeps { others: Ok(ExecutableUse::Launcher), ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
    assert!(deps.pauses.borrow().is_empty());
    assert!(!deps.called("installer"), "the other launcher still uses the executable");
    assert!(deps.called("relaunch"), "restore the original profile even when another profile is open");
    assert_eq!(*deps.reason.borrow(), Some("update.otherInstance"));
    let log = std::fs::read_to_string(stage.directory.join("helper.log")).unwrap();
    assert!(log.contains("stage=other-instance\r\n"), "{log}");

    let stage = Stage::new();
    let deps = FakeDeps { others: Err("rm failed".into()), ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed, "an unconfirmed check fails closed");
    assert!(!deps.called("installer"));
    assert!(deps.called("relaunch"));
    assert_eq!(*deps.reason.borrow(), Some("update.otherInstanceUnknown"));
}

#[test]
fn a_start_failure_keeps_the_os_error_in_the_log() {
    let stage = Stage::new();
    let deps = FakeDeps { exit_code: Err(Some(1260)), ..FakeDeps::working() };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
    let log = std::fs::read_to_string(stage.directory.join("helper.log")).unwrap();
    assert_eq!(*deps.reason.borrow(), Some("update.startFailed"));
    assert!(log.contains("stage=start-installer") && log.contains("win32_error=1260"), "{log}");
}

#[test]
fn the_installer_and_the_relaunch_get_the_users_environment_not_the_helpers() {
    let stage = Stage::new();
    let deps = FakeDeps { exit_code: Ok(1), ..FakeDeps::working() };
    run(&stage.inputs(), stage.root.path(), &deps);
    for (what, environment) in [("installer", deps.installer_env.borrow().clone()), ("relaunch", deps.relaunch_env.borrow().clone())] {
        let environment = environment.unwrap_or_else(|| panic!("{what} got an environment"));
        let get = |name: &str| environment.iter().find(|(key, _)| key == name).map(|(_, value)| value.to_string_lossy().into_owned());
        assert_eq!(get("JAVA_HOME").as_deref(), Some("C:/Java"), "{what}: the user's variables");
        assert_eq!(get("VOXELIGHT_LAUNCHER_DATA_DIR").as_deref(), Some("D:/profile"), "{what}: the profile override");
        assert!(!environment.iter().any(|(key, _)| key.to_string_lossy().starts_with("VOXELIGHT_UPD_")), "{what}: no hand-off values");
    }
    assert_eq!(helper::child_environment(None, &[]), None);
}

#[cfg(windows)]
#[test]
fn the_helper_really_runs_with_only_the_fixed_environment() {
    let stage = Stage::new();
    // A probe batch file prints the environment it receives.
    let probe = stage.root.path().join("probe.cmd");
    std::fs::write(&probe, "@set\r\n").unwrap();
    let package = super::manifest::Package {
        version: (0, 7, 0).into(),
        tag: "v0.7.0".into(),
        file_name: installer_name((0, 7, 0)),
        size: BYTES.len() as u64,
        sha256: sha(BYTES),
        source: Source::GitHub,
    };
    let staged = super::download::StagedUpdate::for_test(stage.directory.clone(), stage.installer.clone(), package);
    let mut command = std::process::Command::new(&probe);
    install::apply_helper_environment(&mut command, &staged, Identity { pid: 1, created: 2 }, &probe, "error", "logs");
    let output = command.output().unwrap();
    staged.hand_off();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    // cmd.exe adds a few of its own; nothing else of this test process may arrive.
    let cmd_own = ["COMSPEC", "PATHEXT", "PROMPT"];
    let allowed = ["SYSTEMROOT", "SYSTEMDRIVE", "PATH", "LOCALAPPDATA", "TEMP", "TMP", "USERPROFILE"];
    let keys: Vec<String> = text.lines().filter_map(|line| line.split_once('=').map(|(key, _)| key.to_ascii_uppercase())).collect();
    assert!(keys.iter().any(|key| key == "VOXELIGHT_UPD_SHA256"), "{text}");
    for key in &keys {
        assert!(
            key.starts_with("VOXELIGHT_UPD_") || allowed.contains(&key.as_str()) || cmd_own.contains(&key.as_str()),
            "unexpected variable {key} in the helper environment"
        );
    }
    assert!(!keys.iter().any(|key| key == "CARGO" || key == "USERNAME"), "inherited variables are cleared");
}

/// Started by the test below with the helper's environment.
#[cfg(windows)]
#[test]
#[ignore = "a probe, not a test"]
fn print_the_environment_for_the_installer() {
    // Folders of Windows only: the rest of the environment is private.
    for (name, value) in crate::process_identity::user_environment().unwrap() {
        let name = name.to_string_lossy();
        if ["ProgramData", "ALLUSERSPROFILE", "PUBLIC", "ProgramFiles", "SystemDrive", "PSModulePath"].contains(&name.as_ref()) {
            println!("{name}={}", value.to_string_lossy());
        }
    }
}

#[cfg(windows)]
#[test]
fn the_installer_and_the_new_launcher_get_every_folder_of_windows() {
    let stage = Stage::new();
    let package = super::manifest::Package {
        version: (0, 7, 0).into(),
        tag: "v0.7.0".into(),
        file_name: installer_name((0, 7, 0)),
        size: BYTES.len() as u64,
        sha256: sha(BYTES),
        source: Source::GitHub,
    };
    let staged = super::download::StagedUpdate::for_test(stage.directory.clone(), stage.installer.clone(), package);
    let exe = std::env::current_exe().unwrap();
    let mut command = std::process::Command::new(&exe);
    command.args(["--ignored", "--nocapture", "print_the_environment_for_the_installer"]);
    install::apply_helper_environment(&mut command, &staged, Identity { pid: 1, created: 2 }, &exe, "error", "logs");
    let output = command.output().unwrap();
    staged.hand_off();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(text.contains("ProgramData="), "{text}");
    assert!(!text.contains("%SystemDrive%"), "{text}");
}

#[test]
fn aurora_review_reports_a_failure_even_with_an_unsettled_game() {
    let stage = Stage::new();
    let state = LauncherState::test_fixture(stage.root.path().join("Aurora"), Default::default(), crate::storage::test_client());
    let service = UpdateService::on_startup(helper::failure_code("--update-failed=file-busy"));
    let servers = crate::server_manager::ServerRegistry::default();
    state.games.unsettled.store(true, std::sync::atomic::Ordering::Release);
    assert_eq!(state_with(&state, &service, &servers).unwrap().failure, Some("update.fileBusy"));
    assert!(state_with(&state, &service, &servers).is_err());
}

#[test]
fn aurora_review_reopening_the_same_profile_during_install_explains_the_failure() {
    let stage = Stage::new();
    let profile = stage.root.path().join("Aurora");
    std::fs::create_dir(&profile).unwrap();
    let other = std::rc::Rc::new(RefCell::new(None));
    let held = other.clone();
    let directory = profile.clone();
    let deps = FakeDeps {
        during_install: Some(Box::new(move || {
            *held.borrow_mut() = Some(crate::state::open_profile_lock(&directory).ok().unwrap());
        })),
        exit_code: Ok(1),
        ..FakeDeps::working()
    };
    assert_eq!(run(&stage.inputs(), stage.root.path(), &deps), Outcome::Failed);
    assert_eq!(*deps.reason.borrow(), Some("update.installerFailed"));
    assert!(matches!(crate::state::open_profile_lock(&profile), Err(crate::state::ProfileLoadError::InUse(_))));
    let conflict = crate::integrity::profile_in_use(&profile, None);
    let text = crate::integrity::with_update_failure(conflict.clone(), *deps.reason.borrow());
    assert!(text.ends_with(&conflict));
    assert!(text.contains("installer") || text.contains("安装程序"), "{text}");
}

#[test]
fn aurora_reads_the_reason_once_before_checking_for_updates() {
    let stage = Stage::new();
    let state = LauncherState::test_fixture(stage.root.path().join("Aurora"), Default::default(), crate::storage::test_client());
    let service = UpdateService::default();
    let servers = crate::server_manager::ServerRegistry::default();
    *service.failure.lock().unwrap() = helper::failure_code("--update-failed=other-instance-check");
    assert_eq!(state_with(&state, &service, &servers).unwrap().failure, Some("update.otherInstanceUnknown"));
    assert_eq!(state_with(&state, &service, &servers).unwrap().failure, None);
}

#[test]
fn the_gate_holds_both_locks_and_blocks_downloads_until_exit() {
    let stage = Stage::new();
    let state = LauncherState::test_fixture(stage.root.path().join("profile"), Default::default(), crate::storage::test_client());
    let service = UpdateService::default();
    let servers = crate::server_manager::ServerRegistry::default();
    let exe = stage.root.path().join("voxelight-launcher.exe");
    let me = Identity { pid: 5, created: 6 };
    let code = |result: AppResult<InstallGate>| result.err().map(|error| error.code);
    let alone = |_: &Path, _: Option<Identity>| Ok(ExecutableUse::Free);

    {
        let _busy = state.operation.try_lock().unwrap();
        assert_eq!(code(hold_idle(&state, &service, &servers, &exe, me, alone)).as_deref(), Some("update.tasksRunning"));
    }
    {
        let _starting = servers.try_hold().unwrap();
        assert_eq!(code(hold_idle(&state, &service, &servers, &exe, me, alone)).as_deref(), Some("update.serverRunning"));
    }
    let queued = state.control.begin("install", "1.21.1", "fixture").unwrap();
    assert_eq!(code(hold_idle(&state, &service, &servers, &exe, me, alone)).as_deref(), Some("update.tasksRunning"));
    state.control.finish(&queued, None);

    let other = |_: &Path, except: Option<Identity>| {
        assert_eq!(except, Some(Identity { pid: 5, created: 6 }), "this launcher is the exception");
        Ok(ExecutableUse::Launcher)
    };
    assert_eq!(code(hold_idle(&state, &service, &servers, &exe, me, other)).as_deref(), Some("update.otherInstance"));
    let busy = |_: &Path, _: Option<Identity>| Ok(ExecutableUse::Busy);
    assert_eq!(code(hold_idle(&state, &service, &servers, &exe, me, busy)).as_deref(), Some("update.fileBusy"));
    let unknown = |_: &Path, _: Option<Identity>| Err("rm failed".to_owned());
    assert_eq!(code(hold_idle(&state, &service, &servers, &exe, me, unknown)).as_deref(), Some("update.otherInstanceUnknown"));
    assert_eq!(service.download_state.load(std::sync::atomic::Ordering::SeqCst), IDLE, "a refusal gives the state back");

    let gate = hold_idle(&state, &service, &servers, &exe, me, alone).unwrap();
    assert!(state.operation.try_lock().is_err(), "the operation lock is held");
    assert!(servers.try_hold().is_none(), "the server lock is held");
    let root = stage.root.path().join("updates");
    let blocked = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(download_with(&state, &service, &FakeNever, &root, &|_, _| {}));
    assert_eq!(blocked.err().as_deref(), Some("更新已在下载中"), "no download starts after the gate");
    drop(gate);
    assert!(state.operation.try_lock().is_ok() && servers.try_hold().is_some());
    assert_eq!(service.download_state.load(std::sync::atomic::Ordering::SeqCst), IDLE);
    drop(state);
}

/// A transport that must never be used.
struct FakeNever;

impl super::sources::Transport for FakeNever {
    fn send(&self, request: super::sources::Request) -> futures_util::future::BoxFuture<'_, Result<super::sources::Response, String>> {
        panic!("unexpected request to {}", request.url)
    }
}

#[cfg(windows)]
fn junction(alias: &Path, target: &Path) {
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(alias.to_string_lossy().replace('/', r"\"))
        .arg(target.to_string_lossy().replace('/', r"\"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[cfg(windows)]
#[test]
fn the_sweep_and_the_helper_never_follow_a_junctioned_staging_folder() {
    let stage = Stage::new();
    let outside = stage.root.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    owner_file(&outside, Identity { pid: 1, created: 1 });
    std::fs::write(outside.join(installer_name((0, 7, 0))), BYTES).unwrap();
    std::fs::write(outside.join(helper::HELPER_EXE), b"user file").unwrap();
    let alias = stage.root.path().join(uuid::Uuid::new_v4().simple().to_string());
    junction(&alias, &outside);
    sweep(stage.root.path(), |_| Liveness::Stale, SystemTime::now() + Duration::from_secs(30 * 24 * 60 * 60));
    let installer = alias.join(installer_name((0, 7, 0)));
    let refused = validate_staging(&installer, stage.root.path());
    let _ = std::fs::remove_dir(&alias);
    assert!(outside.join(installer_name((0, 7, 0))).exists() && outside.join(helper::HELPER_EXE).exists(), "nothing behind the junction was removed");
    assert!(refused.is_err(), "the helper refuses an installer reached through a junction");
}
