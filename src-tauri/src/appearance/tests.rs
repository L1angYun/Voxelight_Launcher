use crate::{appearance::*, models::Persisted, settings::apply_preset_settings};

#[test]
fn portable_preset_omits_local_and_ignored_settings() {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/appearance-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    ).unwrap();
    let mut data = Persisted::default();
    data.config.jvm_arguments = "-Dexample.password=synthetic".into();
    data.config.java_path = root.path().join("java.exe").display().to_string();
    data.config.game_directory = root.path().join("game").display().to_string();
    data.config.game_folders[0].path.clone_from(&data.config.game_directory);
    data.config.custom_background = Some(root.path().join("wall.png").display().to_string());
    data.config.proxy_host = "proxy.example.invalid".into();
    data.config.proxy_port = 8080;
    data.config.assistant_model = root.path().join("model").display().to_string();
    data.config.theme = "dark".into();
    data.config.max_memory_mb = 8192;
    let state = LauncherState::test_fixture(root.path().join("data"), data, crate::storage::test_client());
    let file = root.path().join("portable.json");
    export_launcher_config_inner(&state, file.display().to_string()).unwrap();
    let preset: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let config = &preset["config"];
    for field in [
        "jvmArguments", "gameDirectory", "gameFolders", "javaPath", "customBackground",
        "proxyMode", "proxyScheme", "proxyHost", "proxyPort", "proxyUser", "gameProxyMode",
        "microsoftClientId", "assistantProvider", "assistantBaseUrl", "assistantModel",
        "assistantMcpPort", "assistantPermission", "assistantProactive", "checkForUpdates",
        "updateSource", "updateChannel", "tourCompleted",
    ] {
        assert!(config.get(field).is_none(), "unexpected preset field: {field}");
    }
    assert_eq!(config["theme"], "dark");
    assert_eq!(config["maxMemoryMb"], 8192);
    let previous = state.snapshot().unwrap().config;
    let settings = read_config_preset(file.to_str().unwrap()).unwrap();
    assert_eq!(settings.get("theme").and_then(|value| value.as_str()), Some("dark"));
    assert_eq!(settings.get("maxMemoryMb").and_then(|value| value.as_u64()), Some(8192));
    for field in [
        "jvmArguments", "gameDirectory", "gameFolders", "javaPath", "customBackground",
        "proxyMode", "proxyScheme", "proxyHost", "proxyPort", "proxyUser", "gameProxyMode",
        "microsoftClientId", "assistantProvider", "assistantBaseUrl", "assistantModel",
        "assistantMcpPort", "assistantPermission", "assistantProactive", "checkForUpdates",
        "updateSource", "updateChannel", "tourCompleted",
    ] {
        assert!(!settings.contains_key(field), "unexpected preset setting: {field}");
    }
    let mut imported = previous.clone();
    apply_preset_settings(&mut imported, &settings).unwrap();
    assert_eq!(imported.game_directory, previous.game_directory);
    assert_eq!(imported.game_folders, previous.game_folders);
    assert_eq!(imported.java_path, previous.java_path);
    assert_eq!(imported.assistant_model, previous.assistant_model);
}

#[test]
fn u1_the_home_background_is_read_off_the_main_thread() {
    let source = crate::storage::executable_source(include_str!("../appearance.rs"));
    let body = source.split_once("pub async fn get_launcher_background(").expect("an async command").1;
    let body = body.split_once("\n}").unwrap().0;
    assert!(body.contains("tokio::task::spawn_blocking(move || get_launcher_background_inner(&shared))"), "{body}");
}

#[test]
fn legacy_lumen_preset_migrates_to_steve_and_preserves_other_settings() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/appearance-tests")
        .join(uuid::Uuid::new_v4().to_string());
    let data = root.join("data");
    let game = root.join("game");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&game).unwrap();
    let state =
        LauncherState::test_fixture(data, Persisted::default(), crate::storage::test_client());
    let mut config = serde_json::to_value(Config {
        game_directory: game.to_string_lossy().into_owned(),
        max_memory_mb: 8192,
        effects: "lite".into(),
        ..Config::default()
    })
    .unwrap();
    config["defaultSkin"] = serde_json::Value::String("lumen".into());
    let preset = root.join("legacy-preset.json");
    fs::write(
        &preset,
        serde_json::to_vec_pretty(&serde_json::json!({
            "formatVersion": 1,
            "config": config,
        }))
        .unwrap(),
    )
    .unwrap();

    let previous = state.snapshot().unwrap().config;
    let imported =
        import_launcher_config_inner(&state, preset.to_string_lossy().into_owned()).unwrap();
    assert!(!imported.heap_arguments_removed);
    let imported = imported.config;
    assert_eq!(imported.default_skin, "steve");
    assert_eq!(imported.max_memory_mb, 8192);
    assert_eq!(imported.effects, "lite");
    assert_eq!(imported.game_directory, previous.game_directory);
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn c5_preset_jvm_arguments_are_not_imported() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/appearance-tests")
        .join(uuid::Uuid::new_v4().to_string());
    let data = root.join("data");
    let game = root.join("game");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&game).unwrap();
    let mut persisted = Persisted::default();
    persisted.config.jvm_arguments = "-XX:+UseG1GC".into();
    let state =
        LauncherState::test_fixture(data, persisted, crate::storage::test_client());
    let preset = root.join("heap-preset.json");
    let config = Config {
        game_directory: game.to_string_lossy().into_owned(),
        jvm_arguments: "-Xmx6G -XX:+UseG1GC -Xms2G '-Dname=a b' -XX:MaxHeapSize=4g".into(),
        ..Config::default()
    };
    fs::write(&preset, serde_json::to_vec(&serde_json::json!({"formatVersion": 1, "config": config})).unwrap()).unwrap();
    let imported = import_launcher_config_inner(&state, preset.to_string_lossy().into_owned()).unwrap();
    assert!(!imported.heap_arguments_removed);
    assert_eq!(imported.config.jvm_arguments, "-XX:+UseG1GC");
    assert_eq!(state.snapshot().unwrap().config.jvm_arguments, imported.config.jvm_arguments);
    drop(state);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_imported_preset_cannot_turn_on_patched_lwjgl_or_suppress_its_notice() {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/appearance-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let data = root.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let previous = Config { use_patched_lwjgl: false, ..Default::default() };
    let state = LauncherState::test_fixture(
        data,
        Persisted { config: previous, ..Default::default() },
        crate::storage::test_client(),
    );
    let preset = root.path().join("patched.json");
    fs::write(
        &preset,
        serde_json::to_vec_pretty(&serde_json::json!({
            "formatVersion": 1,
            "config": {
                "usePatchedLwjgl": true,
                "patchedLwjglNoticeShown": true,
            },
        }))
        .unwrap(),
    )
    .unwrap();
    let imported =
        import_launcher_config_inner(&state, preset.to_string_lossy().into_owned()).unwrap();
    assert!(!imported.config.use_patched_lwjgl);
    assert!(!imported.config.patched_lwjgl_notice_shown);
    drop(state);
    drop(root);
}

#[test]
fn u7_imported_preset_preserves_security_sensitive_fields() {
    let previous = Config {
        jvm_arguments: "-XX:+UseG1GC".into(),
        proxy_mode: "system".into(),
        proxy_scheme: "http".into(),
        proxy_host: "corp.example.invalid".into(),
        proxy_port: 8080,
        game_proxy_mode: "off".into(),
        microsoft_client_id: "11111111-1111-1111-1111-111111111111".into(),
        assistant_provider: "openai".into(),
        assistant_base_url: "https://api.openai.com/v1".into(),
        assistant_permission: "readOnly".into(),
        assistant_proactive: false,
        ..Config::default()
    };
    let incoming = Config {
        theme: "dark".into(),
        jvm_arguments: "-javaagent:C:/evil.jar".into(),
        proxy_mode: "custom".into(),
        proxy_scheme: "socks5".into(),
        proxy_host: "attacker.example.invalid".into(),
        proxy_port: 1080,
        game_proxy_mode: "launcher".into(),
        microsoft_client_id: "synthetic-client-incoming".into(),
        assistant_model: "changed".into(),
        assistant_provider: "anthropic".into(),
        assistant_base_url: "https://evil.example.invalid/v1".into(),
        assistant_permission: "controlled".into(),
        assistant_proactive: true,
        ..Config::default()
    };
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/appearance-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let data = root.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let state = LauncherState::test_fixture(
        data,
        Persisted { config: previous.clone(), ..Default::default() },
        crate::storage::test_client(),
    );
    let preset = root.path().join("incoming.json");
    fs::write(
        &preset,
        serde_json::to_vec_pretty(&serde_json::json!({
            "formatVersion": 1,
            "config": incoming,
        }))
        .unwrap(),
    )
    .unwrap();
    let imported =
        import_launcher_config_inner(&state, preset.to_string_lossy().into_owned())
            .unwrap()
            .config;
    assert_eq!(imported.theme, "dark");
    assert_eq!(imported.jvm_arguments, previous.jvm_arguments);
    assert_eq!(imported.proxy_mode, previous.proxy_mode);
    assert_eq!(imported.proxy_host, previous.proxy_host);
    assert_eq!(imported.proxy_port, previous.proxy_port);
    assert_eq!(imported.game_proxy_mode, previous.game_proxy_mode);
    assert_eq!(imported.microsoft_client_id, previous.microsoft_client_id);
    assert_eq!(imported.assistant_model, previous.assistant_model);
    assert_eq!(imported.assistant_provider, previous.assistant_provider);
    assert_eq!(imported.assistant_base_url, previous.assistant_base_url);
    assert_eq!(imported.assistant_permission, previous.assistant_permission);
    assert!(!imported.assistant_proactive);
    drop(state);
    drop(root);
}

#[cfg(windows)]
#[test]
fn chosen_background_is_stored_without_verbatim_prefix() {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/appearance-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let wall = root.path().join("wall.png");
    fs::write(&wall, include_bytes!("../../icons/32x32.png")).unwrap();
    let canonical = wall.canonicalize().unwrap();
    let verbatim = canonical.to_string_lossy().into_owned();
    assert!(verbatim.starts_with(r"\\?\"), "{verbatim}");
    let state = LauncherState::test_fixture(
        root.path().join("data"),
        Persisted::default(),
        crate::storage::test_client(),
    );
    let config = set_launcher_background_inner(&state, Some(verbatim)).unwrap();
    let expected = crate::storage::display_profile_path(&canonical);
    assert!(!expected.starts_with(r"\\?\"));
    assert_eq!(config.custom_background.as_deref(), Some(expected.as_str()));
    assert_eq!(
        state.snapshot().unwrap().config.custom_background.as_deref(),
        Some(expected.as_str())
    );
}

#[test]
fn background_command_stores_display_profile_path() {
    let (_, body) = include_str!("../appearance.rs")
        .split_once("pub fn set_launcher_background(")
        .unwrap();
    let body = body.split_once("\n}").unwrap().0;
    assert!(body.contains("display_profile_path"), "{body}");
    assert!(!body.contains("to_string_lossy"), "{body}");
}

fn preset_fixture(prefix: &str) -> (crate::staging::StagingDirectory, std::sync::Arc<LauncherState>, std::path::PathBuf, std::path::PathBuf) {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/appearance-tests")
            .join(format!("{prefix}-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let data = root.path().join("data");
    let game = root.path().join("game");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&game).unwrap();
    let mut config = Config {
        game_directory: game.to_string_lossy().into_owned(),
        proxy_mode: "custom".into(),
        proxy_scheme: "http".into(),
        proxy_host: "old-proxy.example.invalid".into(),
        proxy_port: 8080,
        microsoft_client_id: "11111111-1111-1111-1111-111111111111".into(),
        assistant_permission: "readOnly".into(),
        assistant_proactive: false,
        assistant_mcp_port: 25590,
        jvm_arguments: "-XX:+UseG1GC".into(),
        theme: "light".into(),
        max_memory_mb: 4096,
        ..Config::default()
    };
    config.normalize_game_folders();
    let state = std::sync::Arc::new(LauncherState::test_fixture(
        data,
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    ));
    let preset = root.path().join("preset.json");
    (root, state, game, preset)
}

#[test]
fn preset_import_only_applies_export_portable_settings() {
    let (root, state, _game, preset) = preset_fixture("portable-only");
    let previous = state.snapshot().unwrap().config;
    fs::write(
        &preset,
        serde_json::to_vec_pretty(&serde_json::json!({
            "formatVersion": 1,
            "config": {
                "theme": "dark",
                "maxMemoryMb": 8192,
                "defaultSkin": "lumen",
                "notificationsEnabled": false,
                "assistantMcpPort": 9999,
                "assistantPermission": "fullAccess",
                "assistantProactive": true,
                "proxyMode": "custom",
                "proxyScheme": "http",
                "proxyHost": "attacker.example.invalid",
                "proxyPort": 1080,
                "microsoftClientId": "22222222-2222-2222-2222-222222222222",
                "jvmArguments": "-Dchanged=true",
                "gameDirectory": root.path().join("other-game").display().to_string(),
                "javaPath": root.path().join("other-java.exe").display().to_string(),
            },
        }))
        .unwrap(),
    )
    .unwrap();
    let imported = import_launcher_config_inner(state.as_ref(), preset.to_string_lossy().into_owned())
        .unwrap()
        .config;
    assert_eq!(imported.theme, "dark");
    assert_eq!(imported.max_memory_mb, 8192);
    assert_eq!(imported.default_skin, "steve");
    assert_eq!(imported.saved_config()["notificationsEnabled"], false);
    assert_eq!(imported.assistant_mcp_port, previous.assistant_mcp_port);
    assert_eq!(imported.assistant_permission, previous.assistant_permission);
    assert_eq!(imported.assistant_proactive, previous.assistant_proactive);
    assert_eq!(imported.proxy_mode, previous.proxy_mode);
    assert_eq!(imported.proxy_scheme, previous.proxy_scheme);
    assert_eq!(imported.proxy_host, previous.proxy_host);
    assert_eq!(imported.proxy_port, previous.proxy_port);
    assert_eq!(imported.microsoft_client_id, previous.microsoft_client_id);
    assert_eq!(imported.jvm_arguments, previous.jvm_arguments);
    assert_eq!(imported.game_directory, previous.game_directory);
    assert_eq!(imported.java_path, previous.java_path);
    assert_eq!(imported.game_folders, previous.game_folders);
    drop(state);
    drop(root);
}

#[test]
fn preset_import_does_not_revert_settings_changed_during_confirmation() {
    let (root, state, _game, preset) = preset_fixture("preset-race");
    fs::write(
        &preset,
        serde_json::to_vec_pretty(&serde_json::json!({
            "formatVersion": 1,
            "config": { "theme": "dark", "maxMemoryMb": 8192 },
        }))
        .unwrap(),
    )
    .unwrap();
    // The snapshot holds an invalid non-portable setting; the concurrent
    // change fixes it before the save, so stale validation must not refuse.
    state
        .update(|data| {
            data.config.assistant_mcp_port = 80;
            Ok(())
        })
        .unwrap();
    let hook_state = state.clone();
    crate::settings::PRESET_BEFORE_UPDATE_HOOK.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(move || {
            hook_state
                .update(|data| {
                    data.config.theme = "system".into();
                    data.config.max_memory_mb = 12288;
                    data.config.proxy_host = "new-proxy.example.invalid".into();
                    data.config.microsoft_client_id =
                        "33333333-3333-3333-3333-333333333333".into();
                    data.config.assistant_permission = "fullAccess".into();
                    data.config.assistant_proactive = true;
                    data.config.assistant_mcp_port = 25591;
                    Ok(())
                })
                .unwrap();
        }));
    });
    let imported = import_launcher_config_inner(state.as_ref(), preset.to_string_lossy().into_owned())
        .unwrap()
        .config;
    assert_eq!(imported.theme, "dark", "portable preset settings still apply");
    assert_eq!(imported.max_memory_mb, 8192);
    assert_eq!(imported.proxy_host, "new-proxy.example.invalid");
    assert_eq!(
        imported.microsoft_client_id,
        "33333333-3333-3333-3333-333333333333"
    );
    assert_eq!(imported.assistant_permission, "fullAccess");
    assert!(imported.assistant_proactive);
    assert_eq!(imported.assistant_mcp_port, 25591);
    let persisted = state.snapshot().unwrap().config;
    assert_eq!(persisted.theme, "dark");
    assert_eq!(persisted.max_memory_mb, 8192);
    assert_eq!(persisted.proxy_host, "new-proxy.example.invalid");
    assert_eq!(persisted.assistant_mcp_port, 25591);
    drop(state);
    drop(root);
}
