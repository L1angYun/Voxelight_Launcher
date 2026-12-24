use crate::{
    auth_commands::add_offline_account_inner, commands::*, errors::expected,
    game_folder_commands::registered_folder, instance_creation::create_instance_inner,
    instance_removal::remove_instance_inner,
    launch_commands::{installed_loader, launch_game},
    launcher_reset::reset_launcher_state_inner,
    models::{Config, Instance, Persisted},
    settings::{save_config_inner, validate_default_skin, validate_visual_preferences},
};
use std::path::Path;
use tauri::AppHandle;

/// The size of the future a command returns, without running it.
fn command_future_size<F, Fut>(_: F) -> usize
where
    F: FnOnce(
        AppHandle,
        Shared<'static>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<bool>,
        Option<String>,
    ) -> Fut,
{
    std::mem::size_of::<Fut>()
}

#[test]
fn the_launch_command_is_small_enough_to_build_on_the_main_thread() {
    // Tauri builds a command's future on the main thread, whose stack is
    // 1 MB on Windows; a launch command of about 1.7 MB crashed there.
    let size = command_future_size(launch_game);
    assert!(size < 16 * 1024, "the launch command takes {size} bytes");
}

#[test]
fn c5_logs_folder_does_not_depend_on_unavailable_game_directory() {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let not_a_directory = root.path().join("unavailable-game-root");
    std::fs::write(&not_a_directory, b"not a directory").unwrap();
    let state = LauncherState::test_fixture(
        root.path().to_owned(),
        Persisted {
            config: Config {
                game_directory: not_a_directory.to_string_lossy().into_owned(),
                ..Default::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    assert!(registered_folder(&state, "game", None, None).is_err());
    assert_eq!(
        registered_folder(&state, "logs", None, None).unwrap(),
        root.path().join("logs")
    );
}

#[test]
fn r4_open_folder_and_launch_use_the_same_registered_external_instance() {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/command-tests")
            .join(uuid::Uuid::new_v4().to_string())
    ).unwrap();
    let configured = root.path().join("current-root");
    let external = root.path().join("previous-root/instance");
    std::fs::create_dir_all(&configured).unwrap();
    std::fs::create_dir_all(&external).unwrap();
    let config = Config { game_directory: configured.display().to_string(), ..Default::default() };
    let instance = Instance {
        id: "old-instance".into(), version_id: "1.20.1".into(),
        game_directory: external.display().to_string(), ..Default::default()
    };
    let state = LauncherState::test_fixture(
        root.path().to_owned(),
        Persisted { config: config.clone(), instances: vec![instance.clone()], ..Default::default() },
        crate::storage::test_client()
    );
    let launch = crate::instance_paths::game_directory(&config, &instance.version_id, Some(&instance)).unwrap();
    assert_eq!(registered_folder(&state, "instance", None, Some(&instance.id)).unwrap(), launch);
    assert!(registered_folder(&state, "instance", None, Some("unknown")).is_err());
}

#[test]
fn bootstrap_reports_the_running_build_for_auto_channel_settings() {
    assert_eq!(bootstrap_capabilities(None)["launcherPrerelease"], crate::updates::current_is_prerelease());
}

#[test]
fn bootstrap_capabilities_expose_only_builtin_presence() {
    let builtin = bootstrap_capabilities(Some("11111111-1111-1111-1111-111111111111"));
    assert_eq!(builtin["microsoftBuiltinClientId"], true);
    assert!(!serde_json::to_string(&builtin)
        .unwrap()
        .contains("11111111-1111-1111-1111-111111111111"));
    let public = bootstrap_capabilities(None);
    assert_eq!(public["microsoftBuiltinClientId"], false);
    assert!(public["notes"][0].as_str().unwrap().contains("需先配置"));
}

#[test]
fn configuration_and_instance_removal_reject_busy_launch_preparation() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/command-tests")
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&directory).unwrap();
    let state = LauncherState::test_fixture(
        directory.join("data"),
        Persisted {
            instances: vec![Instance {
                id: "instance".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    let guard = state.operation.try_lock().unwrap();
    let mut config = state.snapshot().unwrap().config;
    config.game_directory = directory.join("new-game").to_string_lossy().into_owned();
    assert!(save_config_inner(&state, config.clone())
        .unwrap_err()
        .contains("等待"));
    assert!(remove_instance_inner(&state, "instance", false).is_err());
    assert_ne!(
        state.snapshot().unwrap().config.game_directory,
        config.game_directory
    );
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    drop(guard);
    save_config_inner(&state, config.clone()).unwrap();
    assert_eq!(
        state.snapshot().unwrap().config.game_directory,
        config.game_directory
    );
    assert!(remove_instance_inner(&state, "instance", false)
        .unwrap()
        .is_empty());
    drop(state);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn visual_preferences_are_validated() {
    let mut config = Config::default();
    config.effects = "automatic".into();
    assert!(validate_visual_preferences(&config).is_err());
    config.effects = "full".into();
    config.accent_source = "invalid".into();
    assert!(validate_visual_preferences(&config).is_err());
    config.accent_source = "voxelight".into();
    config.language = "fr-FR".into();
    assert!(validate_visual_preferences(&config).is_err());
    config.language = "en-US".into();
    assert!(validate_visual_preferences(&config).is_ok());
}

#[test]
fn create_instance_inner_validates_name_and_records_loader() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/command-tests");
    let root = parent.join(uuid::Uuid::new_v4().to_string());
    for (id, metadata) in [
        (
            "fabric-test",
            json!({"inheritsFrom":"1.21.1","launcherMetadata":{"loader":"fabric","loaderVersion":"0.16.9"}}),
        ),
        ("1.21.1", json!({"id":"1.21.1"})),
    ] {
        let directory = root.join("versions").join(id);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }
    let state = LauncherState::test_fixture(
        root.clone(),
        Persisted {
            config: Config {
                game_directory: root.to_string_lossy().into_owned(),
                ..Default::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    for name in [
        String::new(),
        " ".into(),
        "x".repeat(81),
        "bad\u{0}name".into(),
    ] {
        assert!(create_instance_inner(&state, name, "fabric-test".into()).is_err());
    }
    assert!(state.snapshot().unwrap().instances.is_empty());
    let instance =
        create_instance_inner(&state, "  Fabric API  ".into(), "fabric-test".into()).unwrap();
    assert_eq!(instance.name, "Fabric API");
    assert_eq!(instance.category, "normal");
    assert_eq!(instance.loader, "fabric");
    assert_eq!(instance.loader_version, "0.16.9");
    assert_eq!(instance.version_id, "Fabric API");
    assert_eq!(instance.kind, "version");
    assert!(root.join("versions/Fabric API/Fabric API.json").is_file());
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/Fabric API/Fabric API.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(profile["id"], "Fabric API");
    assert_eq!(profile["inheritsFrom"], "1.21.1");
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    assert!(root.starts_with(parent));
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn new_instances_record_the_actual_loader_and_version() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/command-tests");
    let root = parent.join(uuid::Uuid::new_v4().to_string());
    for (id, metadata) in [
        (
            "fabric-test",
            json!({"inheritsFrom":"1.20.1","libraries":[{"name":"net.fabricmc:fabric-loader:0.20.1"}],"launcherMetadata":{"loader":"fabric","loaderVersion":"0.20.1"}}),
        ),
        (
            "1.20.1",
            json!({"mainClass":"net.minecraft.client.main.Main"}),
        ),
    ] {
        let directory = root.join("versions").join(id);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    }
    let config = Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..Config::default()
    };
    assert_eq!(
        installed_loader(&config, "fabric-test"),
        ("fabric".into(), "0.20.1".into())
    );
    assert_eq!(
        installed_loader(&config, "not-installed"),
        ("vanilla".into(), String::new())
    );
    assert!(
        root.starts_with(&parent) && root.file_name().unwrap().to_string_lossy().len() == 36
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_skin_validation_accepts_only_steve_and_alex() {
    for skin in ["steve", "alex"] {
        assert!(validate_default_skin(skin).is_ok(), "{skin}");
    }
    for skin in ["lumen", "", "Lumen", "mhf", " steve", "unknown"] {
        let error = validate_default_skin(skin).unwrap_err();
        assert!(!error.contains("lumen") && error.contains("steve") && error.contains("alex"));
    }
}

fn reset_fixture() -> (crate::staging::StagingDirectory, LauncherState) {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let game = root.path().join("game");
    std::fs::create_dir_all(game.join("mods")).unwrap();
    std::fs::write(game.join("mods/sodium.jar"), b"keep").unwrap();
    let state = LauncherState::test_fixture(
        root.path().join("profile"),
        Persisted {
            config: Config {
                game_directory: game.display().to_string(),
                ..Default::default()
            },
            ..Default::default()
        },
        crate::storage::test_client(),
    );
    (root, state)
}

/// A launcher for reset tests whose game directory is inside the fixture.
/// Fields drop in order, so `root` is last: the state still holds the
/// profile lock, and the directory cannot be removed until it is gone.
struct ResetFixture {
    state: Arc<LauncherState>,
    auth: crate::auth::AuthService,
    servers: crate::server_manager::ServerRegistry,
    mcp: crate::assistant::McpService,
    root: crate::staging::StagingDirectory,
}

impl ResetFixture {
    fn new() -> Self {
        let (root, state) = reset_fixture();
        let auth = crate::auth::AuthService::new(
            state.data_dir.clone(),
            &state.snapshot().unwrap().config,
        );
        Self {
            state: Arc::new(state),
            auth,
            servers: Default::default(),
            mcp: Default::default(),
            root,
        }
    }

    /// Runs a reset only while the configured game directory is inside the
    /// fixture, because a reset clears that directory's part folder. A
    /// reset that commits `Config::default()` points the config at the
    /// real default game directory, so the config is sent back to the
    /// fixture before anything else in the test can use it.
    async fn reset(&self) -> Result<Config, String> {
        let game = self.state.snapshot().unwrap().config.game_directory;
        assert!(
            Path::new(&game).starts_with(self.root.path()),
            "a reset test must not reach a game directory outside its fixture: {game}"
        );
        let result =
            reset_launcher_state_inner(&self.state, &self.auth, &self.servers, &self.mcp, &Default::default())
                .await;
        let after = self.state.snapshot().unwrap().config.game_directory;
        if !Path::new(&after).starts_with(self.root.path()) {
            self.state
                .update(|data| {
                    data.config.game_directory = game.clone();
                    Ok(())
                })
                .unwrap();
        }
        result
    }

    fn secret_path(&self, key: &str) -> std::path::PathBuf {
        self.state
            .data_dir
            .join("secrets")
            .join(crate::secrets::file_name(key))
    }

    fn persisted(&self) -> Persisted {
        serde_json::from_slice(&std::fs::read(self.state.data_dir.join("state.json")).unwrap())
            .unwrap()
    }
}

fn config_json(config: &Config) -> serde_json::Value {
    serde_json::to_value(config).unwrap()
}

#[test]
fn reset_tests_never_run_against_a_game_directory_outside_the_fixture() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let fixture = ResetFixture::new();
    let outside = std::env::temp_dir().join("voxelight-reset-guard-never-created");
    fixture
        .state
        .update(|data| {
            data.config.game_directory = outside.display().to_string();
            Ok(())
        })
        .unwrap();
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rt.block_on(fixture.reset())
    }));
    assert!(refused.is_err(), "the guard refuses before the reset runs");
    assert_eq!(
        fixture.state.snapshot().unwrap().config.game_directory,
        outside.display().to_string(),
        "the refused reset changed nothing"
    );
    assert!(!outside.exists());
}

#[test]
fn reset_fixture_removes_its_directory_when_a_test_ends() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let fixture = ResetFixture::new();
    let directory = fixture.root.path().to_path_buf();
    assert!(fixture.state.data_dir.join("launcher-profile.lock").is_file());
    rt.block_on(fixture.reset()).unwrap();
    drop(fixture);
    assert!(!directory.exists(), "{} is left behind", directory.display());
}

#[test]
fn reset_points_a_committed_default_config_back_at_the_fixture() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fixture = ResetFixture::new();
        let before = fixture.state.snapshot().unwrap().config.game_directory;
        let saved = fixture.reset().await.unwrap();
        assert_eq!(saved.game_directory, Config::default().game_directory);
        assert_eq!(fixture.state.snapshot().unwrap().config.game_directory, before);
        // A second reset is therefore still confined to the fixture.
        fixture.reset().await.unwrap();
    });
}

#[test]
fn reset_refuses_a_running_game_and_changes_nothing() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fixture = ResetFixture::new();
        let state = &fixture.state;
        let game = Path::new(&state.snapshot().unwrap().config.game_directory).to_path_buf();
        state.games.fixture_running_directory(&game, None);
        let before = state.snapshot().unwrap();
        let error = fixture.reset().await.unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "reset.gameRunning");
        let after = state.snapshot().unwrap();
        assert_eq!(
            config_json(&before.config),
            config_json(&after.config),
            "a refused reset must not change the config"
        );
        assert_eq!(after.accounts.len(), before.accounts.len());
        assert!(std::fs::read(
            Path::new(&after.config.game_directory).join("mods/sodium.jar")
        )
        .is_ok());
    });
}

#[test]
fn reset_refuses_while_an_install_or_launch_holds_the_operation_lock() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fixture = ResetFixture::new();
        let state = &fixture.state;
        let before = state.snapshot().unwrap();
        let operation = state.operation.try_lock().unwrap();
        let error = fixture.reset().await.unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "config.busy");
        let after = state.snapshot().unwrap();
        assert_eq!(
            config_json(&before.config),
            config_json(&after.config),
            "a refused reset must not change the config"
        );
        assert_eq!(after.instances.len(), before.instances.len());
        drop(operation);
    });
}

#[test]
fn reset_refuses_running_queued_and_paused_downloads_by_name() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for status in ["running", "queued", "paused"] {
        rt.block_on(async {
            let fixture = ResetFixture::new();
            let state = &fixture.state;
            let id = if status == "queued" {
                state
                    .control
                    .enqueue("install", "1.20.1", "Minecraft 1.20.1")
                    .unwrap()
            } else {
                let id = state
                    .control
                    .begin("install", "1.20.1", "Minecraft 1.20.1")
                    .unwrap();
                if status == "paused" {
                    state.control.set_paused(&id, true);
                }
                id
            };
            assert_eq!(
                state
                    .control
                    .list()
                    .iter()
                    .find(|job| job.id == id)
                    .map(|job| job.status.as_str()),
                Some(status)
            );
            let before = state.snapshot().unwrap();
            let error = fixture.reset().await.unwrap_err();
            assert_eq!(
                crate::errors::expected(error).code,
                "reset.downloadsActive",
                "{status}"
            );
            let after = state.snapshot().unwrap();
            assert_eq!(
                config_json(&before.config),
                config_json(&after.config),
                "a refused reset must not change the config ({status})"
            );
            assert_eq!(state.control.list().len(), 1, "the task history stays ({status})");
        });
    }
}

#[test]
fn clear_all_history_refuses_running_queued_and_paused_jobs() {
    for status in ["running", "queued", "paused"] {
        let (_root, state) = reset_fixture();
        let id = if status == "queued" {
            state
                .control
                .enqueue("install", "1.20.1", "Minecraft 1.20.1")
                .unwrap()
        } else {
            let id = state
                .control
                .begin("install", "1.20.1", "Minecraft 1.20.1")
                .unwrap();
            if status == "paused" {
                state.control.set_paused(&id, true);
            }
            id
        };
        let error = state.control.clear_all_history(&[]).unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "download.busy", "{status}");
        assert_eq!(state.control.list().len(), 1, "nothing is cleared ({status})");
        assert_eq!(
            state
                .control
                .list()
                .iter()
                .find(|job| job.id == id)
                .map(|job| job.status.as_str()),
            Some(status)
        );
    }
}

fn fixture_part_key() -> crate::part_store::PartKey {
    crate::part_store::PartKey::new(crate::part_store::Algo::Sha1, &format!("{:040x}", 7), 11).unwrap()
}

fn write_part_triple(folder: &Path) -> crate::part_store::PartKey {
    let key = fixture_part_key();
    std::fs::write(key.file(folder, "part"), vec![0x5a; 11]).unwrap();
    std::fs::write(key.file(folder, "json"), b"{}").unwrap();
    std::fs::write(key.file(folder, "lock"), b"").unwrap();
    key
}

#[test]
fn clear_all_history_removes_only_exact_part_names_and_keeps_game_files() {
    let (root, state) = reset_fixture();
    let parts = state.data_dir.join(".launcher-temp").join("parts");
    std::fs::create_dir_all(&parts).unwrap();
    let stem = format!("sha1-{:040x}-11", 7);
    let key = write_part_triple(&parts);
    std::fs::write(parts.join("notes.part"), b"keep").unwrap();
    std::fs::write(parts.join(format!("{stem}.txt")), b"keep").unwrap();
    let store = crate::part_store::PartStore::new(parts.clone());
    let cleared = state.control.clear_all_history(std::slice::from_ref(&store)).unwrap();
    assert_eq!(cleared.bytes, 11);
    for extension in ["part", "json", "lock"] {
        assert!(!key.file(&parts, extension).exists(), "{extension} removed");
    }
    assert!(parts.join("notes.part").is_file(), "a foreign .part name stays");
    assert!(
        parts.join(format!("{stem}.txt")).is_file(),
        "only the exact part extensions are touched"
    );
    assert!(
        root.path().join("game/mods/sodium.jar").is_file(),
        "game files are never touched"
    );
}

#[cfg(windows)]
#[test]
fn clear_all_history_does_not_follow_a_junctioned_parts_folder() {
    let (root, state) = reset_fixture();
    let outside = root.path().join("outside-parts");
    std::fs::create_dir_all(&outside).unwrap();
    // A complete, unlocked part: only the link check keeps it, since the
    // sweep would delete exactly this group in an ordinary folder.
    let key = write_part_triple(&outside);
    std::fs::create_dir_all(state.data_dir.join(".launcher-temp")).unwrap();
    let link = state.data_dir.join(".launcher-temp").join("parts");
    let output = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link.to_string_lossy().replace('/', r"\"))
        .arg(outside.to_string_lossy().replace('/', r"\"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(key.file(&link, "part").is_file(), "the junction reaches the part");
    let stores = crate::part_store::startup_stores(
        &state.data_dir,
        crate::storage::configured_game_root(Path::new(
            &state.snapshot().unwrap().config.game_directory,
        ))
        .ok()
        .as_deref(),
    );
    let cleared = state.control.clear_all_history(&stores).unwrap();
    let _ = std::fs::remove_dir(&link);
    assert_eq!(cleared.bytes, 0);
    for extension in ["part", "json", "lock"] {
        assert!(
            key.file(&outside, extension).is_file(),
            "the {extension} file behind the junction stays"
        );
    }
    assert_eq!(std::fs::read(key.file(&outside, "part")).unwrap(), vec![0x5a; 11]);
    assert!(root.path().join("game/mods/sodium.jar").is_file());
}

const PROXY_KEY: &str = "download-proxy-credentials:http://proxy.example.invalid:8080";
const OLD_PROXY_KEY: &str = "download-proxy-credentials:http://old.example.invalid:3128";

/// Saves every kind of secret a launcher keeps: a custom proxy endpoint
/// with credentials, an orphaned record of an earlier endpoint, the
/// CurseForge and Lumen keys, a leftover temporary file and a signed-in
/// account. Returns the account's session generation.
fn save_every_secret(fixture: &ResetFixture) -> crate::auth_dto::AccountGeneration {
    let state = &fixture.state;
    state
        .update(|data| {
            data.config.proxy_mode = "custom".into();
            data.config.proxy_scheme = "http".into();
            data.config.proxy_host = "proxy.example.invalid".into();
            data.config.proxy_port = 8080;
            Ok(())
        })
        .unwrap();
    for (key, value) in [
        (PROXY_KEY, "{\"username\":\"u\",\"password\":\"p\"}"),
        (OLD_PROXY_KEY, "{\"username\":\"old\",\"password\":\"old\"}"),
        (crate::curseforge_key::CURSEFORGE_SECRET_KEY, "cf-fixture-key"),
        (crate::assistant::ASSISTANT_SECRET_KEY, "sk-fixture-key"),
        ("assistant_profile_fixture", "fixture-profile"),
    ] {
        crate::secrets::save_service_secret(&state.data_dir, key, value).unwrap();
    }
    std::fs::write(
        state.data_dir.join("secrets").join(format!("{}.tmp", uuid::Uuid::new_v4())),
        b"partial",
    )
    .unwrap();
    fixture.auth.sign_in_fixture(state, "microsoft-reset-a").unwrap()
}

fn service_secret_keys() -> [String; 5] {
    [
        format!("service:{PROXY_KEY}"),
        format!("service:{OLD_PROXY_KEY}"),
        format!("service:{}", crate::curseforge_key::CURSEFORGE_SECRET_KEY),
        format!("service:{}", crate::assistant::ASSISTANT_SECRET_KEY),
        "service:assistant_profile_fixture".into(),
    ]
}

#[cfg(windows)]
#[test]
fn reset_erases_every_saved_secret_and_ends_old_sessions() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fixture = ResetFixture::new();
        let generation = save_every_secret(&fixture);
        let second = fixture
            .auth
            .sign_in_fixture(&fixture.state, "microsoft-reset-b")
            .unwrap();
        let saved = fixture.reset().await.unwrap();
        assert_eq!(saved.proxy_mode, "system");
        let store = crate::secrets::SecretStore::new(fixture.state.data_dir.clone());
        for key in service_secret_keys() {
            assert_eq!(store.get(&key).unwrap(), None, "{key} is erased");
        }
        for id in ["microsoft-reset-a", "microsoft-reset-b"] {
            assert_eq!(store.get(&format!("account:{id}")).unwrap(), None, "{id} token");
        }
        assert!(
            !fixture.state.data_dir.join("secrets").exists(),
            "no secret file of any kind is left"
        );
        let after = fixture.state.snapshot().unwrap();
        assert!(after.accounts.is_empty());
        assert!(
            after.pending_credential_removals.is_empty(),
            "the cleanup markers are cleared once the tokens are gone"
        );
        assert!(fixture.persisted().pending_credential_removals.is_empty());
        for (id, generation) in [("microsoft-reset-a", &generation), ("microsoft-reset-b", &second)] {
            assert_eq!(
                fixture
                    .auth
                    .update_current_account(id, generation, || Ok(()))
                    .unwrap_err(),
                crate::errors::ACCOUNT_SESSION_CHANGED,
                "work started before the reset cannot write {id}'s token back"
            );
        }
    });
}

#[cfg(windows)]
fn lock_file(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn reset_stops_before_its_commit_when_a_saved_key_cannot_be_erased() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fixture = ResetFixture::new();
        let generation = save_every_secret(&fixture);
        let before = fixture.state.snapshot().unwrap();
        let curseforge = fixture.secret_path(&format!(
            "service:{}",
            crate::curseforge_key::CURSEFORGE_SECRET_KEY
        ));
        let locked = lock_file(&curseforge);
        let error = fixture.reset().await.unwrap_err();
        assert_eq!(
            crate::errors::expected(error).code,
            "reset.secretsLocked",
            "a key that survives must not be reported as erased"
        );
        let after = fixture.state.snapshot().unwrap();
        assert_eq!(
            config_json(&before.config),
            config_json(&after.config),
            "nothing is committed, so a retry still knows the old proxy endpoint"
        );
        assert_eq!(after.accounts.len(), 1, "the account stays listed");
        assert!(fixture.persisted().pending_credential_removals.is_empty());
        fixture
            .auth
            .update_current_account("microsoft-reset-a", &generation, || Ok(()))
            .expect("the account's session is untouched");
        assert!(
            fixture.secret_path("account:microsoft-reset-a").is_file(),
            "account tokens are only deleted after the commit"
        );
        assert!(curseforge.is_file(), "the locked key is still there");
        drop(locked);
        let store = crate::secrets::SecretStore::new(fixture.state.data_dir.clone());
        for key in service_secret_keys() {
            assert!(store.get(&key).unwrap().is_some(), "a reset that did not happen deletes nothing: {key}");
        }
        assert_eq!(reset_folders(&fixture), 0);
        fixture.reset().await.unwrap();
        assert!(!fixture.state.data_dir.join("secrets").exists(), "a retry finishes");
    });
}

#[test]
fn duplicate_offline_player_is_distinct_from_an_invalid_name() {
    let fixture = ResetFixture::new();
    add_offline_account_inner(&fixture.state, "Aurora").unwrap();
    for (name, code) in [("Aurora", "auth.offlineAccountExists"), ("!", "auth.offlineNameInvalid")] {
        let error = add_offline_account_inner(&fixture.state, name).err().unwrap();
        assert_eq!(expected(error).code, code);
    }
    assert_eq!(fixture.state.snapshot().unwrap().accounts.len(), 1);
}

#[test]
fn an_offline_account_may_share_its_name_with_an_online_one() {
    let fixture = ResetFixture::new();
    fixture.auth.sign_in_fixture(&fixture.state, "microsoft-same-name").unwrap();
    let accounts = add_offline_account_inner(&fixture.state, "FixturePlayer").unwrap();
    assert_eq!(accounts.len(), 2);
    assert!(add_offline_account_inner(&fixture.state, "FixturePlayer").is_err(), "a second offline one may not");
}

fn reset_folders(fixture: &ResetFixture) -> usize {
    std::fs::read_dir(&fixture.state.data_dir)
        .unwrap()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("secrets-reset-"))
        .count()
}

#[cfg(windows)]
#[test]
fn a_reset_whose_commit_fails_gives_every_key_back() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fixture = ResetFixture::new();
        save_every_secret(&fixture);
        // Another program replaced the state file, so the commit is refused.
        let file = fixture.state.data_dir.join("state.json");
        let original = std::fs::read(&file).unwrap();
        let mut raw: serde_json::Value = serde_json::from_slice(&original).unwrap();
        raw["writeGeneration"] = serde_json::json!(raw["writeGeneration"].as_u64().unwrap() + 1);
        std::fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(
            reset_launcher_state_inner(&fixture.state, &fixture.auth, &fixture.servers, &fixture.mcp, &Default::default())
                .await
                .is_err()
        );
        let store = crate::secrets::SecretStore::new(fixture.state.data_dir.clone());
        for key in service_secret_keys() {
            assert!(store.get(&key).unwrap().is_some(), "{key} is still saved");
        }
        assert!(store.get("account:microsoft-reset-a").unwrap().is_some());
        assert_eq!(reset_folders(&fixture), 0);
        std::fs::write(&file, original).unwrap();
    });
}

#[test]
fn startup_recovery_leaves_unrelated_backup_folders_alone() {
    let fixture = ResetFixture::new();
    let data_dir = &fixture.state.data_dir;
    let other = format!("secrets-reset-{}-backup", uuid::Uuid::new_v4());
    for name in ["secrets-reset-backup", &other] {
        let folder = data_dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("backup.dpapi"), b"fixture").unwrap();
    }
    let discarded = std::collections::BTreeSet::from([other.clone()]);
    let gone = crate::secrets::recover(data_dir, &discarded);
    assert!(data_dir.join("secrets-reset-backup/backup.dpapi").is_file());
    assert!(data_dir.join(other).join("backup.dpapi").is_file());
    assert!(gone.is_empty());
    assert!(!data_dir.join("secrets/backup.dpapi").exists());
}

#[cfg(windows)]
#[test]
fn a_later_reset_retires_a_locked_interrupted_reset() {
    let fixture = ResetFixture::new();
    let data_dir = &fixture.state.data_dir;
    let key = crate::curseforge_key::CURSEFORGE_SECRET_KEY;
    crate::secrets::save_service_secret(data_dir, key, "synthetic").unwrap();
    let aside = crate::secrets::SetAside::take(data_dir, &Default::default()).unwrap().unwrap();
    let live = fixture.secret_path(&format!("service:{key}"));
    let locked = lock_file(&data_dir.join(aside.name()).join(live.file_name().unwrap()));
    crate::secrets::recover(data_dir, &Default::default());
    assert!(!live.exists());
    tokio::runtime::Runtime::new().unwrap().block_on(fixture.reset()).unwrap();
    drop(locked);
    let queued = fixture.persisted().discarded_secret_folders;
    crate::secrets::recover(data_dir, &queued);
    assert!(!live.exists(), "an unfinished restore must not undo the later reset");
    assert!(!data_dir.join(aside.name()).exists());
}

#[cfg(windows)]
#[test]
fn startup_recovery_tells_a_committed_reset_from_an_interrupted_one() {
    let fixture = ResetFixture::new();
    save_every_secret(&fixture);
    let data_dir = &fixture.state.data_dir;
    let store = crate::secrets::SecretStore::new(data_dir.clone());
    let keys = service_secret_keys();

    // Stopped before the commit: the state does not know the folder.
    crate::secrets::SetAside::take(data_dir, &Default::default()).unwrap().unwrap();
    assert!(keys.iter().all(|key| store.get(key).unwrap().is_none()));
    assert!(crate::secrets::recover(data_dir, &Default::default()).is_empty());
    assert!(keys.iter().all(|key| store.get(key).unwrap().is_some()), "the keys are back");
    let unfinished = std::fs::read_dir(data_dir.join("secrets"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "tmp"))
        .filter(|entry| !crate::parts::scanner_copy(&entry.file_name().to_string_lossy()))
        .count();
    assert_eq!(unfinished, 0, "the staging file of an interrupted save is gone");

    // Stopped after the commit, which queued the folder.
    let aside = crate::secrets::SetAside::take(data_dir, &Default::default()).unwrap().unwrap();
    let queued = std::collections::BTreeSet::from([aside.name()]);
    store.set(&keys[2], "saved after the reset").unwrap();
    assert_eq!(crate::secrets::recover(data_dir, &queued), vec![aside.name()]);
    assert_eq!(reset_folders(&fixture), 0);
    assert!(store.get(&keys[0]).unwrap().is_none(), "the old keys are deleted");
    assert_eq!(store.get(&keys[2]).unwrap().as_deref(), Some("saved after the reset"));
}

#[test]
fn a_failed_settings_save_keeps_the_credentials_of_the_proxy_still_in_use() {
    let fixture = ResetFixture::new();
    save_every_secret(&fixture);
    let state = &fixture.state;
    let proxy = || crate::secrets::load_service_secret(&state.data_dir, PROXY_KEY).unwrap();
    let mut next = state.snapshot().unwrap().config;
    next.proxy_host = "moved.example.invalid".into();

    let file = state.data_dir.join("state.json");
    let original = std::fs::read(&file).unwrap();
    let mut raw: serde_json::Value = serde_json::from_slice(&original).unwrap();
    raw["writeGeneration"] = serde_json::json!(raw["writeGeneration"].as_u64().unwrap() + 1);
    std::fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(save_config_inner(state, next.clone()).is_err());
    assert!(proxy().is_some(), "the old address is still the saved one");
    std::fs::write(&file, original).unwrap();
    save_config_inner(state, next).unwrap();
    assert!(proxy().is_none(), "a saved change drops the abandoned credentials");
}

#[cfg(windows)]
#[test]
fn a_token_left_by_a_failed_reset_is_finished_by_startup_recovery() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let fixture = ResetFixture::new();
        let generation = save_every_secret(&fixture);
        let token = fixture.secret_path("account:microsoft-reset-a");
        let locked = lock_file(&token);
        let error = fixture.reset().await.unwrap_err();
        assert_eq!(crate::errors::expected(error).code, "reset.credentialsPending");
        let after = fixture.state.snapshot().unwrap();
        assert_eq!(after.config.proxy_mode, "system", "the reset itself committed");
        assert!(after.accounts.is_empty());
        let persisted = fixture.persisted();
        assert!(
            persisted.pending_credential_removals.contains("microsoft-reset-a"),
            "the token's id survives a crash in the durable revision"
        );
        assert!(persisted.accounts.is_empty());
        for key in service_secret_keys() {
            assert!(!fixture.secret_path(&key).exists(), "{key} went before the commit");
        }
        assert!(
            fixture
                .auth
                .update_current_account("microsoft-reset-a", &generation, || Ok(()))
                .is_err(),
            "the old session cannot use the token that is still on disk"
        );
        assert!(token.is_file());
        drop(locked);

        let restarted = crate::auth::AuthService::new(
            fixture.state.data_dir.clone(),
            &fixture.state.snapshot().unwrap().config,
        );
        restarted.recover_credential_removals(&fixture.state).unwrap();
        assert!(!token.exists(), "startup recovery deletes the leftover token");
        assert!(fixture.state.snapshot().unwrap().pending_credential_removals.is_empty());
        assert!(fixture.persisted().pending_credential_removals.is_empty());
    });
}

#[cfg(windows)]
#[test]
fn a_secret_saved_during_reset_waits_for_the_reset_secret_transaction() {
    let fixture = ResetFixture::new();
    save_every_secret(&fixture);
    let data_dir = fixture.state.data_dir.clone();
    let curseforge = fixture.secret_path(&format!(
        "service:{}",
        crate::curseforge_key::CURSEFORGE_SECRET_KEY
    ));
    let locked = lock_file(&curseforge);
    let (reset_tx, reset_rx) = std::sync::mpsc::channel();
    let (save_tx, save_rx) = std::sync::mpsc::channel();
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let mut finished_early = false;
    let mut early_result: Option<Result<(), String>> = None;
    let mut reset_result: Result<Config, String> = Err("the reset did not run".into());
    let mut save_result: Result<(), String> = Err("the save did not run".into());
    std::thread::scope(|scope| {
        let reset_tx = reset_tx.clone();
        let fixture_ref = &fixture;
        let reset_handle = scope.spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let result = runtime.block_on(fixture_ref.reset());
            let _ = reset_tx.send(result);
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !std::fs::read_dir(&data_dir)
            .map(|entries| {
                entries.flatten().any(|entry| {
                    entry.file_name().to_string_lossy().starts_with("secrets-reset-")
                })
            })
            .unwrap_or(false)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "the reset never reached its secret take"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let save_data = data_dir.clone();
        let save_handle = scope.spawn(move || {
            started_tx.send(()).unwrap();
            let result = crate::secrets::save_service_secret(
                &save_data,
                "saved-during-reset",
                "saved-during-reset",
            );
            let _ = save_tx.send(result);
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        if let Ok(result) = save_rx.recv_timeout(std::time::Duration::from_millis(20)) {
            finished_early = true;
            early_result = Some(result);
        }
        reset_result = reset_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        drop(locked);
        save_result = match early_result {
            Some(result) => result,
            None => save_rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap(),
        };
        save_handle.join().unwrap();
        reset_handle.join().unwrap();
    });
    let reset_error = reset_result.unwrap_err();
    assert_eq!(crate::errors::expected(reset_error).code, "reset.secretsLocked");
    save_result.unwrap();
    assert_eq!(
        crate::secrets::load_service_secret(&data_dir, "saved-during-reset").unwrap().as_deref(),
        Some("saved-during-reset")
    );
    assert!(
        !finished_early,
        "a secret saved during reset completed before the reset released its secret transaction"
    );
}
