use crate::{
    java_runtimes::{JAVA_EXECUTABLE, clean_runtime_stages, create_runtime_stage, java_candidates, java_candidates_with_path, java_constraint, managed_runtime_intact, managed_runtime_root, needs_official_install, pick_intact_java, publish_runtime, verify_runtime_files},
    minecraft::*,
};
use sha1::Sha1;
use sha2::Digest;
use std::{path::PathBuf, time::Duration};

#[test]
fn runtime_stage_cannot_shadow_an_existing_runtime_or_publish_missing_files() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let data = fixture.path();
        let live = data.join("runtimes/java-runtime-gamma/17");
        let current = live.join("bin").join(JAVA_EXECUTABLE);
        fs::create_dir_all(current.parent().unwrap()).unwrap();
        fs::write(&current, b"previous").unwrap();
        let mut stage = create_runtime_stage(data).unwrap();
        let file = |path: PathBuf| Download {
            path, url: String::new(), size: Some(3), sha1: format!("{:x}", Sha1::digest(b"new")),
        };
        let manifest = file(stage.path().join("runtime-manifest.json"));
        let java = file(stage.path().join("bin").join(JAVA_EXECUTABLE));
        let library = file(stage.path().join("dependency.dll"));
        fs::create_dir_all(java.path.parent().unwrap()).unwrap();
        fs::write(&manifest.path, b"new").unwrap();
        fs::write(&java.path, b"new").unwrap();
        let found = java_candidates(&Config::default(), data);
        assert!(found.contains(&current));
        assert!(!found.contains(&java.path));
        let control = crate::downloads::DownloadControl::default();
        let files = [java, library];
        assert!(verify_runtime_files(&control, &manifest, &files).await.is_err());
        fs::write(&files[1].path, b"bad").unwrap();
        assert!(verify_runtime_files(&control, &manifest, &files).await.is_err());
        assert_eq!(fs::read(&current).unwrap(), b"previous");
        fs::write(&files[1].path, b"new").unwrap();
        verify_runtime_files(&control, &manifest, &files).await.unwrap();
        publish_runtime(&mut stage, &live).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"new");
        assert_eq!(fs::read(live.join("dependency.dll")).unwrap(), b"new");
        assert!(!stage.path().exists());
        let source = crate::storage::executable_source(include_str!("../java_runtimes.rs"));
        let install = source.split_once("async fn install_official_java(").unwrap().1.split_once("\n}").unwrap().0;
        assert!(install.contains("let root = stage.path()"));
        assert!(install.find("verify_runtime_files(").unwrap() < install.find("inspect_java(").unwrap());
        assert!(install.find("inspect_java(").unwrap() < install.find("publish_runtime(").unwrap());
    });
}

#[test]
fn runtime_cleanup_skips_active_recent_and_unrelated_folders() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests").join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let active = create_runtime_stage(fixture.path()).unwrap();
    let mut abandoned = create_runtime_stage(fixture.path()).unwrap();
    let old = abandoned.path().to_owned();
    abandoned.preserve();
    drop(abandoned);
    let parent = old.parent().unwrap();
    let other = parent.join("unrelated");
    fs::create_dir(&other).unwrap();
    let modified = fs::metadata(&old).unwrap().modified().unwrap();
    clean_runtime_stages(parent, modified + Duration::from_secs(24 * 3600));
    assert!(old.exists());
    clean_runtime_stages(parent, modified + Duration::from_secs(25 * 3600));
    assert!(!old.exists());
    assert!(!old.with_extension("lock").exists());
    assert!(active.path().is_dir() && other.is_dir());
}

#[test]
fn java_discovery_sees_the_active_profile_runtime_without_executing_candidate() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("managed-java-{}", uuid::Uuid::new_v4())),
    ).unwrap();
    // Candidate bytes are deliberately not executable; discovery scans
    // filesystem locations independently of running java -version.
    let active = fixture.path().join("active-fallback");
    let game = fixture.path().join("isolated-game");
    let sentinels = [
        active.join("runtimes/java-runtime-gamma/fixture/bin").join(JAVA_EXECUTABLE),
        game.join("runtime/fixture/bin").join(JAVA_EXECUTABLE),
        fixture.path().join("nominal-primary/runtimes/fixture/bin").join(JAVA_EXECUTABLE),
    ];
    for file in &sentinels {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file,b"test path only").unwrap();
    }
    let config = Config { game_directory: game.to_string_lossy().into_owned(), ..Config::default() };
    let found = java_candidates(&config, &active);
    assert!(found.contains(&sentinels[0]));
    assert!(!found.contains(&sentinels[1]), "a game folder is not permission to probe executables");
    assert!(!found.contains(&sentinels[2]));
}

#[cfg(windows)]
#[test]
fn managed_java_aliases_share_one_candidate_and_cannot_bypass_verification() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                .join(format!("java-alias-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let data = fixture.path().join("José");
        let relative = Path::new("runtimes/java-runtime-gamma/17.0.8");
        let root = data.join(relative);
        let java = root.join("bin").join(JAVA_EXECUTABLE);
        fs::create_dir_all(java.parent().unwrap()).unwrap();
        fs::write(&java, b"java").unwrap();
        let manifest = json!({"files": {"lib/security/cacerts": {
            "type":"file", "downloads":{"raw":{"url":"", "size":4, "sha1":format!("{:x}", Sha1::digest(b"cert"))}},
        }}});
        fs::write(root.join("runtime-manifest.json"), manifest.to_string()).unwrap();
        let alias = fixture.path().join("JOSÉ").join(relative).join("bin").join(JAVA_EXECUTABLE);
        assert!(alias.is_file());
        let managed = JavaRuntime {
            path: java.display().to_string(), version: "17.0.8".into(), major: 17, is_64bit: true,
        };
        let other = JavaRuntime { path: alias.display().to_string(), ..managed.clone() };
        let constraint = java_constraint(&json!({"javaVersion":{"majorVersion":17}}), None);
        let auto = Config::default();
        let selected = pick_intact_java(vec![managed, other.clone()], &auto, &data, &constraint).await;
        assert!(needs_official_install(&auto, &selected, &constraint), "the alias hid a missing certificate store");

        // Supply the same alternate spelling as the first discovery candidate.
        let pinned = Config { java_path: other.path, ..auto };
        let found = java_candidates(&pinned, &data);
        assert!(found.contains(&alias));
        assert!(!found.contains(&java), "probed the same runtime under both spellings");

        // The executable itself can disappear between discovery and selection.
        fs::remove_file(&java).unwrap();
        assert!(managed_runtime_root(&data, alias.to_str().unwrap()).is_some());
    });
}

#[test]
fn h1_long_path_does_not_hide_managed_java() {
    let data = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
            .join(format!("long-path-{}", uuid::Uuid::new_v4())),
    ).unwrap();
    let java = data.path().join("runtimes/java-runtime-gamma/17/bin").join(JAVA_EXECUTABLE);
    fs::create_dir_all(java.parent().unwrap()).unwrap();
    fs::write(&java, b"java").unwrap();
    let paths = std::env::join_paths((0..81).map(|i| data.path().join(format!("missing-{i}")))).unwrap();
    let found = java_candidates_with_path(&Config::default(), data.path(), Some(paths));
    assert!(found.contains(&java));
}

#[test]
fn a_managed_runtime_that_lost_a_listed_file_is_not_reused() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/core-tests")
                .join(format!("damaged-java-{}", uuid::Uuid::new_v4())),
        ).unwrap();
        let data = crate::storage::to_process_path(&fixture.path().canonicalize().unwrap()).unwrap();
        let root = data.join("runtimes/java-runtime-gamma/17.0.8");
        let entry = |bytes: &[u8]| json!({"type": "file", "downloads": {"raw": {
            "url": "https://piston-data.mojang.com/v1/objects/fixture", "size": bytes.len(),
            "sha1": format!("{:x}", Sha1::digest(bytes)),
        }}});
        let manifest = json!({"files": {
            "bin": {"type": "directory"},
            "bin/java.exe": entry(b"java"),
            "bin/javaw.exe": entry(b"javaw"),
            "lib/security/cacerts": entry(b"certificates"),
        }});
        for (path, bytes) in [
            ("bin/java.exe", b"java".as_slice()),
            ("bin/javaw.exe", b"javaw".as_slice()),
            ("lib/security/cacerts", b"certificates"),
            ("runtime-manifest.json", &serde_json::to_vec(&manifest).unwrap()),
        ] {
            fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            fs::write(root.join(path), bytes).unwrap();
        }
        let managed = JavaRuntime {
            path: root.join("bin").join(JAVA_EXECUTABLE).to_string_lossy().into_owned(),
            version: "17.0.8".into(),
            major: 17,
            is_64bit: true,
        };
        let system = JavaRuntime { path: "C:/java/21/bin/java.exe".into(), version: "21".into(), major: 21, is_64bit: true };
        let runtimes = vec![managed.clone(), system];
        let metadata = json!({"javaVersion": {"majorVersion": 17}});
        let constraint = java_constraint(&metadata, None);
        let auto = Config { java_auto_download: true, ..Config::default() };
        let pick = |config: Config| {
            let (runtimes, data, constraint) = (runtimes.clone(), &data, &constraint);
            async move { pick_intact_java(runtimes, &config, data, constraint).await }
        };
        assert_eq!(pick(auto.clone()).await.unwrap().path, managed.path);
        assert_eq!(pick(Config { java_path: managed.path.clone(), ..auto.clone() }).await.unwrap().major, 17);

        fs::remove_file(root.join("lib/security/cacerts")).unwrap();
        let selected = pick(auto.clone()).await;
        assert_eq!(selected.as_ref().unwrap().major, 21);
        // The required runtime is installed again through the staged path.
        assert!(needs_official_install(&auto, &selected, &constraint));
        let pinned = Config { java_path: managed.path.clone(), ..auto.clone() };
        let damaged = pick(pinned).await.unwrap_err();
        assert_eq!(crate::errors::expected(damaged.to_string()).code, "java.managedDamaged");
        #[cfg(windows)]
        {
            let windowed = JavaRuntime {
                path: root.join("bin/javaw.exe").to_string_lossy().into_owned(),
                ..managed.clone()
            };
            let pin = Config { java_path: windowed.path.clone(), ..auto.clone() };
            let error = pick_intact_java(vec![windowed], &pin, &data, &constraint).await.unwrap_err();
            assert_eq!(crate::errors::expected(error.to_string()).code, "java.managedDamaged");
        }
        let external = Config { java_path: runtimes[1].path.clone(), ..auto.clone() };
        assert_eq!(pick(external).await.unwrap().major, 21);
        // A path can still exist and no longer be a readable file.
        fs::create_dir(root.join("lib/security/cacerts")).unwrap();
        assert_eq!(pick(auto.clone()).await.unwrap().major, 21);
        fs::remove_dir(root.join("lib/security/cacerts")).unwrap();
        fs::write(root.join("lib/security/cacerts"), b"certificates").unwrap();
        let manifest = root.join("runtime-manifest.json");
        fs::remove_file(&manifest).unwrap();
        assert_eq!(pick(auto.clone()).await.unwrap().major, 21);
        fs::write(&manifest, br#"{"files":{}}"#).unwrap();
        assert_eq!(pick(auto.clone()).await.unwrap().major, 21);
        fs::remove_file(&manifest).unwrap();
        fs::create_dir(&manifest).unwrap();
        assert_eq!(pick(auto).await.unwrap().major, 21);
    });
}

const RUNTIME_MARKER_TEST: &str = ".voxelight-last-used";

struct RuntimeSweepFixture {
    _holder: crate::staging::StagingDirectory,
    data: PathBuf,
    game: PathBuf,
}

impl RuntimeSweepFixture {
    fn new() -> Self {
        let holder = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("target/core-tests")
                .join(format!("runtime-sweep-{}", uuid::Uuid::new_v4())),
        )
        .unwrap();
        let data = holder.path().join("data");
        let game = holder.path().join("game");
        fs::create_dir_all(data.join("runtimes")).unwrap();
        fs::create_dir_all(&game).unwrap();
        Self { _holder: holder, data, game }
    }

    fn state(
        &self,
        mutate: impl FnOnce(&mut crate::models::Persisted),
    ) -> crate::state::LauncherState {
        let config = crate::models::Config {
            game_directory: self.game.to_string_lossy().into_owned(),
            java_auto_download: true,
            ..crate::models::Config::default()
        };
        let mut config = config;
        config.normalize_game_folders();
        let mut persisted = crate::models::Persisted { config, ..Default::default() };
        mutate(&mut persisted);
        crate::state::LauncherState::test_fixture(
            self.data.clone(),
            persisted,
            crate::storage::test_client(),
        )
    }

    fn runtime(&self, component: &str, version: &str, age: Option<Duration>) -> PathBuf {
        let root = self.data.join("runtimes").join(component).join(version);
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin").join(JAVA_EXECUTABLE), b"java-bytes").unwrap();
        if let Some(age) = age {
            let marker = root.join(RUNTIME_MARKER_TEST);
            fs::write(&marker, b"").unwrap();
            set_age(&marker, age);
        }
        root
    }

    fn game_version(&self, id: &str, java_major: u32) {
        let directory = self.game.join("versions").join(id);
        fs::create_dir_all(&directory).unwrap();
        let metadata = json!({
            "id": id,
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "majorVersion": java_major }
        });
        fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }
}

fn set_age(path: &Path, age: Duration) {
    let file = fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(std::time::SystemTime::now() - age).unwrap();
}

fn sweep_runtimes(state: &crate::state::LauncherState) {
    crate::pack_cleanup::cleanup_stale_pack_staging(state);
}

fn recent_file(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| std::time::SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < Duration::from_secs(60))
}

fn removing_stage_folders(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root.join("runtime-staging"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix("removing-")
                        .is_some_and(|token| uuid::Uuid::parse_str(token).is_ok())
                })
        })
        .collect()
}

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    let text = |path: &Path| path.to_string_lossy().replace('/', "\\");
    let status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J", &text(link), &text(target)])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "mklink /J failed");
}

#[test]
fn runtime_sweep_removes_runtime_unused_for_31_days_and_logs_it() {
    let fixture = RuntimeSweepFixture::new();
    let old = fixture.runtime(
        "java-runtime-gamma",
        "17.0.8",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(!old.exists(), "an unused runtime is removed");
    assert!(removing_stage_folders(&fixture.data).is_empty());
    let log = fs::read_to_string(state.data_dir.join("logs/launcher-current.log"))
        .expect("the sweep writes an info line");
    let info: Vec<_> = log.lines().filter(|line| line.contains(" [info] ")).collect();
    assert_eq!(info.len(), 1, "one info line for the sweep: {log}");
    assert!(info[0].contains("runtimes/java-runtime-gamma/17.0.8"), "{}", info[0]);
    assert!(info[0].contains("（10 字节）"), "{}", info[0]);
}

#[test]
fn runtime_sweep_keeps_runtime_used_29_days_ago() {
    let fixture = RuntimeSweepFixture::new();
    let recent = fixture.runtime(
        "java-runtime-gamma",
        "17.0.8",
        Some(Duration::from_secs(29 * 24 * 60 * 60)),
    );
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(recent.is_dir(), "a runtime used 29 days ago stays");
}

#[test]
fn runtime_sweep_keeps_a_runtime_without_marker_and_writes_one() {
    let fixture = RuntimeSweepFixture::new();
    let root = fixture.runtime("java-runtime-gamma", "17.0.8", None);
    let marker = root.join(RUNTIME_MARKER_TEST);
    assert!(!marker.exists());
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(root.is_dir(), "a runtime without a marker is kept");
    assert!(marker.is_file(), "the sweep creates the missing marker");
    assert!(recent_file(&marker));
}

#[cfg(windows)]
#[test]
fn runtime_sweep_keeps_pinned_runtimes_with_verbatim_and_different_case_paths() {
    let fixture = RuntimeSweepFixture::new();
    let global = fixture.runtime(
        "java-runtime-gamma",
        "17.0.8",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let instance = fixture.runtime(
        "java-runtime-delta",
        "21.0.1",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let global_pin = format!(
        r"\\?\{}",
        global.join("bin").join(JAVA_EXECUTABLE).display()
    );
    let instance_pin = instance
        .join("bin")
        .join(JAVA_EXECUTABLE)
        .to_string_lossy()
        .to_ascii_uppercase();
    let state = fixture.state(|persisted| {
        persisted.config.java_path = global_pin;
        persisted.instances.push(crate::models::Instance {
            id: "pinned".into(),
            version_id: "1.20.4".into(),
            java_path: Some(instance_pin),
            ..Default::default()
        });
    });
    sweep_runtimes(&state);
    assert!(global.is_dir(), "a pinned runtime is kept with a verbatim path");
    assert!(instance.is_dir(), "a pinned runtime is kept with another case");
}

#[test]
fn runtime_sweep_keeps_newest_needed_runtime_and_removes_older_unused_one() {
    let fixture = RuntimeSweepFixture::new();
    fixture.game_version("1.20.4", 17);
    let older = fixture.runtime(
        "java-runtime-gamma",
        "17.0.8",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let newest = fixture.runtime(
        "java-runtime-gamma",
        "17.0.9",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(newest.is_dir(), "the newest runtime of a needed component stays");
    assert!(!older.exists(), "the older unused runtime of the same component goes");
}

#[test]
fn runtime_sweep_keeps_newest_runtime_needed_by_a_managed_server() {
    let fixture = RuntimeSweepFixture::new();
    let older = fixture.runtime(
        "java-runtime-delta",
        "21.0.1",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let newest = fixture.runtime(
        "java-runtime-delta",
        "21.0.9",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let id = uuid::Uuid::new_v4().to_string();
    let directory = fixture.data.join("servers").join(&id);
    fs::create_dir_all(&directory).unwrap();
    let definition = json!({
        "id": id,
        "name": "Server fixture",
        "versionId": "1.21.1",
        "createdAt": "2026-01-01T00:00:00Z",
        "settings": {},
        "javaMajor": 21
    });
    fs::write(directory.join("server.json"), definition.to_string()).unwrap();
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(newest.is_dir(), "the newest runtime needed by a server stays");
    assert!(!older.exists(), "the older runtime needed by nothing goes");
}

#[test]
fn runtime_sweep_keeps_java_for_an_imported_server_without_a_recorded_major() {
    let fixture = RuntimeSweepFixture::new();
    let old_age = Duration::from_secs(31 * 24 * 60 * 60);
    let needed = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
    let unrelated = fixture.runtime("java-runtime-gamma", "17.0.8", Some(old_age));
    let id = uuid::Uuid::new_v4().to_string();
    let directory = fixture.data.join("servers").join(&id);
    let metadata = directory
        .join("metadata/versions/1.21.1/1.21.1.json");
    fs::create_dir_all(metadata.parent().unwrap()).unwrap();
    fs::write(
        &metadata,
        json!({
            "id": "1.21.1",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "majorVersion": 21 },
            "libraries": []
        })
        .to_string(),
    )
    .unwrap();
    let definition = json!({
        "id": id,
        "name": "Imported server",
        "versionId": "1.21.1",
        "createdAt": "2026-01-01T00:00:00Z",
        "settings": {},
        "source": "imported"
    });
    fs::write(directory.join("server.json"), definition.to_string()).unwrap();
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(needed.is_dir(), "the server's version metadata keeps its Java 21 runtime");
    assert!(!unrelated.exists(), "an unrelated older runtime still goes");
}

#[test]
fn runtime_sweep_keeps_runtime_needed_by_an_instance_outside_configured_folders() {
    let fixture = RuntimeSweepFixture::new();
    let old_age = Duration::from_secs(31 * 24 * 60 * 60);
    let needed = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
    let unrelated = fixture.runtime("java-runtime-gamma", "17.0.8", Some(old_age));
    let external = fixture._holder.path().join("external-game");
    let profile = external.join("versions/pack/pack.json");
    fs::create_dir_all(profile.parent().unwrap()).unwrap();
    fs::write(
        &profile,
        json!({
            "id": "pack",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "javaVersion": { "majorVersion": 21 },
            "libraries": []
        })
        .to_string(),
    )
    .unwrap();
    let state = fixture.state(|persisted| {
        persisted.instances.push(crate::models::Instance {
            id: "outside".into(),
            name: "Outside".into(),
            version_id: "pack".into(),
            game_folder: external.to_string_lossy().into_owned(),
            ..Default::default()
        });
    });
    sweep_runtimes(&state);
    assert!(needed.is_dir(), "the instance's own game folder keeps its Java 21 runtime");
    assert!(!unrelated.exists(), "an unrelated older runtime still goes");
}

#[test]
fn runtime_sweep_keeps_java_8_for_a_version_without_java_version() {
    let fixture = RuntimeSweepFixture::new();
    let old_age = Duration::from_secs(31 * 24 * 60 * 60);
    let directory = fixture.game.join("versions/default8");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join("default8.json"),
        json!({
            "id": "default8",
            "type": "release",
            "mainClass": "net.minecraft.client.main.Main",
            "libraries": []
        })
        .to_string(),
    )
    .unwrap();
    let legacy = fixture.runtime("jre-legacy", "1.8.0", Some(old_age));
    let unrelated = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(legacy.is_dir(), "launch defaults a profile without javaVersion to Java 8");
    assert!(!unrelated.exists(), "an unrelated older runtime still goes");
}

#[test]
fn runtime_sweep_keeps_every_runtime_when_a_java_requirement_is_unknown() {
    let fixture = RuntimeSweepFixture::new();
    let old_age = Duration::from_secs(31 * 24 * 60 * 60);
    let gamma = fixture.runtime("java-runtime-gamma", "17.0.8", Some(old_age));
    let delta = fixture.runtime("java-runtime-delta", "21.0.1", Some(old_age));
    let id = uuid::Uuid::new_v4().to_string();
    let directory = fixture.data.join("servers").join(&id);
    fs::create_dir_all(&directory).unwrap();
    let definition = json!({
        "id": id,
        "name": "Unknown server",
        "versionId": "1.21.1",
        "createdAt": "2026-01-01T00:00:00Z",
        "settings": {},
        "source": "imported"
    });
    fs::write(directory.join("server.json"), definition.to_string()).unwrap();
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(gamma.is_dir() && delta.is_dir(), "an unknown requirement keeps every runtime");
    drop(state);

    // A corrupt installed version profile is also unknown.
    let broken = fixture.game.join("versions/broken");
    fs::create_dir_all(&broken).unwrap();
    fs::write(broken.join("broken.json"), b"{not json").unwrap();
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(gamma.is_dir() && delta.is_dir(), "an unresolved installed profile keeps every runtime");
}

#[test]
fn runtime_sweep_keeps_unknown_components_without_a_known_major() {
    let fixture = RuntimeSweepFixture::new();
    let root = fixture.runtime(
        "java-runtime-unknown",
        "1.0.0",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(root.is_dir(), "a component whose major cannot be told is kept");
}

#[test]
fn runtime_sweep_keeps_everything_when_java_auto_download_is_false() {
    let fixture = RuntimeSweepFixture::new();
    let old = fixture.runtime(
        "java-runtime-gamma",
        "17.0.8",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let leftover = fixture.data.join("runtime-staging").join(format!(
        "removing-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&leftover).unwrap();
    fs::write(leftover.join("keep"), b"left").unwrap();
    let state = fixture.state(|persisted| {
        persisted.config.java_auto_download = false;
    });
    sweep_runtimes(&state);
    assert!(old.is_dir());
    assert!(leftover.is_dir(), "the whole sweep is skipped");
}

#[cfg(windows)]
#[test]
fn runtime_sweep_keeps_a_runtime_with_bin_java_open_whole() {
    let fixture = RuntimeSweepFixture::new();
    let root = fixture.runtime(
        "java-runtime-gamma",
        "17.0.8",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let java = root.join("bin").join(JAVA_EXECUTABLE);
    let held = fs::OpenOptions::new().read(true).open(&java).unwrap();
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(root.is_dir(), "the runtime stays whole while Java is open");
    assert!(java.is_file());
    assert!(root.join(RUNTIME_MARKER_TEST).is_file());
    assert!(removing_stage_folders(&fixture.data).is_empty());
    drop(held);
    sweep_runtimes(&state);
    assert!(!root.exists(), "the released runtime is swept next time");
}

#[cfg(windows)]
#[test]
fn runtime_sweep_skips_component_and_version_junctions_and_never_follows_inner_links() {
    let fixture = RuntimeSweepFixture::new();
    let old_age = Duration::from_secs(31 * 24 * 60 * 60);
    let outside_component = fixture.data.join("outside-component");
    let hidden_runtime = outside_component.join("17.0.8");
    fs::create_dir_all(hidden_runtime.join("bin")).unwrap();
    fs::write(hidden_runtime.join("bin").join(JAVA_EXECUTABLE), b"keep").unwrap();
    fs::write(hidden_runtime.join(RUNTIME_MARKER_TEST), b"").unwrap();
    set_age(&hidden_runtime.join(RUNTIME_MARKER_TEST), old_age);
    let component_link = fixture.data.join("runtimes").join("java-runtime-gamma");
    junction(&component_link, &outside_component);

    let outside_version = fixture.data.join("outside-version");
    fs::create_dir_all(outside_version.join("bin")).unwrap();
    fs::write(outside_version.join("bin").join(JAVA_EXECUTABLE), b"keep").unwrap();
    fs::write(outside_version.join(RUNTIME_MARKER_TEST), b"").unwrap();
    set_age(&outside_version.join(RUNTIME_MARKER_TEST), old_age);
    let delta = fixture.data.join("runtimes").join("java-runtime-delta");
    fs::create_dir_all(&delta).unwrap();
    let version_link = delta.join("21.0.1");
    junction(&version_link, &outside_version);

    let outside_inner = fixture.data.join("outside-inner");
    fs::create_dir_all(&outside_inner).unwrap();
    fs::write(outside_inner.join("keep.txt"), b"keep").unwrap();
    let inner_runtime = fixture.runtime(
        "java-runtime-epsilon",
        "25.0.1",
        Some(old_age),
    );
    let inner_link = inner_runtime.join("linked");
    junction(&inner_link, &outside_inner);

    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(hidden_runtime.is_dir(), "a component junction is never followed");
    assert!(hidden_runtime.join("bin").join(JAVA_EXECUTABLE).is_file());
    assert!(version_link.is_dir(), "a version junction is skipped");
    assert!(outside_version.join("bin").join(JAVA_EXECUTABLE).is_file());
    assert!(!inner_runtime.exists(), "the real unused runtime is removed");
    assert_eq!(
        fs::read(outside_inner.join("keep.txt")).unwrap(),
        b"keep",
        "a junction inside the removed runtime is removed as a link, not walked"
    );
    let _ = fs::remove_dir(&component_link);
    let _ = fs::remove_dir(&version_link);
}

#[test]
fn runtime_sweep_does_not_run_while_the_operation_lock_is_held() {
    let fixture = RuntimeSweepFixture::new();
    let old = fixture.runtime(
        "java-runtime-gamma",
        "17.0.8",
        Some(Duration::from_secs(31 * 24 * 60 * 60)),
    );
    let state = fixture.state(|_| {});
    let held = state.operation.try_lock().unwrap();
    sweep_runtimes(&state);
    assert!(old.is_dir(), "the runtime sweep does not run under the lock");
    drop(held);
    sweep_runtimes(&state);
    assert!(!old.exists(), "the sweep runs once the lock is free");
}

#[test]
fn runtime_sweep_removes_only_removing_uuid_folders_from_runtime_staging() {
    let fixture = RuntimeSweepFixture::new();
    let staging = fixture.data.join("runtime-staging");
    let leftover = staging.join(format!("removing-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(leftover.join("bin")).unwrap();
    fs::write(leftover.join("bin").join(JAVA_EXECUTABLE), b"old").unwrap();
    let keeping = staging.join(format!("other-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&keeping).unwrap();
    fs::write(keeping.join("keep.txt"), b"keep").unwrap();
    let active = staging.join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&active).unwrap();
    fs::write(active.join("part.bin"), b"active").unwrap();
    let note = staging.join("notes.txt");
    fs::write(&note, b"note").unwrap();
    let state = fixture.state(|_| {});
    sweep_runtimes(&state);
    assert!(!leftover.exists(), "the later sweep finishes a leftover removal");
    assert!(keeping.join("keep.txt").is_file(), "other folders are left alone");
    assert!(active.join("part.bin").is_file(), "active runtime stages stay");
    assert!(note.is_file());
}

#[test]
fn picking_a_managed_runtime_refreshes_the_last_used_marker() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("runtime-pick-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let data = fixture.path().join("data");
    let root = data.join("runtimes/java-runtime-gamma/17.0.8");
    let bytes = b"java";
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::write(root.join("bin").join(JAVA_EXECUTABLE), bytes).unwrap();
    let manifest = json!({"files": {
        "bin": {"type": "directory"},
        "bin/java.exe": {"type": "file", "downloads": {"raw": {
            "url": "",
            "size": bytes.len(),
            "sha1": format!("{:x}", Sha1::digest(bytes))
        }}}
    }});
    fs::write(root.join("runtime-manifest.json"), manifest.to_string()).unwrap();
    let marker = root.join(RUNTIME_MARKER_TEST);
    fs::write(&marker, b"").unwrap();
    set_age(&marker, Duration::from_secs(31 * 24 * 60 * 60));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    assert!(runtime.block_on(managed_runtime_intact(&root)), "the marker is not part of the manifest");
    let managed = JavaRuntime {
        path: root.join("bin").join(JAVA_EXECUTABLE).to_string_lossy().into_owned(),
        version: "17.0.8".into(),
        major: 17,
        is_64bit: true,
    };
    let constraint = java_constraint(&json!({"javaVersion": {"majorVersion": 17}}), None);
    let auto = Config::default();
    let selected = runtime
        .block_on(pick_intact_java(vec![managed.clone()], &auto, &data, &constraint))
        .unwrap();
    assert_eq!(selected.path, managed.path);
    assert!(recent_file(&marker), "picking a managed runtime refreshes the marker");
}

#[test]
fn runtime_repair_preserves_occupied_backup_and_recreated_files_across_retry() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for backup_is_directory in [true, false] {
        let fixture = RuntimeSweepFixture::new();
        let staging = fixture.data.join("runtime-staging");
        let backup = staging.join("previous/java-runtime-gamma/17");
        let live = fixture.data.join("runtimes/java-runtime-gamma/17");
        let executable = Path::new("bin").join(JAVA_EXECUTABLE);
        let original = if backup_is_directory { backup.join(&executable) } else { backup.clone() };
        fs::create_dir_all(original.parent().unwrap()).unwrap();
        fs::write(&original, b"original").unwrap();
        fs::create_dir_all(live.join("conf")).unwrap();
        fs::write(live.join("conf/local.txt"), b"personal").unwrap();
        crate::java_runtimes::recover_runtime_replacements(&fixture.data);

        let mut stage = create_runtime_stage(&fixture.data).unwrap();
        let manifest = json!({"files": {(format!("bin/{JAVA_EXECUTABLE}")): {
            "type": "file", "downloads": {"raw": {
                "url": "", "size": 3, "sha1": format!("{:x}", Sha1::digest(b"new"))
            }}
        }}});
        fs::create_dir(stage.path().join("bin")).unwrap();
        fs::write(stage.path().join(&executable), b"new").unwrap();
        fs::write(stage.path().join("runtime-manifest.json"), manifest.to_string()).unwrap();
        assert!(runtime.block_on(managed_runtime_intact(stage.path())));

        // The verified source disappears just before its final rename.
        let unavailable = staging.join("unavailable");
        fs::rename(stage.path(), &unavailable).unwrap();
        assert!(publish_runtime(&mut stage, &live).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"original");
        assert_eq!(fs::read(live.join("conf/local.txt")).unwrap(), b"personal");
        fs::rename(&unavailable, stage.path()).unwrap();

        publish_runtime(&mut stage, &live).unwrap();
        crate::java_runtimes::recover_runtime_replacements(&fixture.data);
        clean_runtime_stages(&staging, std::time::SystemTime::now() + Duration::from_secs(25 * 3600));
        sweep_runtimes(&fixture.state(|_| {}));
        assert!(runtime.block_on(managed_runtime_intact(&live)));
        assert_eq!(fs::read(live.join(&executable)).unwrap(), b"new");
        assert!(!live.join("conf/local.txt").exists());
        assert!(fs::read_dir(&staging).unwrap().flatten()
            .any(|entry| fs::read(entry.path().join("conf/local.txt")).is_ok_and(|bytes| bytes == b"personal")));
        if backup_is_directory {
            let mut copies = Vec::new();
            crate::java_runtimes::find_java(&staging, 8, &mut copies);
            assert!(copies.iter().any(|path| fs::read(path).is_ok_and(|bytes| bytes == b"original")));
        } else {
            assert_eq!(fs::read(&original).unwrap(), b"original");
        }
    }
}

#[test]
fn aurora_restart_restores_only_unpublished_java_replacements() {
    let fixture = RuntimeSweepFixture::new();
    let backup = fixture.data.join("runtime-staging/previous/java-runtime-gamma");
    let live = fixture.data.join("runtimes/java-runtime-gamma");
    for version in ["17", "17.1"] {
        fs::create_dir_all(backup.join(version).join("bin")).unwrap();
        fs::write(backup.join(version).join("bin").join(JAVA_EXECUTABLE), b"old").unwrap();
    }
    fs::create_dir_all(live.join("17.1/bin")).unwrap();
    fs::write(live.join("17.1/bin").join(JAVA_EXECUTABLE), b"new").unwrap();
    let state = LauncherState::load_from(fixture.data.clone()).unwrap();
    crate::java_runtimes::recover_runtime_replacements(&state.data_dir);
    assert_eq!(fs::read(live.join("17/bin").join(JAVA_EXECUTABLE)).unwrap(), b"old");
    assert_eq!(fs::read(live.join("17.1/bin").join(JAVA_EXECUTABLE)).unwrap(), b"new");
    assert!(!backup.join("17").exists() && !backup.join("17.1").exists());
}
