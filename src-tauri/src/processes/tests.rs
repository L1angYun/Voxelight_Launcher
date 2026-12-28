#[cfg(windows)]
#[test]
fn a_game_folder_on_a_missing_drive_is_reported_as_such() {
    let letter = (b'D'..=b'Z').rev().map(char::from)
        .find(|letter| !std::path::Path::new(&format!("{letter}:\\")).exists())
        .expect("a free drive letter");
    let folder = format!("{letter}:\\games\\versions\\1.20.1");
    let error = crate::errors::expected(crate::storage::canonical_game_directory(std::path::Path::new(&folder)).unwrap_err());
    assert_eq!(error.code, "gameFolder.unavailable");
    assert_eq!(error.params["reason"], "driveMissing");
}

#[test]
fn java_environment_removes_launcher_and_private_values_only() {
    for name in [
        "Voxelight_test", "MyToken", "SECRET", "db_password", "App_Api_Key", "access_key",
        "STRIPE_SECRET_KEY", "GITHUB_TOKEN_X", "AWS_SESSION_TOKEN", "AWS_REGION",
        "AZURE_CLIENT_ID", "GOOGLE_APPLICATION_CREDENTIALS", "GH_HOST", "GITHUB_TOKEN",
        "GITLAB_TOKEN", "NPM_TOKEN", "CARGO_REGISTRY_TOKEN", "DOCKER_CONFIG",
        "SSH_AUTH_SOCK", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "DEEPSEEK_API_KEY",
        "MY_PASSWD", "DB_PASSPHRASE", "APP_APIKEY", "PRIVATE_KEY_PATH", "AUTH_HEADER",
        "CREDENTIAL_STORE", "TOKENIZER",
    ] {
        assert!(private_java_variable(name, "synthetic-value"), "{name}");
    }
    assert!(private_java_variable(
        "DATABASE_URL",
        "postgres://app:secret@db.example.invalid/app"
    ));
    assert!(!private_java_variable(
        "SLACK_WEBHOOK_URL",
        "https://hooks.example.invalid/services/T/B/X?token=fixture"
    ));
    assert!(private_java_variable(
        "SLACK_WEBHOOK_URL",
        "https://user:secret@hooks.example.invalid/services/T/B/X"
    ));
    assert!(private_java_variable("SOME_ENDPOINT", "https://token@example.invalid/api"));
    assert!(private_java_variable("SOME_ENDPOINT", "https://:secret@example.invalid/api"));
    for name in ["https_proxy", "HTTP_PROXY", "All_Proxy", "proxy"] {
        assert!(private_java_variable(name, "http://name@example.org:3128"));
        assert!(private_java_variable(name, "name:pass@example.org:3128"));
        assert!(!private_java_variable(name, "http://example.org/path@host"));
    }
    for name in ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "PATH", "OTHER"] {
        assert!(!private_java_variable(name, "http://example.org/path@host"));
    }
    for (name, value) in [
        ("PATH", r"C:\Windows\System32;C:\Program Files\Java\bin"),
        ("JAVA_HOME", r"C:\Program Files\Java\jdk-21"),
        ("APPDATA", r"C:\Users\Test\AppData\Roaming"),
        ("TEMP", r"C:\Users\Test\AppData\Local\Temp"),
        ("SystemRoot", r"C:\Windows"),
    ] {
        assert!(!private_java_variable(name, value), "{name}");
    }
    let source = crate::storage::executable_source(concat!(
        include_str!("../java_runtimes.rs"),
        include_str!("../game_launch.rs"),
    ));
    for entry in ["fn java_probe_command(", "async fn launch_prepared("] {
        let function = source.split_once(entry).unwrap().1.split_once("\n}").unwrap().0;
        assert!(function.contains("restrict_java_environment(&mut command)"));
    }
}

const DIAGNOSIS_REPORTS: [(super::DiagnosisKind, &str); 7] = [
    (super::DiagnosisKind::Memory, "memory"),
    (super::DiagnosisKind::Java, "java"),
    (super::DiagnosisKind::Mods, "mods"),
    (super::DiagnosisKind::Graphics, "graphics"),
    (super::DiagnosisKind::Directory, "directory"),
    (super::DiagnosisKind::Unknown, "unknown"),
    (super::DiagnosisKind::Empty, "empty"),
];

#[test]
fn diagnostic_report_preserves_legacy_chinese_wording_for_every_kind() {
    let snapshots: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/diagnostic-report-zh-legacy.json"
    )).unwrap();
    for (kind, key) in DIAGNOSIS_REPORTS {
        let expected = snapshots[key].as_str().unwrap()
            .replace("{PACKAGE_VERSION}", env!("CARGO_PKG_VERSION"));
        let report = super::render_diagnostic_report(
            kind, true, "fixture-version", Some("fixture-instance"), "fixture-excerpt", "fixture-time",
        );
        assert_eq!(report.replace("实例：fixture-instance\n", "实例：Some(\"fixture-instance\")\n"), expected, "{key}");
    }
}

#[test]
fn diagnostic_report_locale_keys_cover_every_kind_without_relying_on_fallback() {
    for code in super::SUPPORTED_REPORT_LOCALES {
        let locale = super::diagnostic_locale_by_code(code);
        let translated = |value: &serde_json::Value| value.as_str().is_some_and(|s| !s.trim().is_empty());
        for key in ["title", "time", "version", "instance", "noInstance", "conclusion",
                    "reason", "suggestions", "excerpt"] {
            assert!(translated(&locale["diagnosticReport"][key]), "{code}/{key}");
        }
        for (key, english) in super::diagnostic_locale_by_code("en-US")["diagnosis"].as_object().unwrap() {
            for (field, text) in english.as_object().unwrap() {
                let own = &locale["diagnosis"][key][field];
                assert!(translated(own), "{code}/{key}/{field}");
                for mark in ["{{subject}}", "{{file}}", "{{detail}}"] {
                    assert_eq!(own.as_str().unwrap().contains(mark), text.as_str().unwrap().contains(mark), "{code}/{key}/{field} {mark}");
                }
            }
        }
        for (kind, key) in DIAGNOSIS_REPORTS {
            assert_eq!(kind.locale_key(), key);
            for field in ["title", "reason", "firstSuggestion"] {
                assert!(translated(&locale["diagnosis"][key][field]), "{code}/{key}/{field}");
            }
            assert_eq!(translated(&locale["diagnosis"][key]["secondSuggestion"]), key != "empty");
        }
    }
}

#[test]
fn diagnostic_report_english_includes_plain_instance_and_keeps_excerpt_redacted() {
    let excerpt = crate::redaction::redact("access_token=fixture-credential");
    let report = super::render_diagnostic_report(
        super::DiagnosisKind::Memory, false, "1.21.1", Some("fixture-instance"), &excerpt, "fixture-time",
    );
    assert!(report.contains("Diagnostic report"), "{report}");
    assert!(report.contains("Time: fixture-time\nGame version: 1.21.1\nInstance: fixture-instance\n"));
    assert!(report.contains("Conclusion: Out of memory\n"));
    assert!(report.contains("access_token=[已隐藏]"));
    assert!(!report.contains("fixture-credential"));
}

#[test]
fn a_version_only_log_and_diagnosis_use_the_instance_isolation() {
    let holder = crate::staging::StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(root.join("logs")).unwrap();
    std::fs::write(root.join("logs/latest.log"), b"[12:00:00] [main/INFO]: shared directory\n").unwrap();
    std::fs::create_dir_all(root.join("crash-reports")).unwrap();
    std::fs::write(root.join("crash-reports/crash.txt"), b"shared crash\n").unwrap();
    std::fs::create_dir_all(root.join("versions/v/logs")).unwrap();
    std::fs::write(root.join("versions/v/logs/latest.log"), b"[12:00:00] [main/INFO]: instance directory\n").unwrap();
    let mut config = crate::models::Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..crate::models::Config::default()
    };
    config.normalize_game_folders();
    let state = crate::state::LauncherState::test_fixture(
        holder.path().join("data"),
        crate::models::Persisted {
            config,
            instances: vec![crate::models::Instance {
                id: "v".into(),
                name: "Shared V".into(),
                version_id: "v".into(),
                game_directory: root.to_string_lossy().into_owned(),
                game_folder: root.to_string_lossy().into_owned(),
                kind: "version".into(),
                isolated: false,
                ..Default::default()
            }],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    let log = super::read_game_log_inner(&state, "v", None).unwrap();
    let text: String = log
        .lines
        .iter()
        .map(|line| line.message.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("shared directory"), "{text}");
    assert!(!text.contains("instance directory"), "{text}");
    let diagnosis = super::diagnose_instance_inner(&state, "v".into(), None).unwrap();
    assert!(diagnosis.excerpt.contains("shared crash"), "{}", diagnosis.excerpt);
}

#[test]
fn diagnostic_report_missing_instance_has_a_localized_label() {
    for (zh, label) in [(true, "实例：无实例"), (false, "Instance: No instance")] {
        let report = super::render_diagnostic_report(
            super::DiagnosisKind::Empty, zh, "fixture-version", None, "", "fixture-time",
        );
        assert!(report.lines().any(|line| line == label), "{report}");
    }
}

#[cfg(windows)]
#[test]
fn r4_configured_junction_resolves_before_validation_of_instance_children() {
    struct Junction(std::path::PathBuf);
    impl Drop for Junction {
        fn drop(&mut self) { let _ = std::fs::remove_dir(&self.0); }
    }
    let owned = crate::staging::StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/game-path-tests")
            .join(uuid::Uuid::new_v4().to_string())
    ).unwrap();
    let physical = owned.path().join("physical");
    let alias = owned.path().join("alias");
    std::fs::create_dir(&physical).unwrap();
    let junction = |alias: &std::path::Path, target: &std::path::Path| {
        let output = std::process::Command::new("cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(alias.to_string_lossy().replace('/', r"\"))
            .arg(target.to_string_lossy().replace('/', r"\")).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        Junction(alias.to_owned())
    };
    let _root_junction = junction(&alias, &physical);
    let root = alias.join("games");
    let config = crate::models::Config {
        game_directory: root.display().to_string(), version_isolation: true, ..Default::default()
    };
    let version = crate::instance_paths::game_directory(&config, "1.20.1", None).unwrap();
    assert_eq!(version, physical.join("games/versions/1.20.1"));
    let game = root.join("instances/game");
    let instance = crate::models::Instance {
        id: "game".into(), game_directory: game.display().to_string(),
        version_id: "1.20.1".into(), ..Default::default()
    };
    let resolved = crate::instance_paths::game_directory(&config, "1.20.1", Some(&instance)).unwrap();
    assert_eq!(resolved, physical.join("games/instances/game"));
    std::fs::create_dir_all(resolved.parent().unwrap()).unwrap();
    let _child_junction = junction(&resolved, &physical);
    assert!(crate::instance_paths::game_directory(&config, "1.20.1", Some(&instance)).is_err(),
        "links below the approved root must remain forbidden");
}
use chrono::TimeZone;
use crate::{
    launch_files::latest_stamp, processes::*,
    redaction::{REGISTERED_SECRET_LIMIT, SecretRegistry, register_launch_credentials, register_secret},
    running_games::TrackedGame,
};

struct GameLogFixture {
    root: PathBuf,
    state: LauncherState,
    game: PathBuf,
}

impl GameLogFixture {
    fn new(contents: Option<&[u8]>) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/game-log-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let data = root.join("data");
        let game = root.join("game");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(game.join("logs")).unwrap();
        if let Some(contents) = contents {
            std::fs::write(game.join("logs/latest.log"), contents).unwrap();
        }
        let state = LauncherState::test_fixture(
            data,
            crate::models::Persisted::default(),
            crate::storage::test_client(),
        );
        state.update(|profile| {
            profile.config.game_directory = game.display().to_string();
            profile.config.version_isolation = false;
            Ok(())
        }).unwrap();
        Self { root, state, game }
    }

    fn read(&self) -> Result<GameLog, String> {
        read_game_log_inner(&self.state, "1.21.1", None)
    }

    fn cleanup(self) {
        drop(self.state);
        let _ = std::fs::remove_dir_all(self.root);
    }
}

const PATCH_HASH: &str = "c6e89cb7f1f3cd341165755d3ad03d611282bfb8acc7686854780a6944f6e149";
const PATCH_LINE: &str = concat!(
    "Using Voxelight patched lwjgl.dll (LWJGL 3.3.3, SHA-256 ",
    "c6e89cb7f1f3cd341165755d3ad03d611282bfb8acc7686854780a6944f6e149). ",
    "Source: https://github.com/L1angYun/Voxelight_Launcher/tree/main/third-party/lwjgl",
);

fn patched_session(contents: Option<&[u8]>) -> GameLogFixture {
    let fixture = GameLogFixture::new(contents);
    fixture.state.update(|data| {
        data.instances.push(serde_json::from_value(serde_json::json!({
            "id": "pack", "versionId": "1.21.1", "kind": "version",
            "gameDirectory": fixture.game, "gameFolder": fixture.game,
            "lastPlayed": (chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
            "lastPatchedLwjgl": {"version": "3.3.3", "sha256": PATCH_HASH},
        })).unwrap());
        Ok(())
    }).unwrap();
    fixture
}

#[test]
fn follow_appended_startup_ignores_prior_graphics_marker() {
    let old = "[main/INFO]: LWJGL Version: 3.1.6\n";
    let fixture = GameLogFixture::new(Some(old.as_bytes()));
    let before = latest_stamp(&fixture.game);
    let path = fixture.game.join("logs/latest.log");
    let startup = format!("{old}[main/INFO]: Starting\n");
    std::fs::write(&path, &startup).unwrap();
    let stale = logged_graphics_start(&fixture.game, before.as_ref());
    std::fs::write(&path, format!("{startup}[main/INFO]: Backend library: LWJGL\n")).unwrap();
    let current = logged_graphics_start(&fixture.game, before.as_ref());
    std::fs::write(&path, "incomplete").unwrap();
    let partial = latest_stamp(&fixture.game);
    std::fs::write(&path, "incomplete[main/INFO]: LWJGL Version: 3.1.6\n").unwrap();
    let first = logged_graphics_start(&fixture.game, partial.as_ref());
    fixture.cleanup();
    assert!(!stale && current);
    assert!(first, "the first appended graphics marker is current even after a partial line");
}

#[test]
fn graphics_evidence_must_come_from_the_new_launch() {
    let fixture = GameLogFixture::new(Some(b"[main/INFO]: LWJGL Version: 3.1.6"));
    let before = latest_stamp(&fixture.game);
    assert!(!logged_graphics_start(&fixture.game, before.as_ref()));
    std::fs::write(fixture.game.join("logs/latest.log"), "[main/INFO]: Backend library: LWJGL").unwrap();
    assert!(logged_graphics_start(&fixture.game, before.as_ref()));
    fixture.cleanup();
}

#[test]
fn patched_lwjgl_running_record_round_trips_and_legacy_records_stay_unchanged() {
    let mut saved = serde_json::json!({
        "gameId": "test", "pid": 12, "versionId": "pack", "instanceId": "pack",
        "gameDirectory": "C:/game", "startedAt": "2026-12-01T03:00:00Z"
    });
    let read = |record| serde_json::to_value(serde_json::from_value::<RunningGame>(record).unwrap()).unwrap();
    assert_eq!(read(saved.clone()), saved);
    // A later launcher build still reports the hash of the build that actually ran.
    saved["patchedLwjgl"] = serde_json::json!({"version": "3.3.3", "sha256": "a".repeat(64)});
    assert_eq!(read(saved.clone()), saved);
}

#[test]
fn patched_lwjgl_invalid_record_metadata_cannot_inject_report_lines() {
    for (version, hash) in [("3.3.3\nforged", PATCH_HASH), ("3.3.3", "bad\nhash")] {
        let game: RunningGame = serde_json::from_value(serde_json::json!({
            "gameId": "test", "pid": 12, "versionId": "pack", "instanceId": "pack",
            "gameDirectory": "C:/game", "startedAt": "2026-12-01T03:00:00Z",
            "patchedLwjgl": {"version": version, "sha256": hash},
        })).unwrap();
        assert!(serde_json::to_value(game).unwrap().get("patchedLwjgl").is_none());
    }
}

#[test]
fn patched_lwjgl_game_log_header_does_not_edit_minecrafts_log() {
    let original = b"[09:00] [main/INFO]: starting\n";
    let fixture = patched_session(Some(original));
    let log = fixture.read().unwrap();
    let after = std::fs::read(fixture.game.join("logs/latest.log")).unwrap();
    fixture.cleanup();
    assert_eq!(after, original);
    assert_eq!(log.lines[0].message, PATCH_LINE);
    assert_eq!(log.lines[0].level, GameLogLevel::Info);
    assert_eq!(log.lines[1].message, "starting");
    assert_eq!(log.lines.len(), 2);
}

#[test]
fn patched_lwjgl_header_does_not_label_a_previous_sessions_log() {
    let fixture = patched_session(Some(b"before this launch"));
    std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
        .set_modified((chrono::Utc::now() - chrono::Duration::minutes(2)).into()).unwrap();
    let log = fixture.read().unwrap();
    fixture.cleanup();
    assert!(log.path.is_none());
    assert_eq!(log.lines.len(), 1);
    assert_eq!(log.lines[0].message, PATCH_LINE);
}

#[test]
fn patched_lwjgl_disclosure_is_scoped_to_its_session_in_a_shared_directory() {
    let fixture = patched_session(Some(b"after another instance started"));
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir(&reports).unwrap();
    std::fs::write(reports.join("first.txt"), "OutOfMemoryError").unwrap();
    std::fs::File::options().write(true).open(reports.join("first.txt")).unwrap()
        .set_modified((chrono::Utc::now() - chrono::Duration::seconds(45)).into()).unwrap();
    std::fs::write(reports.join("second.txt"), "ModResolutionException").unwrap();
    fixture.state.update(|data| {
        data.instances.push(crate::models::Instance {
            id: "other".into(), version_id: "other".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(),
            last_played: Some((chrono::Utc::now() - chrono::Duration::seconds(30)).to_rfc3339()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    let log = fixture.read().unwrap();
    let first = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
    let second = diagnostic_export_text(&fixture.state, "other", Some("other"), &reviewed_diagnosis(&fixture.state, "other", Some("other")).unwrap().review_hash, "now").unwrap();
    fixture.cleanup();
    assert!(first.contains("OutOfMemoryError") && !first.contains("ModResolutionException"));
    assert!(second.contains("ModResolutionException") && !second.contains(PATCH_LINE));
    assert!(first.contains(PATCH_LINE));
    assert!(log.path.is_none());
    assert_eq!(log.lines[0].message, PATCH_LINE);
}

#[test]
fn an_exported_report_names_an_option_without_its_value() {
    let fixture = patched_session(Some(b"[12:00:00] [main/ERROR]: Minecraft has crashed!\nCaused by: java.lang.UnsatisfiedLinkError: no lwjgl in java.library.path: D:\\Aurora\\Private\n"));
    fixture.state.update(|data| {
        for row in &mut data.instances { row.jvm_arguments = Some("-Dorg.lwjgl.librarypath=D:\\Aurora\\Private".into()); }
        Ok(())
    }).unwrap();
    let shown = reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap();
    let report = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &shown.review_hash, "now").unwrap();
    fixture.cleanup();
    assert!(shown.diagnosis.finding.unwrap().subject.unwrap().ends_with("Private"));
    assert!(report.contains("-Dorg.lwjgl.librarypath") && !report.contains("Private"), "{report}");
}

#[test]
fn repeated_shared_launch_does_not_move_the_first_sessions_boundary() {
    let fixture = patched_session(Some(b"other game log"));
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir(&reports).unwrap();
    let crash = reports.join("other.txt");
    std::fs::write(&crash, "ModResolutionException").unwrap();
    let now = chrono::Utc::now();
    let at = |seconds| now - chrono::Duration::seconds(seconds);
    for file in [crash, fixture.game.join("logs/latest.log")] {
        std::fs::File::options().write(true).open(file).unwrap().set_modified(at(20).into()).unwrap();
    }
    fixture.state.update(|data| {
        data.instances.push(Instance {
            id: "other".into(), version_id: "other".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    // The launched path can be canonicalized through a junction, while
    // both registered instances still refer to the same configured path.
    let resolved = fixture.root.join("resolved-game");
    let mut other = RunningGame::new("g", 1, "other", Some("other".into()), &resolved, &fixture.game);
    for seconds in [30, 10] {
        other.started_at = at(seconds).to_rfc3339();
        save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &other, LaunchFiles::default()).unwrap();
    }
    // Reopen the saved session history as a later diagnosis would.
    let profile = fixture.state.data_dir.clone();
    let saved = serde_json::from_slice(&std::fs::read(profile.join("state.json")).unwrap()).unwrap();
    drop(fixture.state);
    let state = LauncherState::test_fixture(profile, saved, crate::storage::test_client());
    let diagnosis = diagnose_instance_inner(&state, "1.21.1".into(), Some("pack".into())).unwrap();
    let report = diagnostic_export_text(&state, "1.21.1", Some("pack"), &reviewed_diagnosis(&state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
    let log = read_game_log_inner(&state, "1.21.1", Some("pack")).unwrap();
    drop(state);
    std::fs::remove_dir_all(fixture.root).unwrap();
    assert_eq!(diagnosis.excerpt, PATCH_LINE);
    assert!(report.contains(PATCH_LINE) && !report.contains("ModResolutionException"));
    assert!(log.path.is_none());
    assert_eq!(log.lines.len(), 1);
}

#[test]
fn first_launch_after_upgrade_preserves_a_known_shared_boundary() {
    let fixture = patched_session(Some(b"other game log"));
    let now = chrono::Utc::now();
    std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
        .set_modified((now - chrono::Duration::seconds(20)).into()).unwrap();
    fixture.state.update(|data| {
        data.instances.push(Instance {
            id: "other".into(), version_id: "other".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(),
            last_played: Some((now - chrono::Duration::seconds(30)).to_rfc3339()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    assert!(fixture.read().unwrap().path.is_none());
    let other = RunningGame::new("g", 1, "other", Some("other".into()), &fixture.game, &fixture.game);
    save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &other, LaunchFiles::default()).unwrap();
    let log = fixture.read().unwrap();
    fixture.cleanup();
    assert!(log.path.is_none());
}

#[test]
fn patched_lwjgl_diagnosis_discloses_build_without_changing_classification_or_redaction() {
    let fixture = patched_session(Some(b"OutOfMemoryError\naccess_token=example-secret\n"));
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    fixture.cleanup();
    assert_eq!(diagnosis.kind, DiagnosisKind::Memory);
    assert!(!diagnosis.excerpt.contains("example-secret"));
    assert!(diagnosis.excerpt.lines().any(|line| line == PATCH_LINE));
    assert_eq!(serde_json::to_value(diagnosis).unwrap()["patchedLwjgl"],
        serde_json::json!({"version": "3.3.3", "sha256": PATCH_HASH}));
}

#[test]
fn patched_lwjgl_crash_report_export_keeps_disclosure_when_tail_is_truncated() {
    let fixture = patched_session(None);
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir(&reports).unwrap();
    let crash = format!("{}\nModResolutionException\n", "x".repeat(DIAGNOSTIC_TAIL_BYTES as usize));
    std::fs::write(reports.join("crash.txt"), crash).unwrap();
    let report = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
    fixture.cleanup();
    assert!(report.contains("ModResolutionException"));
    assert_eq!(report.lines().filter(|line| *line == PATCH_LINE).count(), 1);
}

#[test]
fn patched_lwjgl_early_crash_has_disclosure_even_before_the_first_log_file() {
    let fixture = patched_session(None);
    let log = fixture.read().unwrap();
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    let report = diagnostic_export_text(&fixture.state, "1.21.1", None, &reviewed_diagnosis(&fixture.state, "1.21.1", None).unwrap().review_hash, "now").unwrap();
    fixture.cleanup();
    assert_eq!(diagnosis.kind, DiagnosisKind::Empty);
    assert_eq!(diagnosis.excerpt, PATCH_LINE);
    assert!(report.contains(PATCH_LINE));
    assert_eq!(log.lines[0].message, PATCH_LINE);
}

#[test]
fn h1_report_inventory_handles_both_rounding_directions() {
    let fixture = patched_session(None);
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir_all(&reports).unwrap();
    let write = |name: &str, second: i64| {
        let path = reports.join(name);
        std::fs::write(&path, name).unwrap();
        std::fs::File::options().write(true).open(path).unwrap()
            .set_modified(chrono::Utc.timestamp_opt(second, 0).unwrap().into()).unwrap();
    };
    fixture.state.update(|data| {
        data.instances.push(Instance {
            id: "earlier".into(), version_id: "earlier".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(),
            last_played: Some(chrono::Utc.timestamp_opt(1_699_999_990, 0).unwrap().to_rfc3339()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    write("old.txt", 1_700_000_002);
    let mut game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
    game.started_at = chrono::Utc.timestamp_millis_opt(1_700_000_001_400).unwrap().to_rfc3339();
    let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let files = LaunchFiles::capture(&fixture.game, start.into());
    save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &game, files).unwrap();
    let diagnose = || diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap().excerpt;
    let before = diagnose();
    write("current.txt", 1_700_000_001);
    let after = diagnose();
    let earlier = diagnose_instance_inner(&fixture.state, "earlier".into(), Some("earlier".into())).unwrap();
    fixture.cleanup();
    assert_eq!((before.as_str(), after.as_str()), ("", "current.txt"));
    assert_eq!(earlier.excerpt, "old.txt");
}

#[test]
fn follow_same_stamp_rewrite_with_long_common_suffix_is_current() {
    let fixture = patched_session(Some(b""));
    let latest = fixture.game.join("logs/latest.log");
    let report = fixture.game.join("crash-reports/reused.txt");
    std::fs::create_dir_all(report.parent().unwrap()).unwrap();
    let game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
    let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let write = |path: &Path, message: &str| {
        std::fs::write(path, format!("{message}\n{}", "same stack\n".repeat(500))).unwrap();
        std::fs::File::options().write(true).open(path).unwrap().set_modified(start.into()).unwrap();
    };
    write(&latest, "old log");
    write(&report, "old report");
    let files = LaunchFiles::capture(&fixture.game, start.into());
    save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &game, files).unwrap();
    write(&latest, "new log");
    write(&report, "new report");
    let log = fixture.read().unwrap();
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    fixture.cleanup();
    let first = log.lines.first().and_then(|line| line.message.lines().next());
    assert_eq!((first, diagnosis.excerpt.lines().next()), (Some("new log"), Some("new report")));
}

#[test]
fn aurora_appended_log_starts_with_the_current_launch() {
    let old = "EntrypointException: Aurora from an earlier session\n";
    let fixture = patched_session(Some(old.as_bytes()));
    let game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
    let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let files = LaunchFiles::capture(&fixture.game, start.into());
    save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &game, files).unwrap();
    let log = fixture.game.join("logs/latest.log");
    let current = "GLFW error 65542: OpenGL unavailable";
    std::fs::write(&log, format!("{old}{current}")).unwrap();
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    let view = fixture.read().unwrap();
    std::fs::write(&log, "A rotated file has a different start\nOutOfMemoryError: Aurora").unwrap();
    let rotated = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    fixture.cleanup();
    assert_eq!(diagnosis.kind, DiagnosisKind::Graphics);
    assert_eq!(diagnosis.excerpt.trim(), current);
    assert_eq!(view.lines.len(), 1);
    assert_eq!(view.lines[0].message, current);
    assert_eq!(rotated.kind, DiagnosisKind::Memory);
}

#[test]
fn h1_rapid_fallback_ignores_unchanged_latest_log() {
    let fixture = patched_session(Some(b"previous patched launch"));
    let game = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
    let start = game.started_at.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let files = LaunchFiles::capture(&fixture.game, start.into());
    save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &game, files).unwrap();
    let stale = fixture.read().unwrap();
    fixture.state.update(|data| {
        let files = data.session_files.get_mut("pack").unwrap().before.as_mut().unwrap();
        files.latest.as_mut().unwrap().tail = None;
        Ok(())
    }).unwrap();
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    std::fs::write(fixture.game.join("logs/latest.log"), "current stock launch").unwrap();
    let current = fixture.read().unwrap();
    fixture.cleanup();
    assert!(stale.lines.is_empty() && diagnosis.excerpt.is_empty());
    assert_eq!(current.lines[0].message, "current stock launch");
}

#[test]
fn original_fallback_does_not_present_the_previous_patched_log_as_its_own() {
    let fixture = patched_session(Some(b"previous patched launch"));
    let path = fixture.game.join("logs/latest.log");
    std::fs::File::options().write(true).open(&path).unwrap()
        .set_modified((chrono::Utc::now() - chrono::Duration::seconds(30)).into()).unwrap();
    assert_eq!(fixture.read().unwrap().lines[0].message, PATCH_LINE);
    let original = RunningGame::new("g", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
    save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &original, LaunchFiles::default()).unwrap();
    let stale = fixture.read().unwrap();
    std::fs::write(&path, "original launch").unwrap();
    let current = fixture.read().unwrap();
    fixture.cleanup();
    assert!(stale.path.is_none() && stale.lines.is_empty());
    assert_eq!(current.lines.len(), 1);
    assert_eq!(current.lines[0].message, "original launch");
}

#[test]
fn diagnosis_skips_latest_log_written_before_the_session() {
    let fixture = GameLogFixture::new(Some(b"OutOfMemoryError"));
    let launch = chrono::Utc::now() - chrono::Duration::minutes(1);
    fixture.state.update(|data| {
        data.instances.push(crate::models::Instance {
            id: "pack".into(), version_id: "1.21.1".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(), last_played: Some(launch.to_rfc3339()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
        .set_modified((launch - chrono::Duration::seconds(3)).into()).unwrap();
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    let review = reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap();
    let report = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &review.review_hash, "now").unwrap();
    fixture.cleanup();
    assert_eq!(diagnosis.kind, DiagnosisKind::Empty);
    assert!(diagnosis.log_path.is_none() && diagnosis.excerpt.is_empty());
    assert!(!report.contains("OutOfMemoryError"));
}

#[test]
fn diagnostic_export_never_includes_unreviewed_log_or_crash_content() {
    let fixture = GameLogFixture::new(Some(b"Reviewed log line"));
    let review = || reviewed_diagnosis(&fixture.state, "1.21.1", None).unwrap();
    let reviewed = review();
    let export = |hash: &str| diagnostic_export_text(&fixture.state, "1.21.1", None, hash, "now");
    assert!(export(&reviewed.review_hash).unwrap().contains("Reviewed log line"));
    std::fs::write(fixture.game.join("logs/latest.log"), "Reviewed log line\nUnreviewed log line").unwrap();
    assert_eq!(export(&reviewed.review_hash).unwrap_err().code, "diagnostics.changed");
    let updated = review();
    assert!(export(&updated.review_hash).unwrap().contains("Unreviewed log line"));
    let crashes = fixture.game.join("crash-reports");
    std::fs::create_dir(&crashes).unwrap();
    std::fs::write(crashes.join("new.txt"), "OutOfMemoryError: Unreviewed crash").unwrap();
    assert_eq!(export(&updated.review_hash).unwrap_err().code, "diagnostics.changed");
    let crash = review();
    assert!(export(&crash.review_hash).unwrap().contains("Unreviewed crash"));
    fixture.cleanup();
}

#[test]
fn diagnosis_keeps_a_precise_crash_with_the_previous_shared_session() {
    let fixture = patched_session(Some(b"ModResolutionException"));
    let launch = chrono::Utc.timestamp_millis_opt(1_700_000_001_750).unwrap();
    fixture.state.update(|data| {
        data.instances[0].last_played = Some(launch.to_rfc3339());
        data.instances.push(Instance {
            id: "first".into(), version_id: "first".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(),
            last_played: Some((launch - chrono::Duration::seconds(10)).to_rfc3339()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir(&reports).unwrap();
    let crash = reports.join("first.txt");
    std::fs::write(&crash, "OutOfMemoryError").unwrap();
    std::fs::File::options().write(true).open(crash).unwrap()
        .set_modified((launch - chrono::Duration::milliseconds(1500)).into()).unwrap();
    let first = diagnose_instance_inner(&fixture.state, "first".into(), Some("first".into())).unwrap();
    let second = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
    fixture.cleanup();
    assert_eq!(first.kind, DiagnosisKind::Memory);
    assert!(!first.excerpt.contains(PATCH_LINE));
    assert_eq!(second.kind, DiagnosisKind::Mods);
    assert!(second.excerpt.contains(PATCH_LINE) && !second.excerpt.contains("OutOfMemoryError"));
}

/// An instance whose last session began at `start`.
fn started_instance(fixture: &GameLogFixture, start: SystemTime) {
    fixture.state.update(|data| {
        data.instances.push(Instance {
            id: "pack".into(), version_id: "1.21.1".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(),
            last_played: Some(chrono::DateTime::<chrono::Utc>::from(start).to_rfc3339()),
            jvm_arguments: Some("-XX:+UseZGC -XX:MaxGCPauseMilis=20".into()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
}

#[test]
fn a_java_that_refused_to_start_is_diagnosed_from_its_own_words() {
    let fixture = GameLogFixture::new(None);
    started_instance(&fixture, SystemTime::now());
    let output = crate::java_output::JavaOutput::default();
    for line in ["Unrecognized VM option 'MaxGCPauseMilis=20'", "Error: Could not create the Java Virtual Machine.", "accessToken=fixture-credential"] {
        output.push(&mut Default::default(), line);
    }
    let started = fixture.state.snapshot().unwrap().instances[0].last_played.clone().unwrap();
    output.save(&fixture.state.data_dir, "pack", &started).unwrap();
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
    assert_eq!((diagnosis.kind, diagnosis.topic.as_str()), (DiagnosisKind::Java, "javaOption"));
    assert_eq!(diagnosis.finding.as_ref().unwrap().subject.as_deref(), Some("-XX:MaxGCPauseMilis=20"));
    assert!(diagnosis.log_path.as_deref().unwrap().contains("java-output"));
    assert!(diagnosis.excerpt.contains("Could not create the Java Virtual Machine") && !diagnosis.excerpt.contains("fixture-credential"));
    let report = render_diagnostic_report_for_locale(&diagnosis.topic, diagnosis.finding.as_ref(), "zh-CN", "1.21.1", Some("pack"), "", "now");
    assert!(report.contains("这个参数让游戏无法启动或中途退出：-XX:MaxGCPauseMilis=20\n"), "{report}");
    fixture.cleanup();
}

#[test]
fn a_crash_is_read_with_the_loader_of_its_instance() {
    let log = b"[12:00:00] [main/ERROR]: Minecraft has crashed!\njava.lang.NoSuchMethodError: 'void net.minecraftforge.common.ForgeHooks.x()'\n\tat TRANSFORMER/lamps@1.0/org.lamps.Lamp.tick(Lamp.java:4)\n";
    for recorded in ["forge", "vanilla"] {
        let fixture = GameLogFixture::new(Some(log));
        started_instance(&fixture, SystemTime::now() - std::time::Duration::from_secs(60));
        fixture.state.update(|data| { data.instances[0].loader = recorded.into(); Ok(()) }).unwrap();
        // A version brought in from outside can know its loader better than the record.
        let version = fixture.game.join("versions/1.21.1");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::write(version.join("1.21.1.json"), r#"{"id":"1.21.1","mainClass":"x","libraries":[{"name":"net.minecraftforge:forge:1.21.1-52.0.1"}]}"#).unwrap();
        let finding = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap().finding.unwrap();
        fixture.cleanup();
        assert_eq!((finding.subject.as_deref(), finding.detail.as_deref()), (Some("lamps"), Some("Forge")), "{recorded}");
    }
}

#[test]
fn a_failure_that_never_reached_the_log_is_quoted_from_the_output() {
    let failure = "Exception in thread \"main\" java.util.zip.ZipException: zip END header not found";
    let repeated = format!("[12:00:00] [main/ERROR]: Minecraft has crashed!\n{failure}\n");
    for (log, quoted) in [("[12:00:00] [main/INFO]: ModLauncher starting\n", 1), ("[12:00:00] [main/INFO]: ModLauncher starting\n[12:00:00] [main/ERROR]: Minecraft has crashed!\njava.lang.IllegalStateException: x\n\tat a.B.c(B.java:1)\n", 1), (&repeated, 1)] {
        let fixture = GameLogFixture::new(Some(log.as_bytes()));
        started_instance(&fixture, SystemTime::now() - std::time::Duration::from_secs(60));
        let output = crate::java_output::JavaOutput::default();
        // Both have the records before it.
        for line in ["[12:00:00] [main/INFO]: ModLauncher starting", failure] { output.push(&mut Default::default(), line); }
        let started = fixture.state.snapshot().unwrap().instances[0].last_played.clone().unwrap();
        output.save(&fixture.state.data_dir, "pack", &started).unwrap();
        let excerpt = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap().excerpt;
        assert_eq!(excerpt.matches(failure).count(), quoted, "{excerpt}");
        fixture.cleanup();
    }
}

#[test]
fn a_java_crash_file_counts_only_for_its_own_session() {
    let fixture = GameLogFixture::new(Some(b"[12:00:00] [Render thread/INFO]: Loading world\n"));
    let start = SystemTime::now() - std::time::Duration::from_secs(60);
    started_instance(&fixture, start);
    let crash = fixture.game.join("hs_err_pid4242.log");
    std::fs::write(&crash, "#\n# A fatal error has been detected by the Java Runtime Environment:\n#\n# Problematic frame:\n# C  [nvoglv64.dll+0x1234]\n#\n\nEnvironment Variables:\nUSERNAME=fixture-player\n").unwrap();
    let diagnose = || diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
    let current = diagnose();
    assert_eq!((current.kind, current.topic.as_str()), (DiagnosisKind::Graphics, "graphicsDriver"));
    assert_eq!(current.finding.as_ref().unwrap().subject.as_deref(), Some("nvoglv64.dll"));
    assert!(current.excerpt.contains("hs_err_pid4242.log") && !current.excerpt.contains("fixture-player"), "{}", current.excerpt);
    assert!(!current.has_repair_target());
    std::fs::File::options().write(true).open(&crash).unwrap().set_modified(start - std::time::Duration::from_secs(600)).unwrap();
    let old = diagnose();
    assert!(old.finding.is_none() && !old.excerpt.contains("nvoglv64"), "{}", old.excerpt);
    fixture.cleanup();
}

#[test]
fn a_java_crash_file_from_just_before_a_start_is_known() {
    let fixture = GameLogFixture::new(Some(b"[12:00:00] [Render thread/INFO]: Loading world\n"));
    let crash = fixture.game.join("hs_err_pid4242.log");
    std::fs::write(&crash, "#\n# Problematic frame:\n# C  [nvoglv64.dll+0x1234]\n").unwrap();
    // The next start follows within the two seconds that file times are allowed to be off.
    let start = SystemTime::now();
    let before = LaunchFiles::capture(&fixture.game, start);
    started_instance(&fixture, start);
    fixture.state.update(|data| {
        data.session_files.insert("pack".into(), crate::launch_files::SessionFiles { directory: None, before: Some(before), after: None });
        Ok(())
    }).unwrap();
    let diagnose = || diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
    assert!(diagnose().finding.is_none());
    std::fs::write(&crash, "#\n# Problematic frame:\n# C  [atio6axx.dll+0x1234]\n").unwrap();
    assert_eq!(diagnose().finding.unwrap().subject.as_deref(), Some("atio6axx.dll"));
    fixture.cleanup();
}

#[test]
fn a_quoted_line_is_masked_before_it_is_cut() {
    let secret = format!("fixture{}", uuid::Uuid::new_v4().simple());
    crate::redaction::register_secret(&secret);
    let line = format!("Install {} {secret}", "sodium ".repeat(54));
    let fixture = GameLogFixture::new(Some(format!("[12:00:00] [main/ERROR]: Incompatible mods found!\nA solution:\n\t - {line}\n").as_bytes()));
    started_instance(&fixture, SystemTime::now() - std::time::Duration::from_secs(60));
    let finding = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap().finding.unwrap();
    assert!(finding.items[0].starts_with("Install sodium") && !finding.items[0].contains(&secret[..8]), "{}", finding.items[0]);
    fixture.cleanup();
}

#[test]
fn the_report_quotes_the_loader_and_names_the_file() {
    let fixture = GameLogFixture::new(Some("[12:00:00] [main/ERROR]: Incompatible mods found!\nnet.fabricmc.loader.impl.FormattedException: Some of your mods are incompatible with the game or each other!\nA potential solution has been determined:\n\t - Install sodium, version 0.5.3.\n\t - Remove indium.\n".as_bytes()));
    started_instance(&fixture, SystemTime::now() - std::time::Duration::from_secs(60));
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
    let render = |locale| render_diagnostic_report_for_locale(&diagnosis.topic, diagnosis.finding.as_ref(), locale, "1.21.1", Some("pack"), "", "now");
    assert!(render("en-US").contains("What the loader says:\nInstall sodium, version 0.5.3.\nRemove indium.\n"), "{}", render("en-US"));
    assert!(render("zh-CN").contains("加载器的原文：\nInstall sodium"), "{}", render("zh-CN"));
    fixture.cleanup();
}

#[test]
fn diagnosis_uses_only_the_current_session_crash_report() {
    let fixture = GameLogFixture::new(Some(b"ModResolutionException"));
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir(&reports).unwrap();
    let crash = reports.join("crash.txt");
    std::fs::write(&crash, "OutOfMemoryError").unwrap();
    let previous_even = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let launch = previous_even + std::time::Duration::from_millis(400);
    let date = chrono::DateTime::<chrono::Utc>::from(launch).to_rfc3339();
    let set_time = |time| std::fs::File::options().write(true).open(&crash).unwrap().set_modified(time).unwrap();
    let diagnose = || diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap().kind;
    // Without launch history, allow only two seconds before latest.log.
    let latest = launch + ROUNDING;
    std::fs::File::options().write(true).open(fixture.game.join("logs/latest.log")).unwrap()
        .set_modified(latest).unwrap();
    set_time(previous_even);
    assert_eq!(diagnose(), DiagnosisKind::Mods);
    set_time(latest - std::time::Duration::from_secs(3));
    assert_eq!(diagnose(), DiagnosisKind::Mods);
    set_time(latest - std::time::Duration::from_secs(2));
    assert_eq!(diagnose(), DiagnosisKind::Memory);
    fixture.state.update(|data| {
        data.instances.push(crate::models::Instance {
            id: "pack".into(), version_id: "1.21.1".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(), last_played: Some(date),
            ..Default::default()
        });
        data.instances.push(Instance {
            id: "earlier".into(), version_id: "earlier".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(),
            last_played: Some(chrono::Utc.timestamp_opt(1_699_999_990, 0).unwrap().to_rfc3339()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    set_time(launch - std::time::Duration::from_secs(3));
    assert_eq!(diagnose(), DiagnosisKind::Mods);
    // Without a pre-launch inventory, a report at the preceding even second
    // can be the current crash rounded down from just after launch.
    set_time(previous_even);
    assert_eq!(diagnose(), DiagnosisKind::Memory);
    let earlier = diagnose_instance_inner(&fixture.state, "earlier".into(), Some("earlier".into())).unwrap();
    assert!(earlier.excerpt.is_empty());
    set_time(previous_even + std::time::Duration::from_millis(250));
    assert_eq!(diagnose(), DiagnosisKind::Mods);
    set_time(launch);
    assert_eq!(diagnose(), DiagnosisKind::Memory);
    set_time(previous_even + std::time::Duration::from_secs(2));
    assert_eq!(diagnose(), DiagnosisKind::Memory);
    fixture.cleanup();
}

#[test]
fn game_log_parses_vanilla_loader_and_dated_record_shapes() {
    let fixture = GameLogFixture::new(Some(concat!(
        "[12:34:56] [Server thread/INFO]: Starting minecraft server version 1.21.1\n",
        "[12:34:56] [main/WARN] (Mod) risky option\n",
        "[23Nov2026 12:34:56.789] [Render thread/ERROR] [com.example.Mod/]: boom\n",
    ).as_bytes()));
    let log = fixture.read().unwrap();
    let path = log.path.as_deref().expect("existing log path");
    assert!(path.replace('\\', "/").ends_with("/logs/latest.log"), "{path}");
    assert!(Path::new(path).is_file(), "{path}");
    assert!(!log.truncated);
    assert_eq!(log.lines.len(), 3, "{:?}", log.lines);
    assert_eq!(log.lines[0].time.as_deref(), Some("12:34:56"));
    assert_eq!(log.lines[0].thread.as_deref(), Some("Server thread"));
    assert_eq!(log.lines[0].level, GameLogLevel::Info);
    assert_eq!(log.lines[0].message, "Starting minecraft server version 1.21.1");
    assert_eq!(log.lines[1].thread.as_deref(), Some("main"));
    assert_eq!(log.lines[1].level, GameLogLevel::Warn);
    assert_eq!(log.lines[1].message, "(Mod) risky option");
    assert_eq!(log.lines[2].time.as_deref(), Some("23Nov2026 12:34:56.789"));
    assert_eq!(log.lines[2].level, GameLogLevel::Error);
    assert_eq!(log.lines[2].message, "[com.example.Mod/]: boom");
    fixture.cleanup();
}

#[test]
fn game_log_continuations_keep_the_previous_record_and_level() {
    let fixture = GameLogFixture::new(Some(concat!(
        "[12:34:56] [main/ERROR]: java.lang.RuntimeException: boom\n",
        "\tat net.minecraft.Foo.bar(Foo.java:1)\n",
        "Caused by: java.lang.IllegalStateException: bad\n",
        "[12:34:56] [main/INFO]: recovered\n",
    ).as_bytes()));
    let log = fixture.read().unwrap();
    assert_eq!(log.lines.len(), 2, "{:?}", log.lines);
    assert_eq!(log.lines[0].level, GameLogLevel::Error);
    assert_eq!(
        log.lines[0].message,
        "java.lang.RuntimeException: boom\n\tat net.minecraft.Foo.bar(Foo.java:1)\nCaused by: java.lang.IllegalStateException: bad",
    );
    assert_eq!(log.lines[1].message, "recovered");
    fixture.cleanup();
}

#[test]
fn game_log_maps_fatal_to_error_and_trace_to_debug() {
    let fixture = GameLogFixture::new(Some(concat!(
        "[12:34:56] [main/FATAL]: fatal failure\n",
        "[12:34:56] [main/TRACE]: detailed trace\n",
        "[12:34:56] [main/DEBUG]: debug detail\n",
        "[12:34:56] [main/INFO]: ordinary\n",
    ).as_bytes()));
    let levels: Vec<_> = fixture.read().unwrap().lines.into_iter().map(|line| line.level).collect();
    assert_eq!(
        levels,
        [GameLogLevel::Error, GameLogLevel::Debug, GameLogLevel::Debug, GameLogLevel::Info],
    );
    fixture.cleanup();
}

#[test]
fn game_log_redacts_credentials_in_every_message() {
    let fixture = GameLogFixture::new(Some(concat!(
        "[12:34:56] [main/INFO]: connecting access_token=fixture-secret-token now\n",
        "[12:34:56] [main/INFO]: open https://fixture-user:fixture-pass@example.invalid/path\n",
    ).as_bytes()));
    let log = fixture.read().unwrap();
    assert!(!log.lines[0].message.contains("fixture-secret-token"), "{:?}", log.lines);
    assert!(log.lines[0].message.contains("[已隐藏]"), "{:?}", log.lines);
    assert!(!log.lines[1].message.contains("fixture-user"), "{:?}", log.lines);
    assert!(!log.lines[1].message.contains("fixture-pass"), "{:?}", log.lines);
    assert!(log.lines[1].message.contains("example.invalid/path"), "{:?}", log.lines);
    fixture.cleanup();
}

#[test]
fn game_log_redacts_the_header_fields_that_are_copied_with_a_line() {
    let fixture = GameLogFixture::new(Some(
        b"[12:34:56] [worker access_token=fixture-thread-token/INFO]: ready\n",
    ));
    let log = fixture.read().unwrap();
    let thread = log.lines[0].thread.as_deref().unwrap();
    assert!(thread.starts_with("worker") && !thread.contains("fixture-thread-token"), "{thread}");
    assert_eq!(log.lines[0].time.as_deref(), Some("12:34:56"));
    fixture.cleanup();
}

#[test]
fn game_log_reads_only_the_last_two_mebibytes() {
    let mut content = String::new();
    while content.len() <= 2 * 1024 * 1024 {
        content.push_str("[12:34:56] [main/INFO]: filler line for the tail limit\n");
    }
    content.push_str("[12:34:56] [main/INFO]: tail marker\n");
    let fixture = GameLogFixture::new(Some(content.as_bytes()));
    let log = fixture.read().unwrap();
    assert!(log.truncated);
    assert_eq!(log.lines.last().map(|line| line.message.as_str()), Some("tail marker"));
    assert!(log.lines.len() <= GAME_LOG_MAX_LINES);
    fixture.cleanup();
}

#[test]
fn game_log_keeps_at_most_the_last_five_thousand_lines() {
    let mut content = String::new();
    for index in 1..=GAME_LOG_MAX_LINES + 1 {
        content.push_str(&format!("[12:34:56] [main/INFO]: line {index}\n"));
    }
    let fixture = GameLogFixture::new(Some(content.as_bytes()));
    let log = fixture.read().unwrap();
    assert!(log.truncated);
    assert_eq!(log.lines.len(), GAME_LOG_MAX_LINES);
    assert_eq!(log.lines.first().map(|line| line.message.as_str()), Some("line 2"));
    assert_eq!(log.lines.last().map(|line| line.message.as_str()), Some("line 5001"));
    fixture.cleanup();
}

#[test]
fn game_log_missing_file_has_no_path_and_no_lines() {
    let fixture = GameLogFixture::new(None);
    let log = fixture.read().unwrap();
    assert_eq!(log.path, None);
    assert!(log.lines.is_empty());
    assert!(!log.truncated);
    fixture.cleanup();
}

#[cfg(windows)]
#[test]
fn game_log_refuses_a_junction_at_logs() {
    let fixture = GameLogFixture::new(None);
    let target = fixture.root.join("junction-target");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(
        target.join("latest.log"),
        "[12:34:56] [main/INFO]: should not be reachable\n",
    ).unwrap();
    std::fs::remove_dir(fixture.game.join("logs")).unwrap();
    let output = std::process::Command::new("cmd.exe")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(fixture.game.join("logs").to_string_lossy().replace('/', r"\"))
        .arg(target.to_string_lossy().replace('/', r"\"))
        .output().unwrap();
    assert!(output.status.success(), "{output:?}");
    let error = fixture.read().unwrap_err();
    assert!(error.contains("符号链接") || error.contains("目录联接"), "{error}");
    std::fs::remove_dir(fixture.game.join("logs")).unwrap();
    fixture.cleanup();
}

#[test]
fn diagnostics_report_accepts_mixed_case_txt_and_leaves_other_extensions_unwritten() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/diagnostic-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let not_txt = fixture.path().join("report.txt.bak");
    assert_eq!(
        write_diagnostics_file(&not_txt, b"not a report"),
        Err("请选择绝对路径的 .txt 诊断报告文件".into()),
    );
    assert!(!not_txt.exists());
    let report = fixture.path().join("Report.TxT");
    write_diagnostics_file(&report, b"diagnostics").unwrap();
    assert_eq!(std::fs::read(report).unwrap(), b"diagnostics");
}

#[test]
fn diagnostics_create_new_preserves_an_existing_file() {
    let fixture = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/diagnostic-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let report = fixture.path().join("Existing.TXT");
    std::fs::write(&report, b"previous report").unwrap();
    assert_eq!(
        write_diagnostics_file(&report, b"replacement"),
        Err("报告文件已存在，请选择新文件名以保留原文件".into()),
    );
    assert_eq!(std::fs::read(&report).unwrap(), b"previous report");
}

const STOP_FIXTURE_DIR: &str = "VOXELIGHT_M09_OWNED_TEST_DIR";

#[test]
fn game_stop_child_fixture() {
    let Some(directory) = std::env::var_os(STOP_FIXTURE_DIR) else {
        return;
    };
    let directory = std::path::PathBuf::from(directory);
    std::fs::write(directory.join("ready"), b"owned fixture").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !directory.join("exit").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::fs::write(directory.join("saved"), b"normal exit").unwrap();
}

#[test]
fn registry_serializes_mutation_snapshot_and_publication() {
    use std::sync::mpsc::channel;
    let registry = GameRegistry::default();
    registry.fixture_running_directory(Path::new("one"), None);
    registry.fixture_running_root(Path::new("two"));
    let (started, first_snapshot) = channel();
    let (resume, wait) = channel();
    let (sent, events) = channel();
    std::thread::scope(|scope| {
        let first = &registry;
        let publisher = sent.clone();
        scope.spawn(move || {
            first.change(|games| games.remove("fixture-canonical-game"), |snapshot| {
                started.send(()).unwrap();
                wait.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
                publisher.send(snapshot.len()).unwrap();
            });
        });
        first_snapshot.recv().unwrap();
        assert_eq!(registry.snapshot().unwrap().len(), 1);
        let locked = registry.publish.try_lock().is_err();
        scope.spawn(|| {
            registry.change(|games| games.remove("fixture-library-root-game"), |snapshot| {
                sent.send(snapshot.len()).unwrap();
            });
        });
        resume.send(()).unwrap();
        assert!(locked);
    });
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [1, 0]);
}

#[test]
fn recording_a_patched_game_logs_once_and_supplies_the_saved_diagnostics() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = GameLogFixture::new(None);
        let instance = Instance {
            id: "pack".into(), version_id: "1.21.1".into(), kind: "version".into(),
            game_directory: fixture.game.display().to_string(), game_folder: fixture.game.display().to_string(),
            ..Default::default()
        };
        fixture.state.update(|data| {
            data.instances.push(instance.clone());
            Ok(())
        }).unwrap();
        let child = spawn_stop_fixture(&fixture.game);
        let pid = child.id().unwrap();
        let patch = PatchedLwjgl { version: "3.3.3".into(), sha256: PATCH_HASH.into() };
        let id = uuid::Uuid::new_v4().to_string();
        let (game, mut child) = record_game(
            None, &fixture.state, &fixture.state.admit_file_write().unwrap(), &id, child, pid, "1.21.1", Some(&instance), &fixture.game, &fixture.game,
            Some(patch.clone()), LaunchFiles::default(), chrono::Utc::now(),
        ).await.unwrap();
        child.kill().await.unwrap();
        let data = &fixture.state.data_dir;
        let launcher = std::fs::read_to_string(data.join("logs/launcher-current.log")).unwrap_or_default();
        let saved: crate::models::Persisted =
            serde_json::from_slice(&std::fs::read(data.join("state.json")).unwrap()).unwrap();
        let log = fixture.read().unwrap();
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
        let report = diagnostic_export_text(&fixture.state, "1.21.1", Some("pack"), &reviewed_diagnosis(&fixture.state, "1.21.1", Some("pack")).unwrap().review_hash, "now").unwrap();
        fixture.cleanup();
        assert_eq!(launcher.lines().filter(|line| line.ends_with(&format!(" [info] {PATCH_LINE}"))).count(), 1);
        assert_eq!(saved.instances[0].last_played.as_ref(), Some(&game.started_at));
        assert_eq!(saved.instances[0].last_patched_lwjgl, Some(patch));
        assert_eq!(log.lines[0].message, PATCH_LINE);
        assert_eq!(diagnosis.excerpt, PATCH_LINE);
        assert_eq!(report.lines().filter(|line| *line == PATCH_LINE).count(), 1);
    });
}

#[cfg(windows)]
#[test]
fn recovered_game_guards_directories_and_credits_one_session() {
    use std::fs;
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let holder = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let root = holder.path().join("game");
        let directory = root.join("versions/pack");
        fs::create_dir_all(&directory).unwrap();
        let instance = crate::models::Instance {
            id: "instance".into(),
            version_id: "pack".into(),
            name: "Pack".into(),
            game_directory: directory.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let data = crate::models::Persisted {
            config: Config { game_directory: root.to_string_lossy().into_owned(), ..Default::default() },
            instances: vec![instance.clone()],
            ..Default::default()
        };
        let profile = holder.path().join("data");
        let state = LauncherState::test_fixture(profile.clone(), data.clone(), crate::storage::test_client());
        let child = spawn_stop_fixture(&directory);
        let pid = child.id().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let (game, mut child) = record_game(
            None, &state, &state.admit_file_write().unwrap(), &id, child, pid, "pack", Some(&instance), &directory, &root,
            Some(PatchedLwjgl { version: "3.3.3".into(), sha256: PATCH_HASH.into() }),
            LaunchFiles::default(), chrono::Utc::now(),
        ).await.unwrap();
        let path = record_path(&profile, &id).unwrap();
        let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["name"], "Pack");
        assert_eq!(saved["game"], serde_json::to_value(&game).unwrap());
        assert_eq!(saved["game"]["patchedLwjgl"], serde_json::json!({"version":"3.3.3", "sha256":PATCH_HASH}));
        assert_eq!(saved["game"].as_object().unwrap().len(), 7);
        assert_eq!(saved.as_object().unwrap().len(), 4);
        saved["game"]["startedAt"] = (chrono::Utc::now() - chrono::Duration::seconds(30)).to_rfc3339().into();
        fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        drop(state);

        let state = LauncherState::test_fixture(profile.clone(), data, crate::storage::test_client());
        let mut wait = None;
        recover_records(&state, |games| assert_eq!(games.len(), 1), |game_id, live_pid, actor| {
            assert_eq!((game_id.as_str(), live_pid), (id.as_str(), pid));
            wait = Some(tokio::spawn(actor.wait()));
        });
        assert_eq!(state.games.list().len(), 1);
        let resumed = state.snapshot().unwrap().instances[0].total_play_time;
        assert!((30..60).contains(&resumed), "resumed with {resumed} seconds");
        let snapshot = serde_json::to_value(&state.games.list()[0]).unwrap();
        assert_eq!(snapshot, saved["game"]);
        assert!(state.games.require_root_stopped(&root).is_err());
        assert!(state.games.require_instance_stopped("instance").is_err());
        assert!(crate::instance_guards::require_target_stopped(&state, "pack", Some("instance")).is_err());
        for launching in [true, false] {
            assert!(state.games.require_directory_stopped(&directory, None, launching).is_err());
        }
        let owner = state.games.stop_handle(&id).unwrap();
        assert_eq!(owner.request(false).await.unwrap(), StopStatus::ForceRequired);
        assert_eq!(owner.request(true).await.unwrap(), StopStatus::Stopped);
        let exit = wait.unwrap().await.unwrap();
        assert!(exit.requested_stop);
        assert_eq!(exit.code(), child.wait().await.unwrap().code());
        state.games.games.lock().unwrap().get_mut(&id).unwrap().clock -= std::time::Duration::from_secs(10);
        assert!(unregister(&state, &id, |snapshot| assert!(snapshot.is_empty())).unwrap());
        assert!(!unregister(&state, &id, |_| {}).unwrap());
        assert!(!path.exists());
        let instance = &state.snapshot().unwrap().instances[0];
        assert!((resumed + 10..resumed + 30).contains(&instance.total_play_time));
        assert_eq!(instance.play_days.values().sum::<u64>(), instance.total_play_time);
        assert!(state.games.require_root_stopped(&root).is_ok());
        assert!(state.games.require_directory_stopped(&directory, None, false).is_ok());
        assert!(crate::instance_guards::require_target_stopped(&state, "pack", Some("instance")).is_ok());
    });
}

#[cfg(windows)]
fn ended_session() -> (crate::state::SameRootFixture, RunningGame, PathBuf) {
    let fixture = crate::state::SameRootFixture::new();
    let mut game = RunningGame::new(
        &uuid::Uuid::new_v4().to_string(), std::process::id(), &fixture.instance.version_id,
        Some(fixture.instance.id.clone()), &fixture.game, fixture.root(),
    );
    game.started_at = (chrono::Utc::now() - chrono::Duration::minutes(45)).to_rfc3339();
    let path = record_path(&fixture.state.data_dir, &game.game_id).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // The current process cannot have this creation time.
    let record = serde_json::json!({
        "game": game, "created": 1, "library_root": game.library_root, "name": fixture.instance.name,
    });
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    (fixture, game, path)
}

#[cfg(windows)]
#[test]
fn follow_slow_first_checkpoint_does_not_credit_a_second_games_exit_delay() {
    let (fixture, game, _) = ended_session();
    let state = &fixture.state;
    let mut second = game.clone();
    second.game_id = uuid::Uuid::new_v4().to_string();
    state.games.track(game, None, 0, |_| {});
    state.games.track(second, None, 0, |_| {});
    let start = Instant::now() - std::time::Duration::from_secs(10);
    for game in state.games.games.lock().unwrap().values_mut() {
        game.clock = start;
    }
    let mut saved = Vec::new();
    let ids: Vec<_> = state.games.games.lock().unwrap().keys().cloned().collect();
    std::thread::scope(|scope| {
        checkpoint_games_with(state, |_, game, seconds| {
            saved.push(seconds);
            if saved.len() == 1 {
                let other = ids.iter().find(|id| **id != game.game_id).unwrap();
                let (send, captured) = std::sync::mpsc::channel();
                scope.spawn(move || {
                    let exit = Instant::now();
                    send.send(()).unwrap();
                    state.games.mark_exited(other, exit);
                });
                captured.recv().unwrap();
                // Keep the first write pending while the other game exits.
                std::thread::sleep(std::time::Duration::from_millis(1100));
            }
            Ok(())
        });
    });
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0], saved[1]);
}

#[cfg(windows)]
#[test]
fn h1_output_drain_time_is_not_credited_or_checkpointed() {
    let (fixture, game, path) = ended_session();
    let state = &fixture.state;
    let id = game.game_id.clone();
    state.games.track(game, None, 0, |_| {});
    let exit = state.games.games.lock().unwrap()[&id].clock + std::time::Duration::from_secs(12);
    state.games.mark_exited(&id, exit);
    checkpoint_games(state);
    let checkpoint = read_game_record(&path).unwrap().unwrap().checkpoint;
    unregister(state, &id, |_| {}).unwrap();
    assert_eq!(checkpoint, Some(12));
    assert_eq!(state.snapshot().unwrap().instances[0].total_play_time, 12);
}

#[cfg(windows)]
#[test]
fn an_ended_game_credits_only_its_last_checkpoint() {
    use std::fs;
    let (fixture, _, path) = ended_session();
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["checkpoint"] = 1200.into();
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    recover_records(&fixture.state, |_| {}, |_, _, _| panic!("dead game restored"));
    let instance = &fixture.state.snapshot().unwrap().instances[0];
    assert_eq!(instance.total_play_time, 1200);
    assert_eq!(instance.play_days.values().sum::<u64>(), 1200);
    assert!(!path.exists());
}

#[cfg(windows)]
#[test]
fn aurora_retries_a_late_final_checkpoint_before_approving_exit() {
    use std::{fs, os::windows::fs::OpenOptionsExt, time::Duration};
    let (fixture, game, path) = ended_session();
    let state = Arc::new(fixture.state);
    let id = game.game_id.clone();
    state.games.track(game, None, 0, |_| {});
    let clock = Instant::now() - Duration::from_secs(10);
    state.games.games.lock().unwrap().get_mut(&id).unwrap().clock = clock;
    let closing = state.clone();
    let record = path.clone();
    let exit = tauri::async_runtime::block_on(crate::exit_saves::prepare(&state, move |step| {
        if step != "game-output" { return; }
        let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&record).unwrap();
        // Advance the game clock past the initial checkpoint without sleeping.
        closing.games.games.lock().unwrap().get_mut(&id).unwrap().clock = clock - Duration::from_secs(1);
        closing.games.mark_exited(&id, clock + Duration::from_secs(10));
        assert!(unregister(&closing, &id, |_| {}).is_err());
        assert_eq!(closing.games.final_checkpoints.lock().unwrap()[&id].1, 11);
        drop(lock);
    }));
    assert!(exit.is_some());
    assert_eq!(read_game_record(&path).unwrap().unwrap().checkpoint, Some(11));
}

#[cfg(windows)]
#[test]
fn aurora_close_retries_the_final_checkpoint_after_unregister() {
    use std::{fs, os::windows::fs::OpenOptionsExt, time::Duration};
    let (fixture, game, path) = ended_session();
    let state = &fixture.state;
    let id = game.game_id.clone();
    state.games.track(game, None, 0, |_| {});
    let exit = state.games.games.lock().unwrap()[&id].clock + Duration::from_secs(42);
    state.games.mark_exited(&id, exit);
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    state.set_closing(true);
    assert!(unregister(state, &id, |_| {}).is_err());
    assert!(!checkpoint_games(state));
    drop(lock);
    // A delayed startup scan must not collect the older record after a cancelled close.
    state.set_closing(false);
    recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
    assert!(path.exists());
    state.set_closing(true);
    assert!(checkpoint_games(state));
    assert_eq!(read_game_record(&path).unwrap().unwrap().checkpoint, Some(42));
    state.set_closing(false);
    recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
    assert_eq!(state.snapshot().unwrap().instances[0].total_play_time, 42);
}

#[cfg(windows)]
#[test]
fn aurora_review_checkpoint_failure_prevents_closing_and_preserves_the_record() {
    use std::{fs, os::windows::fs::OpenOptionsExt, time::Duration};
    let (fixture, game, path) = ended_session();
    let state = &fixture.state;
    let id = game.game_id.clone();
    state.games.track(game, None, 0, |_| {});
    checkpoint_games(state);
    let previous = fs::read(&path).unwrap();
    let checkpoint = decode_game(&path, &previous).unwrap().checkpoint.unwrap();
    assert!((2700..2730).contains(&checkpoint));
    state.games.games.lock().unwrap().get_mut(&id).unwrap().clock -= Duration::from_secs(20);
    let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    let saved = checkpoint_games(state);
    drop(lock);
    assert!(!saved);
    assert_eq!(fs::read(&path).unwrap(), previous);
    assert!(checkpoint_games(state));
    let saved = read_game_record(&path).unwrap().unwrap();
    assert!(saved.checkpoint.unwrap() >= checkpoint + 20);
    assert_eq!(saved.name, fixture.instance.name);
    assert_eq!(state.snapshot().unwrap().instances[0].total_play_time, 0);
    assert_eq!(crate::parts::file_count(path.parent().unwrap()), 1);
}

#[cfg(windows)]
#[test]
fn replaying_a_delayed_session_preserves_later_play_days() {
    let (fixture, mut game, _) = ended_session();
    let today = chrono::Local::now().date_naive();
    let yesterday = today.pred_opt().unwrap();
    game.started_at = yesterday.and_hms_opt(12, 0, 0).unwrap().and_local_timezone(chrono::Local)
        .single().unwrap().to_rfc3339();
    fixture.state.update(|data| {
        data.instances[0].play_days.insert(today.to_string(), 180);
        data.instances[0].total_play_time = 180;
        Ok(())
    }).unwrap();
    credit_playtime(&fixture.state, &game, 300).unwrap();
    let instance = &fixture.state.snapshot().unwrap().instances[0];
    assert_eq!(instance.total_play_time, 480);
    assert_eq!(instance.play_days.get(&yesterday.to_string()), Some(&300));
    assert_eq!(instance.play_days.get(&today.to_string()), Some(&180));
}

#[cfg(windows)]
#[test]
fn recovery_during_exit_publication_does_not_credit_a_session_twice() {
    let (fixture, game, path) = ended_session();
    let state = &fixture.state;
    let id = game.game_id.clone();
    let resumed = state.games.track(game.clone(), None, 0, |_| {});
    credit_playtime(state, &game, resumed).unwrap();
    state.games.games.lock().unwrap().get_mut(&id).unwrap().clock -= std::time::Duration::from_secs(10);

    assert!(unregister(state, &id, |snapshot| {
        assert!(snapshot.is_empty());
        // A different, previously unreadable record caused a retry while
        // the watcher was publishing the exit, before its final credit.
        recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
    }).unwrap());
    let saved = state.snapshot().unwrap();
    let seconds = saved.instances[0].total_play_time;
    assert!((resumed + 10..resumed + 30).contains(&seconds), "credited {seconds} seconds");
    assert_eq!(saved.instances[0].play_days.values().sum::<u64>(), seconds);
    assert!(!path.exists());
}

#[cfg(windows)]
#[test]
fn a_failed_playtime_save_keeps_the_final_session_for_one_retry() {
    use std::fs;
    let (fixture, game, path) = ended_session();
    let state = &fixture.state;
    let id = game.game_id.clone();
    state.games.track(game, None, 0, |_| {});
    let profile = state.data_dir.join("state.json");
    fs::write(&profile, b"{}").unwrap();
    assert_eq!(unregister(state, &id, |_| {}).unwrap_err(), crate::errors::STORAGE_STATE_CHANGED);
    assert!(state.games.list().is_empty());
    assert_eq!(state.snapshot().unwrap().instances[0].total_play_time, 0);
    assert!(path.exists(), "failed save discarded the game record");
    let pending = fs::read(&path).unwrap();
    recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
    assert!(path.exists());
    fs::remove_file(&profile).unwrap();
    recover_records(state, |_| {}, |_, _, _| panic!("dead game restored"));
    assert!(!path.exists());
    let saved: crate::models::Persisted = serde_json::from_slice(&fs::read(&profile).unwrap()).unwrap();
    let credited = saved.instances[0].total_play_time;
    assert!((2700..2730).contains(&credited));

    // The launcher may have exited after the state write but before cleanup.
    fs::write(&path, pending).unwrap();
    let data = state.data_dir.clone();
    drop(fixture.state);
    let state = LauncherState::test_fixture(data, saved, crate::storage::test_client());
    recover_records(&state, |_| {}, |_, _, _| panic!("dead game restored"));
    let instance = &state.snapshot().unwrap().instances[0];
    assert_eq!(instance.total_play_time, credited);
    assert_eq!(instance.play_days.values().sum::<u64>(), credited);
    assert!(!path.exists());
}

#[cfg(windows)]
#[test]
fn follow_game_record_failure_stops_child_without_publishing_tagged_logs() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let holder = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let data = holder.path();
        let state = LauncherState::test_fixture(data.to_owned(), Default::default(), crate::storage::test_client());
        std::fs::write(data.join("running-games"), b"conflict").unwrap();
        for _ in 0..2 {
            let patch = PatchedLwjgl { version: "3.3.3".into(), sha256: PATCH_HASH.into() };
            let child = spawn_stop_fixture(data);
            let pid = child.id().unwrap();
            let created = crate::process_output::scratch_owner::child_creation_time(&child).unwrap();
            let id = uuid::Uuid::new_v4().to_string();
            let error = record_game(None, &state, &state.admit_file_write().unwrap(), &id, child, pid, "pack", None, data, data, Some(patch),
                LaunchFiles::default(), chrono::Utc::now()).await.err().unwrap();
            assert_eq!(crate::errors::expected(error).code, "launch.gameRecordFailed");
            assert!(crate::game_process::GameProcess::recover(pid, created).unwrap().is_none());
            assert_eq!(std::fs::read(data.join("running-games")).unwrap(), b"conflict");
        }
        let launcher = std::fs::read_to_string(data.join("logs/launcher-current.log")).unwrap_or_default();
        assert!(!launcher.contains(PATCH_HASH));
    });
}

#[cfg(windows)]
#[test]
fn dead_reused_and_damaged_game_records_are_removed_without_stopping_a_live_process() {
    use std::fs;
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let holder = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let data = holder.path();
        let state = LauncherState::test_fixture(data.to_owned(), Default::default(), crate::storage::test_client());
        let mut child = spawn_stop_fixture(data);
        let pid = child.id().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let game = RunningGame::new(&id, pid, "pack", None, data, data);
        save_game(data, &game, &child, "Pack").unwrap();
        let path = record_path(data, &id).unwrap();
        // A scanner may share delete but temporarily deny reads.
        use std::os::windows::fs::OpenOptionsExt;
        let locked = fs::OpenOptions::new().read(true).share_mode(4).open(&path).unwrap();
        recover_records(&state, |_| {}, |_, _, _| panic!("unverified record restored"));
        drop(locked);
        let mut wrong: GameRecord = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        wrong.created += 1;
        fs::write(&path, serde_json::to_vec(&wrong).unwrap()).unwrap();
        let invalid = record_path(data, &uuid::Uuid::new_v4().to_string()).unwrap();
        fs::write(&invalid, b"{").unwrap();
        recover_records(&state, |_| {}, |_, _, _| panic!("invalid record restored"));
        assert!(!path.exists() && !invalid.exists());
        assert!(child.try_wait().unwrap().is_none());
        save_game(data, &game, &child, "Pack").unwrap();
        fs::write(data.join("exit"), b"exit").unwrap();
        assert!(child.wait().await.unwrap().success());
        recover_records(&state, |_| {}, |_, _, _| panic!("dead game restored"));
        assert!(!path.exists());
    });
}

#[cfg(windows)]
#[test]
fn an_unreadable_game_record_keeps_the_running_game_guard_until_a_retry_settles_it() {
    use std::{fs, os::windows::fs::OpenOptionsExt};
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let holder = crate::staging::StagingDirectory::create(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target/process-tests")
                .join(uuid::Uuid::new_v4().to_string()),
        ).unwrap();
        let data = holder.path();
        let directory = data.join("versions/pack");
        fs::create_dir_all(&directory).unwrap();
        let state = LauncherState::test_fixture(data.to_owned(), Default::default(), crate::storage::test_client());
        let mut child = spawn_stop_fixture(data);
        let pid = child.id().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let game = RunningGame::new(&id, pid, "pack", Some("instance".into()), &directory, data);
        save_game(data, &game, &child, "Pack").unwrap();
        let path = record_path(data, &id).unwrap();
        // A scanner holds the record longer than the read retries last.
        let locked = fs::OpenOptions::new().read(true).share_mode(4).open(&path).unwrap();
        assert!(!recover_records(&state, |_| {}, |_, _, _| panic!("unverified record restored")));
        let pending = crate::errors::GAME_RECOVERY_PENDING;
        assert_eq!(state.games.require_root_stopped(data).unwrap_err(), pending);
        assert_eq!(state.games.require_instance_stopped("other").unwrap_err(), pending);
        for launching in [true, false] {
            assert_eq!(state.games.require_directory_stopped(&data.join("elsewhere"), None, launching).unwrap_err(), pending);
        }
        assert_eq!(state.games.snapshot().err().as_deref(), Some(pending));
        drop(locked);

        let mut watched = Vec::new();
        assert!(recover_records(&state, |_| {}, |game_id, _, actor| {
            watched.push((game_id, tokio::spawn(actor.wait())));
        }));
        assert_eq!(watched.len(), 1);
        assert!(state.games.require_root_stopped(data).is_err());
        assert!(state.games.require_instance_stopped("instance").is_err());
        assert!(state.games.require_instance_stopped("other").is_ok());
        // A later pass leaves a game it already restored alone.
        assert!(recover_records(&state, |_| {}, |_, _, _| panic!("game restored twice")));
        assert_eq!(state.games.list().len(), 1);
        fs::write(data.join("exit"), b"exit").unwrap();
        let (_, wait) = watched.pop().unwrap();
        wait.await.unwrap();
        assert!(child.wait().await.unwrap().success());
        assert!(unregister(&state, &id, |_| {}).unwrap());
        assert!(state.games.require_root_stopped(data).is_ok());
    });
}

#[test]
fn m09_stop_does_not_force_a_headless_owned_child_without_explicit_consent() {
    use std::{fs, time::Duration};
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/process-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        let child = spawn_stop_fixture(&directory);
        tokio::time::timeout(Duration::from_secs(2), async {
            while !directory.join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid = child.id().unwrap();
        let (actor, handle) = crate::game_process::GameProcess::new(child);
        let mut wait = tokio::spawn(actor.wait());
        let registry = GameRegistry::default();
        // Stale and live identities deliberately share a displayed PID in
        // this in-memory fixture. Only the exact owned identity can resolve.
        registry.games.lock().unwrap().insert(
            "owned".into(),
            TrackedGame {
                #[cfg(windows)]
                checkpoint: Default::default(),
                info: RunningGame {
                    game_id: "owned".into(),
                    pid,
                    version_id: "owned-fixture".into(),
                    instance_id: None,
                    game_directory: directory.to_string_lossy().into_owned(),
                    started_at: chrono::Utc::now().to_rfc3339(),
                    patched_lwjgl: None,
                    library_root: String::new(),
                },
                clock: Instant::now(),
                exited_at: None,
                owner: Some(Arc::new(handle)),
            },
        );
        assert!(registry.stop_handle("stale").is_err());
        let owner = registry.stop_handle("owned").unwrap();
        assert_eq!(
            confirm_and_force(&owner, || async {
                panic!("no prompt before graceful stop")
            })
            .await
            .unwrap(),
            StopStatus::ForceRequired
        );
        assert_eq!(
            owner.request(true).await.unwrap(),
            StopStatus::ForceRequired
        );
        assert_eq!(
            owner.request(false).await.unwrap(),
            StopStatus::ForceRequired
        );
        assert_eq!(
            confirm_and_force(&owner, || async { false }).await.unwrap(),
            StopStatus::Declined
        );
        assert!(tokio::time::timeout(Duration::from_millis(80), &mut wait)
            .await
            .is_err());
        assert!(!directory.join("saved").exists());
        fs::write(directory.join("exit"), b"exit").unwrap();
        assert!(wait.await.unwrap().success());
        assert_eq!(fs::read(directory.join("saved")).unwrap(), b"normal exit");
        assert_eq!(
            confirm_and_force(&owner, || async { true }).await.unwrap(),
            StopStatus::Stopped
        );
        fs::remove_dir_all(directory).unwrap();
    });
}

#[test]
fn m09_confirmed_force_reaps_only_its_own_child() {
    use std::{fs, time::Duration};
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let first = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/process-tests")
            .join(uuid::Uuid::new_v4().to_string());
        let other = first.join("other");
        fs::create_dir_all(&other).unwrap();
        let (actor, owner) = crate::game_process::GameProcess::new(spawn_stop_fixture(&first));
        let mut unrelated = spawn_stop_fixture(&other);
        let wait = tokio::spawn(actor.wait());
        tokio::time::timeout(Duration::from_secs(2), async {
            while !first.join("ready").exists() || !other.join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            owner.request(false).await.unwrap(),
            StopStatus::ForceRequired
        );
        assert_eq!(
            confirm_and_force(&owner, || async { true }).await.unwrap(),
            StopStatus::Stopped
        );
        assert!(!wait.await.unwrap().success());
        assert!(unrelated.try_wait().unwrap().is_none());
        fs::write(other.join("exit"), b"exit").unwrap();
        assert!(unrelated.wait().await.unwrap().success());
        assert!(!first.join("saved").exists());
        assert!(other.join("saved").exists());
        fs::remove_dir_all(first).unwrap();
    });
}

fn spawn_stop_fixture(directory: &Path) -> tokio::process::Child {
    use std::process::Stdio;
    tokio::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("processes::tests::game_stop_child_fixture")
        .env(STOP_FIXTURE_DIR, directory)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

#[test]
fn diagnostic_ipc_publishes_a_stable_kind_and_preserves_the_log_excerpt() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/diagnostic-tests").join(uuid::Uuid::new_v4().to_string());
    let data = root.join("data");
    let game = root.join("game");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(game.join("logs")).unwrap();
    let sample = "Synthetic Java fixture: java.lang.OutOfMemoryError";
    std::fs::write(game.join("logs/latest.log"), sample).unwrap();
    let state = LauncherState::test_fixture(
        data, crate::models::Persisted::default(), crate::storage::test_client(),
    );
    state.update(|profile| {
        profile.config.game_directory = game.display().to_string();
        profile.config.version_isolation = false;
        Ok(())
    }).unwrap();
    let diagnosis = reviewed_diagnosis(&state, "1.21.1", None).unwrap();
    let payload = serde_json::to_value(diagnosis).unwrap();
    assert_eq!(payload["reviewHash"].as_str().unwrap().len(), 64);
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(payload["kind"], "memory");
    assert_eq!(payload["excerpt"], sample);
    assert!(payload.get("title").is_none(), "native diagnostics should not send locale-specific titles");
}

#[test]
fn c3_report_language_follows_the_interface_rule() {
    let never = || -> String { panic!("only the system preference reads the OS locale") };
    assert!(report_is_zh("zh-CN", never));
    assert!(!report_is_zh("en-US", never));
    assert!(!report_is_zh("fr-FR", never), "unknown values fall back to English like the UI");
    assert!(report_is_zh("system", || "zh-CN".into()));
    assert!(!report_is_zh("system", || "en-US".into()));
}

#[test]
fn c3_exported_report_uses_the_interface_language_and_redacts_the_log() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/diagnostic-tests").join(uuid::Uuid::new_v4().to_string());
    let data = root.join("data");
    let game = root.join("game");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(game.join("logs")).unwrap();
    let secret = "fixture-export-token";
    std::fs::write(game.join("logs/latest.log"),
        format!("access_token={secret}\nSynthetic Java fixture: java.lang.OutOfMemoryError")).unwrap();
    let state = LauncherState::test_fixture(
        data, crate::models::Persisted::default(), crate::storage::test_client(),
    );
    let report = |language: &str| {
        state.update(|profile| {
            profile.config.game_directory = game.display().to_string();
            profile.config.version_isolation = false;
            profile.config.language = language.into();
            Ok(())
        }).unwrap();
        let review = reviewed_diagnosis(&state, "1.21.1", None).unwrap();
        diagnostic_export_text(&state, "1.21.1", None, &review.review_hash, "2026-11-20T00:00:00Z").unwrap()
    };
    let zh = report("zh-CN");
    let en = report("en-US");
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
    assert!(zh.contains("诊断报告") && !zh.contains("Diagnostic report"), "{zh}");
    assert!(en.contains("Diagnostic report") && !en.contains("诊断报告"), "{en}");
    assert!(!zh.contains(secret) && !en.contains(secret), "the exported excerpt must be redacted");
}

#[test]
fn c7_userinfo_with_sub_delimiters_is_fully_redacted() {
    for (user, pass) in [("fixture,user", "fixture-pass"), ("fixture-user", "pa;ss"), ("o'user", "p,a;s's")] {
        let clean = redact(&format!("proxy at http://{user}:{pass}@proxy.example.invalid:8080/x done"));
        assert!(!clean.contains(user) && !clean.contains(pass), "{clean}");
        assert!(clean.contains("proxy.example.invalid:8080/x"), "{clean}");
    }
}

#[test]
fn diagnostics_redact_proxy_authorization_and_url_userinfo() {
    let encoded = "fixture-basic-auth-bytes";
    let userinfo = "fixture-proxy-user:fixture-proxy-pass";
    let clean = redact(&format!("Proxy-Authorization: Basic {encoded}\r\nhttps://{userinfo}@proxy.example.invalid/path"));
    assert!(!clean.contains(encoded));
    assert!(!clean.contains(userinfo));
    assert!(clean.contains("proxy.example.invalid"));
}

#[test]
fn diagnostics_mask_quoted_secrets_through_the_closing_quote() {
    for (line, expected) in [
        (r#"-Dhttp.proxyPassword="one, two; \"three\" four" next"#, r#"-Dhttp.proxyPassword="[已隐藏]" next"#),
        (r#"{"password": "one two, three", "status": "ok"}"#, r#"{"password": "[已隐藏]", "status": "ok"}"#),
        (r#"client_secret='one\'s two; three' next"#, r#"client_secret='[已隐藏]' next"#),
        (r#"refresh_token, "one two, three" next"#, r#"refresh_token, "[已隐藏]" next"#),
        (r#"--accessToken "one two, three" next"#, r#"--accessToken "<redacted>" next"#),
        (r#"--session 'one two, three' next"#, r#"--session '<redacted>' next"#),
        (r#"Bearer "one two, three" next"#, r#"Bearer [已隐藏] next"#),
    ] {
        assert!(redact(line) == expected);
    }
}

#[test]
fn diagnostics_keep_masking_unquoted_passwords_with_brackets_on_repeated_reads() {
    let masked = redact("password=one]two next");
    assert!(masked == "password=[已隐藏] next");
    assert!(redact(&masked) == masked);
}

#[test]
fn diagnostics_mask_userinfo_for_every_proxy_scheme() {
    for scheme in ["http", "https", "socks4", "socks4a", "socks5", "SOCKS5H"] {
        let line = format!("{scheme}://Aurora:fixture,pass@proxy.invalid:1080/path");
        assert!(redact(&line) == format!("{scheme}://[已隐藏]@proxy.invalid:1080/path"), "{scheme}");
    }
}

#[test]
fn diagnostics_redact_client_id_arguments_and_assignments() {
    const ID: &str = "11111111-1111-1111-1111-111111111111";
    for input in [
        format!("--clientId, {ID}"),
        format!("--clientId {ID}"),
        format!("--clientId={ID}"),
        format!("clientid={ID}"),
        format!("--CLIENTID, '{ID}']"),
        format!(r#"{{"clientId": "{ID}"}}"#),
        format!("client_id={ID}"),
        format!(r#"{{"client_id":"{ID}"}}"#),
    ] {
        let masked = redact(&input);
        assert!(!masked.contains(ID));
        assert!(masked.contains("[已隐藏]"));
    }
}

#[test]
fn aurora_diagnosis_keeps_the_report_header_and_drops_partial_records() {
    let head = "Description: Aurora\nCaused by: example.Failure\n";
    let text = format!("{head}{}\nEND", "unfinished".repeat(32_000));
    let fixture = GameLogFixture::new(None);
    let dir = fixture.game.join("crash-reports");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("crash.txt"), text).unwrap();
    let report = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    assert!(report.excerpt_truncated);
    assert_eq!(report.excerpt, format!("{head}[...]\nEND"));
    fixture.cleanup();
}

#[test]
fn aurora_diagnosis_distinguishes_failure_from_inventory() {
    let inventory = "\n-- System Details --\nBackend API: OpenGL 4.6\n";
    let failure = "Description: Failed to initialize Aurora";
    assert_eq!(classify(&format!("{failure}{inventory}")), DiagnosisKind::Unknown);
    assert_eq!(classify(&format!("{failure}\nnet.fabricmc.loader.api.EntrypointException: Aurora\nCaused by: java.lang.ClassNotFoundException: example.Integration{inventory}")), DiagnosisKind::Mods);
    assert_eq!(classify("Failed to load texture\nOpenGL 4.6"), DiagnosisKind::Unknown);
    assert_eq!(classify("Failed to create OpenGL context"), DiagnosisKind::Graphics);
    assert_eq!(classify("GLFW error 65542: OpenGL unavailable"), DiagnosisKind::Graphics);
}

#[test]
fn diagnostics_identify_jvm_and_mod_failures_and_redact_credentials() {
    assert_eq!(
        classify("java.lang.OutOfMemoryError: Java heap space"),
        DiagnosisKind::Memory
    );
    assert_eq!(
        classify("UnsupportedClassVersionError"),
        DiagnosisKind::Java
    );
    assert_eq!(classify("ModResolutionException"), DiagnosisKind::Mods);
    assert_eq!(classify("GLFW error"), DiagnosisKind::Graphics);
    assert_eq!(classify("AccessDeniedException"), DiagnosisKind::Directory);
    // The code asked for an impossible array. More memory would not help.
    assert_eq!(classify("java.lang.OutOfMemoryError: Requested array size exceeds VM limit"), DiagnosisKind::Unknown);
    assert_eq!(classify("[12:00:00] [Render thread/INFO]: [CHAT] OutOfMemoryError: Java heap space\n"), DiagnosisKind::Unknown);
    assert_eq!(classify("Unclassified fixture"), DiagnosisKind::Unknown);
    assert_eq!(classify(""), DiagnosisKind::Empty);
    let value = redact("access_token=secret123 Authorization: Bearer123 password=private");
    assert!(
        !value.contains("secret123")
            && !value.contains("Bearer123")
            && !value.contains("private")
    );
}

const VANILLA_SESSION_TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJmaXh0dXJlLXVzZXIiLCJ4dWlkIjoiMDEyMyJ9.Zml4dHVyZS1zaWduYXR1cmU";
const VANILLA_SESSION_UUID: &str = "0123456789abcdef0123456789abcdef";

#[test]
fn redact_masks_vanilla_session_id_log_lines() {
    let line = format!(
        "[12:00:00] [Client thread/INFO]: (Session ID is token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID})"
    );
    let clean = redact(&line);
    assert!(!clean.contains(VANILLA_SESSION_TOKEN), "{clean}");
    assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9"), "{clean}");
    assert!(clean.contains("(Session ID is <redacted>)"), "{clean}");
    assert!(clean.contains("[12:00:00] [Client thread/INFO]:"), "{clean}");
}

#[test]
fn redact_masks_token_session_strings_and_standalone_jwts() {
    let session = redact(&format!(
        "joined token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID}"
    ));
    assert_eq!(session, "joined token:<redacted>");
    let jwt = redact(&format!("payload {VANILLA_SESSION_TOKEN} received"));
    assert_eq!(jwt, "payload <redacted> received");
}

#[test]
fn redact_masks_a_jwt_whose_header_was_cut_off() {
    let (_, payload_and_signature) = VANILLA_SESSION_TOKEN.split_once('.').unwrap();
    let fragment = format!("ImFsZyI6IkhTMjU2In0.{payload_and_signature}:{VANILLA_SESSION_UUID})");
    assert_eq!(
        redact(&fragment),
        format!("ImFsZyI6IkhTMjU2In0.<redacted>:{VANILLA_SESSION_UUID})"),
    );
}

#[test]
fn redact_masks_access_token_and_session_launch_arguments() {
    // An authlib-injector token can be a bare hex string, which only the
    // argument rule recognizes.
    let token = uuid::Uuid::new_v4().simple().to_string();
    for (input, expected) in [
        (format!("--accessToken, {token}"), "--accessToken, <redacted>"),
        (format!("--accessToken {token}"), "--accessToken <redacted>"),
        (format!("--accessToken={token}"), "--accessToken=<redacted>"),
        (format!("--session {token}"), "--session <redacted>"),
        (format!("--session, {token}"), "--session, <redacted>"),
        (format!("--session={token}"), "--session=<redacted>"),
        (
            format!("[--username, Steve, --accessToken, {token}, --version, 1.8.9]"),
            "[--username, Steve, --accessToken, <redacted>, --version, 1.8.9]",
        ),
    ] {
        assert_eq!(redact(&input), expected, "{input}");
    }
}

#[test]
fn redact_fully_masks_values_that_contain_or_start_with_an_angle_bracket() {
    for (input, expected) in [
        (
            "jdbc:mysql://db/mc?user=mc&password=ab<cdefgh",
            "jdbc:mysql://db/mc?user=mc&password=[已隐藏]",
        ),
        ("password=<hunter2>", "password=[已隐藏]"),
        ("x-api-key: <k3y>", "x-api-key: [已隐藏]"),
        (r#"client_secret="x<yz123""#, r#"client_secret="[已隐藏]""#),
        ("-Dhttp.proxyPassword=p<ss", "-Dhttp.proxyPassword=[已隐藏]"),
    ] {
        assert_eq!(redact(input), expected, "{input}");
    }
    // Only the exact marker left by the earlier rules is kept as it is.
    assert_eq!(redact("access_token=<redacted>"), "access_token=<redacted>");
    assert_eq!(redact("access_token=<redacted>tail"), "access_token=[已隐藏]");
}

#[test]
fn redact_masks_comma_separated_token_assignments() {
    for input in [
        "access_token, fixture-access-value",
        "refresh_token, fixture-refresh-value",
    ] {
        let clean = redact(input);
        assert!(!clean.contains("fixture-"), "{clean}");
        assert!(clean.contains("[已隐藏]"), "{clean}");
    }
    assert_eq!(redact("authorization, of course"), "authorization, of course");
}

#[test]
fn registered_launch_credentials_are_masked_without_a_key() {
    let token = format!("fixture-registered-token-{}", uuid::Uuid::new_v4().simple());
    let session = format!("token:{token}:{VANILLA_SESSION_UUID}");
    register_launch_credentials(&token, VANILLA_SESSION_UUID);
    assert_eq!(redact(&format!("random text {token} more")), "random text <redacted> more");
    assert_eq!(redact(&format!("random text {session} more")), "random text <redacted> more");

    let unregistered = format!("fixture-unregistered-token-{}", uuid::Uuid::new_v4());
    assert_eq!(
        redact(&format!("random text {unregistered} more")),
        format!("random text {unregistered} more"),
    );
}

#[test]
fn secret_registry_ignores_short_values_and_offline_launches() {
    let mut registry = SecretRegistry::default();
    registry.insert("short-secret");
    registry.insert("0");
    registry.insert_launch_credentials("0", VANILLA_SESSION_UUID);
    assert!(registry.values.is_empty(), "{:?}", registry.values);
    // A game token is a credential whatever its length.
    let mut launched = SecretRegistry::default();
    launched.insert_launch_credentials("fx-9c21", VANILLA_SESSION_UUID);
    assert_eq!(launched.mask("the token fx-9c21 was refused"), "the token <redacted> was refused");
    assert_eq!(
        registry.mask("random text short-secret and 0 more"),
        "random text short-secret and 0 more",
    );
}

#[test]
fn secret_registry_is_bounded_and_drops_the_oldest_value_first() {
    let mut registry = SecretRegistry::default();
    let fill: Vec<String> = (0..REGISTERED_SECRET_LIMIT)
        .map(|index| format!("fixture-bounded-secret-{index:04}"))
        .collect();
    for value in &fill {
        registry.insert(value);
    }
    assert_eq!(registry.values, fill);

    // A launch registers its token and then the session string; both must
    // survive in a full registry.
    let token = "fixture-bounded-launch-token";
    let session = format!("token:{token}:{VANILLA_SESSION_UUID}");
    registry.insert_launch_credentials(token, VANILLA_SESSION_UUID);
    assert_eq!(registry.values.len(), REGISTERED_SECRET_LIMIT, "the registry must stay bounded");
    assert_eq!(
        registry.values[REGISTERED_SECRET_LIMIT - 2..].to_vec(),
        vec![token.to_owned(), session.clone()],
    );
    assert_eq!(registry.values[0], fill[2], "the two oldest values are dropped");
    assert_eq!(registry.mask(&format!("{token} {session}")), "<redacted> <redacted>");
    assert_eq!(registry.mask(&fill[1]), fill[1]);

    // A value registered again becomes the newest and outlives older ones.
    registry.insert(&fill[2]);
    registry.insert("fixture-bounded-secret-next");
    assert!(registry.values.contains(&fill[2]), "{:?}", registry.values);
    assert!(!registry.values.contains(&fill[3]), "{:?}", registry.values);
}

#[test]
fn launch_registers_its_credentials_before_passing_them_to_the_game() {
    let source = crate::storage::executable_source(include_str!("../game_launch.rs"));
    let (_, launch) = source.split_once("async fn launch_prepared(").unwrap();
    let (launch, _) = launch.split_once("\n}").unwrap();
    let registered = launch
        .find("crate::redaction::register_launch_credentials(access_token, player_uuid);")
        .expect("launch registers the token it passes to the game");
    assert!(registered < launch.find("(\"auth_access_token\", access_token)").unwrap());
    let session = launch.find("let session = legacy_session(access_token, player_uuid);").unwrap();
    assert!(registered < session && session < launch.find("(\"auth_session\", session.as_str())").unwrap());
}

#[test]
fn tail_reading_drops_only_a_partial_first_line() {
    let fixture = GameLogFixture::new(Some(b"first line\nsecond line\nthird"));
    let path = fixture.game.join("logs/latest.log");
    let read = |max_bytes: usize| {
        let mut file = std::fs::File::open(&path).unwrap();
        let size = file.metadata().unwrap().len();
        read_tail_lines(&mut file, size, max_bytes as u64).unwrap()
    };
    assert_eq!(read(1024), "first line\nsecond line\nthird");
    assert_eq!(
        read("second line\nthird".len()),
        "second line\nthird",
        "a window that starts at a line keeps that line",
    );
    assert_eq!(read("cond line\nthird".len()), "third");
    assert_eq!(read("hird".len()), "");
    fixture.cleanup();
}

#[test]
fn diagnostic_excerpt_starts_at_a_line_so_a_cut_session_line_leaks_nothing() {
    let (_, payload_and_signature) = VANILLA_SESSION_TOKEN.split_once('.').unwrap();
    let (payload, signature) = payload_and_signature.split_once('.').unwrap();
    // An authlib-injector token is a bare hex string and is not in the
    // registry after a launcher restart.
    let hex_token = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let prefix = "[12:00:00] [Client thread/INFO]: (Session ID is ";
    let filler = "[12:00:01] [Client thread/INFO]: filler line for the diagnostic window\n";
    for (token, window_start, secrets) in [
        // The window starts inside "token:".
        (hex_token.as_str(), prefix.len() + "tok".len(), vec![hex_token.as_str()]),
        // The window starts inside the JWT header.
        (
            VANILLA_SESSION_TOKEN,
            prefix.len() + "token:eyJhb".len(),
            vec![VANILLA_SESSION_TOKEN, payload, signature],
        ),
    ] {
        let total = window_start + DIAGNOSTIC_TAIL_BYTES as usize;
        let mut content = format!("{prefix}token:{token}:{VANILLA_SESSION_UUID})\n");
        while content.len() + filler.len() < total {
            content.push_str(filler);
        }
        content.push_str(&"x".repeat(total - content.len() - 1));
        content.push('\n');
        assert_eq!(content.len(), total);

        let fixture = GameLogFixture::new(Some(content.as_bytes()));
        let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
        fixture.cleanup();
        let head: String = diagnosis.excerpt.chars().take(120).collect();
        for secret in secrets {
            assert!(!diagnosis.excerpt.contains(secret), "{head}");
        }
        assert!(diagnosis.excerpt.starts_with(filler), "{head}");
    }
}

#[test]
fn game_log_and_diagnostics_redact_vanilla_session_lines() {
    let line = format!(
        "[12:00:00] [Client thread/INFO]: (Session ID is token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID})"
    );
    let records = parse_game_log([line.as_str()]);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].message, "(Session ID is <redacted>)");

    let fixture = GameLogFixture::new(Some(format!("{line}\n").as_bytes()));
    let log = fixture.read().unwrap();
    assert_eq!(log.lines.len(), 1);
    assert!(!log.lines[0].message.contains(VANILLA_SESSION_TOKEN), "{:?}", log.lines);
    assert!(log.lines[0].message.contains("(Session ID is <redacted>)"), "{:?}", log.lines);
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), None).unwrap();
    assert!(!diagnosis.excerpt.contains(VANILLA_SESSION_TOKEN), "{}", diagnosis.excerpt);
    assert!(diagnosis.excerpt.contains("(Session ID is <redacted>)"), "{}", diagnosis.excerpt);
    fixture.cleanup();
}

#[test]
fn a_registered_service_key_is_masked_in_any_shape() {
    let key = format!("svc-{}", uuid::Uuid::new_v4().simple());
    register_secret(&key);
    assert_eq!(redact(&format!("echo {key}!")), "echo <redacted>!");
}

#[test]
fn redact_masks_provider_api_keys_and_their_echoed_fragments() {
    let echoed = "Incorrect API key provided: sk-dd7cb***********************537f. You can find your API key at https://platform.example.invalid/api-keys.";
    let clean = redact(echoed);
    assert!(!clean.contains("dd7cb") && !clean.contains("537f"), "{clean}");
    assert!(clean.contains("sk-<redacted>"), "{clean}");
    for key in ["sk-proj-AbCdEfGh12345678", "sk-ant-api03-ZyXwVu98765432", "sk-0123456789abcdef0123"] {
        assert_eq!(redact(&format!("key {key} end")), "key sk-<redacted> end", "{key}");
    }
    assert_eq!(redact("task-runner started"), "task-runner started");
    assert_eq!(redact("Desk-lamp model"), "Desk-lamp model");
}

#[test]
fn redaction_leaves_ordinary_log_lines_unchanged() {
    for line in [
        "Loading tokens from mod list",
        "UUID of player Steve is 069a79f4-44e9-4726-a5be-fca90e38aaf5",
        "Pack hash: q2V4YW1wbGUtcmVzb3VyY2UtcGFjay1oYXNo==",
        "[main/INFO]: Setting user: Steve",
        "Texture property eyJ0aW1lc3RhbXAiOjE2NzAwMDAwMDB9. Loaded.",
        "at com.example.config.KeyJsonSerializer.deserialize(KeyJsonSerializer.java:42)",
        "net.example.HockeyJerseyRenderer.renderModel(HockeyJerseyRenderer.java:7)",
    ] {
        assert_eq!(redact(line), line, "{line}");
    }
    // Keep the new token rules active while checking that they do not consume
    // the ordinary text above.
    assert_eq!(
        redact(&format!(
            "(Session ID is token:{VANILLA_SESSION_TOKEN}:{VANILLA_SESSION_UUID})"
        )),
        "(Session ID is <redacted>)",
    );
}

#[test]
fn a_play_session_within_one_day_is_ledgered_on_that_local_date() {
    let mut days = std::collections::BTreeMap::new();
    let start = chrono::Local
        .with_ymd_and_hms(2026, 6, 15, 9, 0, 0)
        .single()
        .expect("fixture local time");
    record_play_session(&mut days, start, 3600);
    assert_eq!(days.get("2026-06-15"), Some(&3600));
    assert_eq!(days.len(), 1);
}

#[test]
fn a_play_session_across_local_midnight_is_split_between_days() {
    let mut days = std::collections::BTreeMap::new();
    let start = chrono::Local
        .with_ymd_and_hms(2026, 6, 15, 23, 30, 0)
        .single()
        .expect("fixture local time");
    record_play_session(&mut days, start, 3600);
    assert_eq!(days.get("2026-06-15"), Some(&1800));
    assert_eq!(days.get("2026-06-16"), Some(&1800));
}

#[test]
fn a_long_play_session_covers_every_local_day_it_spans() {
    let mut days = std::collections::BTreeMap::new();
    let start = chrono::Local
        .with_ymd_and_hms(2026, 6, 15, 22, 0, 0)
        .single()
        .expect("fixture local time");
    record_play_session(&mut days, start, 30 * 3600);
    assert_eq!(days.get("2026-06-15"), Some(&(2 * 3600)));
    assert_eq!(days.get("2026-06-16"), Some(&(24 * 3600)));
    assert_eq!(days.get("2026-06-17"), Some(&(4 * 3600)));
}

#[test]
fn the_play_ledger_keeps_only_the_newest_56_days() {
    let mut days = std::collections::BTreeMap::new();
    let first = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    for offset in 0..60 {
        let date = first + chrono::Days::new(offset);
        days.insert(date.format("%Y-%m-%d").to_string(), 60);
    }
    let through = chrono::NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
    prune_play_days(&mut days, through);
    assert_eq!(days.len(), 56);
    assert!(!days.contains_key("2026-01-04"));
    assert!(days.contains_key("2026-01-05"));
    assert!(days.contains_key("2026-03-01"));
}

/// A zone at UTC-4 that moves to UTC-3 at local midnight on 2026-09-06, so
/// local 00:00-00:59 never happens on that date (as in America/Santiago).
#[derive(Clone, Copy, Debug)]
struct MidnightGapZone;

impl MidnightGapZone {
    fn gap_start() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 9, 6)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
    }
}

impl chrono::TimeZone for MidnightGapZone {
    type Offset = chrono::FixedOffset;

    fn from_offset(_: &chrono::FixedOffset) -> Self {
        MidnightGapZone
    }

    fn offset_from_local_date(
        &self,
        local: &chrono::NaiveDate,
    ) -> chrono::LocalResult<chrono::FixedOffset> {
        self.offset_from_local_datetime(&local.and_hms_opt(12, 0, 0).unwrap())
    }

    fn offset_from_local_datetime(
        &self,
        local: &chrono::NaiveDateTime,
    ) -> chrono::LocalResult<chrono::FixedOffset> {
        let gap_end = Self::gap_start() + chrono::Duration::hours(1);
        if *local < Self::gap_start() {
            chrono::LocalResult::Single(chrono::FixedOffset::west_opt(4 * 3600).unwrap())
        } else if *local < gap_end {
            chrono::LocalResult::None
        } else {
            chrono::LocalResult::Single(chrono::FixedOffset::west_opt(3 * 3600).unwrap())
        }
    }

    fn offset_from_utc_date(&self, utc: &chrono::NaiveDate) -> chrono::FixedOffset {
        self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
    }

    fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> chrono::FixedOffset {
        // Local midnight at UTC-4 is 04:00 UTC.
        if *utc < Self::gap_start() + chrono::Duration::hours(4) {
            chrono::FixedOffset::west_opt(4 * 3600).unwrap()
        } else {
            chrono::FixedOffset::west_opt(3 * 3600).unwrap()
        }
    }
}

#[test]
fn a_session_is_split_at_the_first_real_local_time_when_dst_skips_midnight() {
    let start = MidnightGapZone
        .with_ymd_and_hms(2026, 9, 5, 23, 30, 0)
        .single()
        .expect("fixture local time");
    let boundary = next_local_midnight(&start);
    assert_eq!(
        boundary.naive_local(),
        MidnightGapZone::gap_start() + chrono::Duration::hours(1),
        "the next day starts at 01:00, the first local time that exists"
    );
    assert_eq!(boundary.signed_duration_since(&start).num_seconds(), 1800);

    let mut days = std::collections::BTreeMap::new();
    record_play_session(&mut days, start, 3600);
    assert_eq!(days.get("2026-09-05"), Some(&1800));
    assert_eq!(days.get("2026-09-06"), Some(&1800));
}

#[test]
fn zero_second_sessions_never_create_a_ledger_entry() {
    let mut days = std::collections::BTreeMap::new();
    let start = chrono::Local
        .with_ymd_and_hms(2026, 6, 15, 9, 0, 0)
        .single()
        .expect("fixture local time");
    record_play_session(&mut days, start, 0);
    assert!(days.is_empty());
}

#[test]
fn running_instance_guard_is_scoped_to_the_selected_instance() {
    let registry = GameRegistry::default();
    registry.games.lock().unwrap().insert(
        "owned-fixture".into(),
        TrackedGame {
            #[cfg(windows)]
            checkpoint: Default::default(),
            info: RunningGame {
                game_id: "owned-fixture".into(),
                pid: 42,
                version_id: "fabric-test".into(),
                instance_id: Some("running-instance".into()),
                game_directory: "D:/fixture".into(),
                started_at: chrono::Utc::now().to_rfc3339(),
                patched_lwjgl: None,
                library_root: String::new(),
            },
            clock: Instant::now(),
            exited_at: None,
            owner: None,
        },
    );
    assert!(registry
        .require_instance_stopped("running-instance")
        .is_err());
    assert!(registry.require_instance_stopped("other-instance").is_ok());
}

#[test]
fn launch_guard_reports_duplicate_launch_but_preserves_registry_failures() {
    let registry = GameRegistry::default();
    registry.games.lock().unwrap().insert(
        "owned-fixture".into(),
        TrackedGame {
            #[cfg(windows)]
            checkpoint: Default::default(),
            info: RunningGame {
                game_id: "owned-fixture".into(),
                pid: 42,
                version_id: "same-version".into(),
                instance_id: Some("running-instance".into()),
                game_directory: "D:/fixture".into(),
                started_at: chrono::Utc::now().to_rfc3339(),
                patched_lwjgl: None,
                library_root: String::new(),
            },
            clock: Instant::now(),
            exited_at: None,
            owner: None,
        },
    );
    assert_eq!(
        registry
            .require_instance_launch_stopped("running-instance")
            .unwrap_err(),
        "此实例已在运行，请勿重复启动"
    );
    assert!(registry
        .require_instance_launch_stopped("other-instance")
        .is_ok());
    registry.games.lock().unwrap().clear();
    assert!(registry
        .require_instance_launch_stopped("running-instance")
        .is_ok());

    let poisoned = GameRegistry::default();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = poisoned.games.lock().unwrap();
        panic!("simulated registry failure");
    }));
    assert_eq!(
        poisoned
            .require_instance_launch_stopped("any-instance")
            .unwrap_err(),
        "游戏进程锁异常，为保护实例文件，已拒绝此操作"
    );
}

#[test]
fn a_failed_process_registry_cannot_accidentally_allow_file_operations() {
    let registry = GameRegistry::default();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = registry.games.lock().unwrap();
        panic!("simulated registry failure");
    }));
    assert!(registry.require_instance_stopped("any-instance").is_err());
}

#[cfg(windows)]
#[test]
fn recovered_game_retires_only_its_own_interrupted_spawn() {
    use std::fs;
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let fixture = crate::state::SameRootFixture::new();
        let state = &fixture.state;
        let id = uuid::Uuid::new_v4().to_string();
        let root = state.data_dir.join("running-games");
        let marker = spawn_reservation::reserve(&root, &id).unwrap();
        let mut child = spawn_stop_fixture(&fixture.game);
        let game = RunningGame::new(
            &id, child.id().unwrap(), "1.21.1", Some(fixture.instance.id.clone()), &fixture.game, fixture.root(),
        );
        save_game(&state.data_dir, &game, &child, "Pack").unwrap();
        // The original launcher is gone, but the recovered game still has its parent PID.
        let owner = crate::process_identity::current().unwrap();
        let stale = crate::process_identity::Identity { created: owner.created + 1, ..owner };
        fs::write(&marker, serde_json::to_vec(&stale).unwrap()).unwrap();
        let other = fixture.game.with_file_name("Other");
        fs::create_dir(&other).unwrap();
        let mut wait = None;
        assert!(recover_records(state, |_| {}, |game_id, pid, actor| {
            assert_eq!((game_id.as_str(), pid), (id.as_str(), game.pid));
            wait = Some(tokio::spawn(actor.wait()));
        }));
        assert!(!marker.exists());
        assert!(state.games.require_directory_stopped(&other, Some("other"), true).is_ok());
        assert!(state.games.require_directory_stopped(&fixture.game, None, true).is_err());
        assert!(state.games.require_instance_stopped(&fixture.instance.id).is_err());

        // A different launch without a verified record still needs the global guard.
        let starting = spawn_reservation::reserve(&root, &uuid::Uuid::new_v4().to_string()).unwrap();
        assert!(!recover_records(state, |_| {}, |_, _, _| panic!("game restored twice")));
        assert!(starting.exists());
        assert_eq!(state.games.require_directory_stopped(&other, None, true).unwrap_err(), crate::errors::GAME_RECOVERY_PENDING);
        spawn_reservation::clear(&starting);
        assert!(recover_records(state, |_| {}, |_, _, _| panic!("game restored twice")));
        fs::write(fixture.game.join("exit"), b"exit").unwrap();
        assert!(child.wait().await.unwrap().success());
        wait.unwrap().await.unwrap();
        assert!(unregister(state, &id, |_| {}).unwrap());
    });
}

#[cfg(windows)]
#[test]
fn interrupted_spawn_is_not_retired_by_a_record_with_a_reused_pid() {
    let (fixture, game, path) = ended_session();
    let state = &fixture.state;
    let marker = spawn_reservation::reserve(path.parent().unwrap(), &game.game_id).unwrap();
    assert!(!recover_records(state, |_| {}, |_, _, _| panic!("unverified game restored")));
    assert!(marker.exists());
    assert_eq!(state.games.require_instance_stopped("other").unwrap_err(), crate::errors::GAME_RECOVERY_PENDING);
}

#[cfg(windows)]
#[test]
fn aurora_interrupted_spawn_keeps_game_operations_closed() {
    let fixture = GameLogFixture::new(None);
    let state = &fixture.state;
    let id = uuid::Uuid::new_v4().to_string();
    let path = record_path(&state.data_dir, &id).unwrap().with_extension("pending");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let owner = crate::process_identity::current().unwrap();
    std::fs::write(&path, serde_json::to_vec(&owner).unwrap()).unwrap();
    assert!(!recover_records(state, |_| {}, |_, _, _| unreachable!()));
    assert!(state.games.snapshot().is_err());
    // The launcher identity is gone, but a process with its parent PID survives.
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut child = spawn_stop_fixture(&fixture.game);
        let stale = crate::process_identity::Identity { created: owner.created + 1, ..owner };
        std::fs::write(&path, serde_json::to_vec(&stale).unwrap()).unwrap();
        assert!(!recover_records(state, |_| {}, |_, _, _| unreachable!()));
        assert!(path.exists());
        child.kill().await.unwrap();
    });
    let gone = crate::process_identity::Identity { pid: 0x7fff_fffc, ..owner };
    std::fs::write(&path, serde_json::to_vec(&gone).unwrap()).unwrap();
    assert!(recover_records(state, |_| {}, |_, _, _| unreachable!()));
    assert!(!path.exists());
    fixture.cleanup();
}

#[cfg(windows)]
#[test]
fn aurora_checkpoint_leaves_the_registry_available_for_controls() {
    let (fixture, game, _) = ended_session();
    let state = &fixture.state;
    state.games.track(game, None, 0, |_| {});
    assert!(checkpoint_games_with(state, |_, _, _| {
        assert!(state.games.games.try_lock().is_ok());
        Ok(())
    }));
}

#[cfg(windows)]
#[test]
fn aurora_delayed_playtime_skips_a_recreated_instance() {
    let (fixture, game, path) = ended_session();
    let state = &fixture.state;
    checkpoint_game(&state.data_dir, &game, 2700).unwrap();
    state.update(|data| {
        data.instances[0].created_at = chrono::Utc::now().to_rfc3339();
        Ok(())
    }).unwrap();
    assert!(recover_records(state, |_| {}, |_, _, _| unreachable!()));
    assert!(!path.exists());
    let saved = state.snapshot().unwrap();
    assert_eq!(saved.instances[0].total_play_time, 0);
    assert!(saved.instances[0].play_days.is_empty());
}

#[test]
fn aurora_admitted_launch_can_save_while_closing() {
    let fixture = patched_session(None);
    let state = &fixture.state;
    let starting = state.admit_file_write().unwrap();
    let game = RunningGame::new("Aurora", 1, "1.21.1", Some("pack".into()), &fixture.game, &fixture.game);
    state.set_closing(true);
    assert!(state.admit_file_write().is_err());
    assert!(state.update(|_| Ok(())).is_err());
    save_launch_history(state, &starting, &game, LaunchFiles::default()).unwrap();
    drop(starting);
    assert!(state.wait_for_save());
    assert_eq!(state.snapshot().unwrap().instances[0].last_played.as_ref(), Some(&game.started_at));
    fixture.cleanup();
}

#[test]
fn aurora_switching_isolation_does_not_borrow_shared_crashes() {
    let fixture = patched_session(Some(b"another launch"));
    let isolated = fixture.game.join("versions/1.21.1");
    std::fs::create_dir_all(&isolated).unwrap();
    fixture.state.update(|data| {
        data.instances[0].game_directory = isolated.display().to_string();
        Ok(())
    }).unwrap();
    let game = RunningGame::new("Aurora", 1, "1.21.1", Some("pack".into()), &isolated, &fixture.game);
    save_launch_history(&fixture.state, &fixture.state.admit_file_write().unwrap(), &game, LaunchFiles::default()).unwrap();
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir(&reports).unwrap();
    std::fs::write(reports.join("other.txt"), "ModResolutionException").unwrap();
    fixture.state.update(|data| {
        data.instances[0].game_directory = fixture.game.display().to_string();
        Ok(())
    }).unwrap();
    assert!(fixture.read().unwrap().lines.is_empty());
    let diagnosis = diagnose_instance_inner(&fixture.state, "1.21.1".into(), Some("pack".into())).unwrap();
    assert!(diagnosis.log_path.is_none());
    fixture.cleanup();
}

#[test]
fn aurora_review_unplayed_instance_does_not_inherit_shared_logs() {
    let fixture = GameLogFixture::new(Some(b"another game"));
    let isolated = fixture.game.join("versions/Aurora");
    std::fs::create_dir_all(&isolated).unwrap();
    let reports = fixture.game.join("crash-reports");
    std::fs::create_dir(&reports).unwrap();
    std::fs::write(reports.join("other.txt"), "ModResolutionException").unwrap();
    fixture.state.update(|data| {
        data.instances.push(Instance {
            id: "aurora".into(), version_id: "Aurora".into(), kind: "version".into(),
            game_folder: fixture.game.display().to_string(),
            game_directory: isolated.display().to_string(), isolated: true, ..Default::default()
        });
        Ok(())
    }).unwrap();
    crate::instance_isolation::set_instance_isolation_inner(&fixture.state, "aurora", false, false).unwrap();
    let log = read_game_log_inner(&fixture.state, "Aurora", Some("aurora")).unwrap();
    let diagnosis = diagnose_instance_inner(&fixture.state, "Aurora".into(), Some("aurora".into())).unwrap();
    fixture.cleanup();
    assert!(log.lines.is_empty() && diagnosis.log_path.is_none());
}
