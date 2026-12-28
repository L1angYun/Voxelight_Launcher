use crate::{
    commands::*, errors::expected,
    game_folder_commands::{GAME_FOLDER_SETTINGS_DIRECTORY, game_folder_to_open, list_game_folder_counts_inner, registered_folder, remove_game_folder_settings_inner, set_active_game_folder_inner},
    instance_creation::{copy_instance_inner, copy_version_folder, create_game_instance_with, create_instance_from_version_impl, create_instance_from_version_inner, create_instance_inner, set_copy_stage_hook},
    instance_isolation::{cleanup_stale_world_copies, copy_shared_worlds, copy_world_atomically, set_instance_isolation_inner},
    instance_profiles::{PROFILE_BACKUP_FOLDER, cleanup_stale_profile_backups, copy_profile_base, default_instance_name, instance_profile_value, replace_profile_bytes, replace_version_folder_profile, rewrite_version_folder_profile, unique_version_folder_name, write_instance_profile},
    instance_removal::{delete_instance_inner, delete_instance_with_owner, hidden_instances, list_instance_dependants_inner, remove_instance_inner},
    models::{Config, GameFolder, Instance, Persisted},
    recycle_bin::{DRIVE_FIXED, DRIVE_REMOTE, DRIVE_REMOVABLE, RECYCLE_NETWORK_SHARE, RECYCLE_NO_BIN, RECYCLE_PATH_TOO_LONG, RECYCLE_SHELL_ERROR, RECYCLE_UNKNOWN_DRIVE, RECYCLE_UNSUPPORTED_PATH, recycle_drive_verdict, recycle_flags, recycle_path, recycle_shell_path, set_drive_type_hook, set_recycle_hook, set_recycle_support_hook},
    settings::{AppearancePatch, mark_patched_lwjgl_notice_shown_inner, reject_inherited_tls, save_appearance_config_inner, save_approved_config, save_approved_config_with_scope, save_config_inner, set_tour_completed_inner},
    standalone_fabric::Update, storage::validate_version_folder_name,
};
use std::{fs, path::{Path, PathBuf}};

#[test]
fn patched_lwjgl_notice_survives_a_stale_settings_save() {
    let (root, state) = owned_profile();
    let stale = state.snapshot().unwrap().config;
    let held = state.operation.try_lock().unwrap();
    let saved = mark_patched_lwjgl_notice_shown_inner(&state).unwrap();
    assert!(saved.patched_lwjgl_notice_shown);
    drop(held);
    save_config_inner(&state, stale).unwrap();
    let profile: Persisted = serde_json::from_slice(&fs::read(root.path().join("state.json")).unwrap()).unwrap();
    assert!(profile.config.patched_lwjgl_notice_shown);
}

#[test]
fn disabling_patched_lwjgl_clears_all_failures_and_invalidates_pending_launches_once() {
    let (root, state) = owned_profile();
    state.update(|data| {
        for id in ["a", "b"] {
            data.instances.push(Instance {
                id: id.into(),
                failed_patched_lwjgl_sha256: Some("a".repeat(64)),
                ..Default::default()
            });
        }
        Ok(())
    }).unwrap();
    for (enabled, generation) in [(true, 0), (false, 1), (false, 1), (true, 1)] {
        let mut next = state.snapshot().unwrap().config;
        next.use_patched_lwjgl = enabled;
        save_config_inner(&state, next).unwrap();
        let saved: Persisted = serde_json::from_slice(&fs::read(root.path().join("state.json")).unwrap()).unwrap();
        assert_eq!(saved.config.use_patched_lwjgl, enabled);
        assert_eq!(saved.patched_lwjgl_generation, generation);
        assert_eq!(saved.instances.len(), 2);
        for instance in saved.instances {
            assert_eq!(instance.failed_patched_lwjgl_sha256.is_some(), generation == 0);
        }
    }
}

#[test]
fn u1_the_tour_flag_is_saved_on_its_own_even_during_an_install_and_a_config_save_keeps_it() {
    let (_root, state) = owned_profile();
    state.save().unwrap();
    let held = state.operation.try_lock().unwrap();
    assert!(set_tour_completed_inner(&state, true).unwrap().tour_completed, "not refused while an install runs");
    drop(held);
    // A Settings page loaded before the tour ended still says false.
    let mut stale = state.snapshot().unwrap().config;
    stale.tour_completed = false;
    assert!(save_config_inner(&state, stale).unwrap().tour_completed);
    assert!(state.snapshot().unwrap().config.tour_completed);
    assert!(!set_tour_completed_inner(&state, false).unwrap().tour_completed, "the flag can be cleared on purpose");
}

#[test]
fn aurora_settings_cannot_consume_or_restore_an_update_tour() {
    let (_root, state) = owned_profile();
    state.update(|data| {
        data.config.tour_completed = true;
        data.config.tour_version = Some("0.7".into());
        Ok(())
    }).unwrap();
    let stale = state.snapshot().unwrap().config;
    let mut imported = stale.clone();
    imported.tour_version = Some("0.8".into());
    assert_eq!(save_config_inner(&state, imported).unwrap().tour_version.as_deref(), Some("0.7"));
    let done = set_tour_completed_inner(&state, true).unwrap();
    assert_eq!(done.tour_version.as_deref(), Some("0.8"));
    assert_eq!(save_config_inner(&state, stale).unwrap().tour_version, done.tour_version);
    assert_eq!(set_tour_completed_inner(&state, false).unwrap().tour_version, None);
}

#[test]
fn changing_the_game_folder_list_to_a_nested_or_data_folder_is_refused() {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let data = holder.path().join("data");
    let game = holder.path().join("game");
    std::fs::create_dir_all(game.join("versions")).unwrap();
    let mut config = Config {
        game_directory: game.to_string_lossy().into_owned(),
        ..Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        data.clone(),
        Persisted { config: config.clone(), ..Default::default() },
        crate::storage::test_client(),
    );
    for (candidate, code) in [
        (data.join("game"), "gameFolder.dataDirectory"),
        (game.join("nested"), "gameFolder.nested"),
    ] {
        let mut next = config.clone();
        next.game_folders.push(crate::models::GameFolder {
            path: candidate.to_string_lossy().into_owned(),
            label: String::new(),
            active: false,
            ..Default::default()
        });
        next.game_directory = candidate.to_string_lossy().into_owned();
        let error = crate::errors::expected(save_config_inner(&state, next).unwrap_err());
        assert_eq!(error.code, code, "{}", candidate.display());
    }
    assert_eq!(
        state.snapshot().unwrap().config.game_directory,
        game.to_string_lossy().as_ref(),
        "nothing invalid was saved"
    );
}

#[test]
fn config_save_rejects_java_inheritance_from_a_tls_proxy() {
    let (root, state) = owned_profile();
    state.save().unwrap();
    let state_file = root.path().join("state.json");
    let before = fs::read(&state_file).unwrap();
    let mut candidate = serde_json::to_value(state.snapshot().unwrap().config).unwrap();
    for (field, value) in [
        ("proxyMode", serde_json::json!("custom")),
        ("proxyScheme", serde_json::json!("https")),
        ("proxyHost", serde_json::json!("proxy.example.invalid")),
        ("proxyPort", serde_json::json!(8443)),
        ("gameProxyMode", serde_json::json!("launcher")),
    ] {
        candidate[field] = value;
    }
    let rejected = save_config_inner(&state, serde_json::from_value(candidate.clone()).unwrap()).unwrap_err();
    assert_eq!(crate::errors::expected(rejected).code, "proxy.tlsInheritance");
    assert_eq!(fs::read(&state_file).unwrap(), before);
    candidate["gameProxyMode"] = serde_json::json!("off");
    let saved = save_config_inner(&state, serde_json::from_value(candidate).unwrap()).unwrap();
    let saved = serde_json::to_value(saved).unwrap();
    assert_eq!(saved["proxyScheme"], "https");
    assert_eq!(saved["gameProxyMode"], "off");
    let saved_bytes = fs::read(&state_file).unwrap();
    let mut inactive = saved;
    inactive["proxyMode"] = serde_json::json!("none");
    inactive["proxyHost"] = serde_json::json!("fixture-user:fixture-password@proxy.example.invalid");
    let rejected = save_config_inner(&state, serde_json::from_value(inactive).unwrap()).unwrap_err();
    assert_eq!(crate::errors::expected(rejected).code, "proxy.invalidHost");
    assert_eq!(fs::read(&state_file).unwrap(), saved_bytes);
}

fn owned_profile() -> (crate::staging::StagingDirectory, LauncherState) {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(format!("settings-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let config = Config {
        game_directory: root
            .path()
            .join("isolated-game")
            .to_string_lossy()
            .into_owned(),
        download_limit_kib: 128,
        max_memory_mb: 16384,
        ..Config::default()
    };
    let state = LauncherState::test_fixture(
        root.path().to_path_buf(),
        Persisted {
            config,
            ..Persisted::default()
        },
        crate::storage::test_client(),
    );
    state.control.set_limit(128);
    (root, state)
}

#[test]
fn aurora_weather_survives_stale_settings_and_rejects_unknown_modes() {
    let (_root, state) = owned_profile();
    let stale = state.snapshot().unwrap().config;
    assert_eq!(stale.world_weather, "clouds");
    let patch = |value: &str| serde_json::from_value(json!({"worldWeather": value})).unwrap();
    for mode in crate::weather::KINDS.into_iter().chain(["local"]) {
        let saved = save_appearance_config_inner(&state, patch(mode)).unwrap();
        assert_eq!(saved.world_weather, mode);
    }
    assert!(save_appearance_config_inner(&state, patch("other")).is_err());
    assert_eq!(state.snapshot().unwrap().config.world_weather, "local");
    let saved = save_approved_config_with_scope(&state, stale, None, true).unwrap();
    assert_eq!(saved.world_weather, "local");
}

#[test]
fn a_weather_place_is_kept_until_the_patch_names_another_and_never_leaves_in_a_preset() {
    let (root, state) = owned_profile();
    let save = |patch: serde_json::Value| save_appearance_config_inner(&state, serde_json::from_value(patch).unwrap());
    let aurora = json!({"name": "Aurora", "latitude": 39.7, "longitude": -104.8});
    let kept = save(json!({"weatherPlace": aurora})).unwrap().weather_place.unwrap();
    assert_eq!((kept.name.as_str(), kept.latitude), ("Aurora", 39.7));
    assert!(save(json!({"theme": "dark"})).unwrap().weather_place.is_some());
    assert!(save(json!({"weatherPlace": {"name": "Aurora", "latitude": 95.0, "longitude": 0.0}})).is_err());
    let preset = root.path().join("preset.json");
    crate::appearance::export_launcher_config_inner(&state, preset.display().to_string()).unwrap();
    assert!(!std::fs::read_to_string(&preset).unwrap().contains("Aurora"));
    assert!(save(json!({"weatherPlace": null})).unwrap().weather_place.is_none());
}

#[test]
fn appearance_patch_saves_while_launch_is_preparing_and_keeps_runtime_fields() {
    let (root, state) = owned_profile();
    let lock = state.operation.try_lock().unwrap();
    let patch = serde_json::from_value(json!({
        "theme": "dark", "language": "en-US", "defaultSkin": "alex", "notificationsEnabled": false
    }))
    .unwrap();
    let saved = save_appearance_config_inner(&state, patch).unwrap();
    assert_eq!(
        (
            saved.theme.as_str(),
            saved.language.as_str(),
            saved.default_skin.as_str()
        ),
        ("dark", "en-US", "alex")
    );
    assert_eq!(
        (
            saved.max_memory_mb,
            saved.download_limit_kib,
            state.control.limit_for_test()
        ),
        (16384, 128, 128)
    );
    let persisted: Persisted =
        serde_json::from_slice(&fs::read(root.path().join("state.json")).unwrap()).unwrap();
    assert_eq!(persisted.config.language, "en-US");
    assert_eq!(persisted.config.saved_config()["notificationsEnabled"], false);
    assert_eq!(persisted.config.max_memory_mb, 16384);
    let mut next = saved;
    next.max_memory_mb = 4096;
    assert!(save_config_inner(&state, next).is_err());
    drop(lock);
}

#[test]
fn appearance_patch_does_not_revalidate_or_overwrite_unrelated_legacy_fields() {
    let (_root, state) = owned_profile();
    state
        .update(|data| {
            data.config.world_scene = "legacy-setting".into();
            data.config.accent_color = "legacy-color".into();
            Ok(())
        })
        .unwrap();
    let patch = serde_json::from_value(json!({"language":"en-US"})).unwrap();
    let saved = save_appearance_config_inner(&state, patch).unwrap();
    assert_eq!(saved.world_scene, "legacy-setting");
    assert_eq!(saved.accent_color, "legacy-color");
    assert_eq!(saved.language, "en-US");
}

fn custom_proxy(config: &mut Config, scheme: &str, host: &str) {
    config.proxy_mode = "custom".into();
    config.proxy_scheme = scheme.into();
    config.proxy_host = host.into();
    config.proxy_port = 8080;
}

#[test]
fn c7_switching_to_https_is_refused_while_an_instance_inherits_the_proxy() {
    let (_root, state) = owned_profile();
    state.update(|data| {
        custom_proxy(&mut data.config, "http", "proxy.example.invalid");
        data.instances.push(crate::models::Instance {
            id: "inherits".into(), name: "Inheriting pack".into(),
            game_proxy_mode: Some("launcher".into()), ..Default::default()
        });
        Ok(())
    }).unwrap();
    let current = state.snapshot().unwrap().config;
    let mut tls = current.clone();
    custom_proxy(&mut tls, "https", "proxy.example.invalid");
    let before = serde_json::to_value(&state.snapshot().unwrap().config).unwrap();
    assert_eq!(save_approved_config(&state, tls.clone(), Some(&current)).unwrap_err(), "proxy.tlsInheritance");
    assert_eq!(serde_json::to_value(&state.snapshot().unwrap().config).unwrap(), before);
    let named = reject_inherited_tls(&tls, &state.snapshot().unwrap().instances).unwrap_err();
    assert_eq!(named.code, "proxy.tlsInheritanceInstances");
    assert_eq!(named.params["instances"], "Inheriting pack");
    // Without inheriting instances the https:// proxy saves for the launcher itself.
    state.update(|data| { data.instances.clear(); Ok(()) }).unwrap();
    assert_eq!(save_approved_config(&state, tls, Some(&current)).unwrap().proxy_scheme, "https");
}

#[test]
fn c7_abandoning_a_proxy_address_deletes_its_credentials() {
    let (_root, state) = owned_profile();
    let key = |host: &str| format!("download-proxy-credentials:http://{host}:8080");
    let stored = |host: &str| crate::secrets::load_service_secret(&state.data_dir, &key(host)).unwrap().is_some();
    let mut a = state.snapshot().unwrap().config;
    custom_proxy(&mut a, "http", "a.example.invalid");
    let saved = save_approved_config(&state, a.clone(), None).unwrap();
    crate::secrets::save_service_secret(&state.data_dir, &key("a.example.invalid"), "{\"username\":\"u\",\"password\":\"p\"}").unwrap();
    // Off keeps the address as a draft, so the credentials stay.
    let mut off = saved.clone();
    off.proxy_mode = "none".into();
    let saved = save_approved_config(&state, off, Some(&saved)).unwrap();
    assert!(stored("a.example.invalid"));
    let mut b = saved.clone();
    custom_proxy(&mut b, "http", "b.example.invalid");
    save_approved_config(&state, b, Some(&saved)).unwrap();
    assert!(!stored("a.example.invalid"), "A's credentials must not survive the switch to B");
}

#[test]
fn c5_u0880_config_saves_reject_new_heap_flags_and_bad_minimums_without_writing() {
    let (_root, state) = owned_profile();
    state.update(|data| {
        data.config.jvm_arguments = "-Xmx2G".into();
        data.config.memory_mode = "manual".into();
        Ok(())
    }).unwrap();
    let legacy = state.snapshot().unwrap().config;
    // A legacy heap flag never blocks an unrelated save.
    let mut unrelated = legacy.clone();
    unrelated.download_limit_kib = 256;
    assert_eq!(save_approved_config(&state, unrelated, Some(&legacy)).unwrap().download_limit_kib, 256);
    let current = state.snapshot().unwrap().config;
    let rejected = |candidate: Config, approved: &Config| {
        let before = state.snapshot().unwrap().config;
        let error = save_approved_config(&state, candidate, Some(approved)).unwrap_err();
        let after = state.snapshot().unwrap().config;
        assert_eq!(serde_json::to_value(&before).unwrap(), serde_json::to_value(&after).unwrap(), "{error}");
        error
    };
    for arguments in ["-Xmx2G -XX:+UseZGC", "-Xms1G", "-XX:MaxHeapSize=1g"] {
        let mut changed = current.clone();
        changed.jvm_arguments = arguments.into();
        let error = rejected(changed, &current);
        assert_eq!(crate::errors::expected(error).code, "config.heapArguments", "{arguments}");
    }
    let mut too_small = current.clone();
    too_small.max_memory_mb = 2048;
    too_small.min_memory_mb = Some(4096);
    assert_eq!(crate::errors::expected(rejected(too_small, &current)).code, "config.minMemoryAboveMax");
    // A stale JVM snapshot cannot silently restore old arguments.
    state.update(|data| { data.config.jvm_arguments = "-XX:+UseG1GC".into(); Ok(()) }).unwrap();
    assert_eq!(rejected(current.clone(), &current), crate::errors::STORAGE_STATE_CHANGED);
}

#[test]
fn r4_nonvisual_save_keeps_the_latest_independently_saved_appearance() {
    let (_root, state) = owned_profile();
    let previous = state.snapshot().unwrap().config;
    let mut pending = previous.clone();
    pending.max_memory_mb = 4096;
    let patch = serde_json::from_value(json!({"theme":"light", "defaultSkin":"alex"})).unwrap();
    save_appearance_config_inner(&state, patch).unwrap();
    let saved = save_approved_config_with_scope(&state, pending.clone(), Some(&previous), true).unwrap();
    assert_eq!((saved.theme.as_str(), saved.default_skin.as_str(), saved.max_memory_mb), ("light", "alex", 4096));

    let after = state.snapshot().unwrap().config;
    state.update(|data| {
        data.config.custom_background = Some("synthetic-background.png".into());
        Ok(())
    }).unwrap();
    pending.max_memory_mb = 2048;
    let saved = save_approved_config_with_scope(&state, pending.clone(), Some(&after), true).unwrap();
    assert_eq!(saved.custom_background.as_deref(), Some("synthetic-background.png"));
    assert_eq!(saved.max_memory_mb, 2048);
    state.update(|data| {
        data.config.game_directory = std::env::current_dir().unwrap().join("another-game").display().to_string();
        Ok(())
    }).unwrap();
    assert!(save_approved_config_with_scope(&state, pending, Some(&after), true).is_err());
}

#[test]
fn noop_or_invalid_patch_does_not_write_and_rejects_nonvisual_fields() {
    let (root, state) = owned_profile();
    let file = root.path().join("state.json");
    assert!(serde_json::from_value::<AppearancePatch>(
        json!({"theme":"light","maxMemoryMb":4096})
    )
    .is_err());
    assert!(
        serde_json::from_value::<AppearancePatch>(json!({"customBackground":null})).is_err()
    );
    assert!(save_appearance_config_inner(&state, AppearancePatch::default()).is_ok());
    assert!(!file.exists());
    for patch in [
        json!({"theme":"future"}),
        json!({"language":"xx-XX"}),
        json!({"accentColor":"bad"}),
        json!({"effects":"future"}),
        json!({"worldScene":"future"}),
        json!({"worldMaterial":"future"}),
        json!({"defaultSkin":"future"}),
    ] {
        assert!(
            save_appearance_config_inner(&state, serde_json::from_value(patch).unwrap())
                .is_err()
        );
    }
    assert!(!file.exists());
    assert_eq!(state.snapshot().unwrap().config.theme, "system");
}

#[test]
fn generated_folder_fallbacks_also_obey_typed_name_rules() {
    let (_holder, root, _) = version_fixture();
    for name in [
        unique_version_folder_name(&root, "con", "Pack;Old"),
        default_instance_name(&root, "Pack;Old", "vanilla"),
    ] {
        assert!(validate_version_folder_name(&name).is_ok(), "{name}");
    }
    for stem in [format!("{}ab", "材".repeat(51)), "a".repeat(64)] {
        fs::create_dir_all(root.join("versions").join(&stem)).unwrap();
        let name = unique_version_folder_name(&root, &stem, "unused");
        assert!(name.ends_with("-2") && validate_version_folder_name(&name).is_ok(), "{name}");
    }
}

#[test]
fn folder_name_validation_includes_the_profile_extension() {
    assert!(validate_version_folder_name(&"材".repeat(52)).is_err());
    assert!(validate_version_folder_name(&format!("{}-2", "材".repeat(51))).is_ok());
}

#[test]
fn profile_replacement_accepts_a_full_length_utf8_name() {
    let (_holder, root, _) = version_fixture();
    let folder = format!("{}-2", "材".repeat(51));
    let directory = root.join("versions").join(&folder);
    fs::create_dir_all(&directory).unwrap();
    let profile = directory.join(format!("{folder}.json"));
    fs::write(&profile, b"old").unwrap();
    replace_profile_bytes(&directory, &folder, b"new").unwrap();
    assert_eq!(fs::read(profile).unwrap(), b"new");
}

#[test]
fn an_installed_profile_promotes_to_a_named_instance_folder() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "fabric-loader-0.16.9-1.21.1", false, json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" },
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
    }));
    let instance = create_instance_from_version_inner(
        &state,
        Some("My Fabric World".into()),
        "fabric-loader-0.16.9-1.21.1".into(),
    )
    .unwrap();
    assert_eq!(instance.kind, "version");
    assert_eq!(instance.version_id, "My Fabric World");
    assert!(instance.isolated);
    assert_eq!(instance.loader, "fabric");
    assert_eq!(instance.loader_version, "0.16.9");
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/My Fabric World/My Fabric World.json")).unwrap(),
    ).unwrap();
    assert_eq!(profile["id"], "My Fabric World");
    assert_eq!(profile["inheritsFrom"], "1.21.1");
    assert_eq!(profile["libraries"][0]["name"], "net.fabricmc:fabric-loader:0.16.9");
    assert!(crate::instance_records::profile_is_owned(
        &state.snapshot().unwrap(),
        &root.join("versions/My Fabric World/My Fabric World.json")
    ));
    assert_eq!(
        crate::errors::expected(
            create_instance_from_version_inner(
                &state,
                Some("My Fabric World".into()),
                "fabric-loader-0.16.9-1.21.1".into(),
            )
            .unwrap_err()
        )
        .code,
        "instance.folderNameTaken"
    );
}

#[test]
fn the_default_vanilla_name_registers_the_installed_version_folder() {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(&root).unwrap();
    let config = Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..Config::default()
    };
    let state = std::sync::Arc::new(LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    ));
    let game = root.clone();
    let install = async move {
        // What minecraft::install does for a version that was not installed.
        write_test_version(&game, "1.21.1", true, json!({
            "id": "1.21.1", "type": "release",
            "mainClass": "net.minecraft.client.main.Main"
        }));
        Ok::<_, String>(("1.21.1".into(), "1.21.1".into(), String::new()))
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let instance = runtime
        .block_on(create_game_instance_with(
            &state,
            None,
            "1.21.1".into(),
            "vanilla".into(),
            install,
        ))
        .expect("the default name must not fail after the download");
    assert_eq!(instance.version_id, "1.21.1");
    assert_eq!(instance.kind, "version");
    assert_eq!(instance.loader, "vanilla");
    assert!(!root.join("versions/1.21.1-2").exists(), "no duplicate folder");
    assert!(root.join("versions/1.21.1/1.21.1.json").is_file());
    let profile: Value =
        serde_json::from_slice(&std::fs::read(root.join("versions/1.21.1/1.21.1.json")).unwrap())
            .unwrap();
    assert_eq!(profile["id"], "1.21.1", "the official profile is not rewritten");
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn a_failed_create_is_not_offered_as_a_vanilla_install_retry() {
    let (_holder, root, state) = version_fixture();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime
        .block_on(create_game_instance_with(
            &state,
            Some("Survival".into()),
            "1.21.1".into(),
            "fabric".into(),
            async { Err::<(String, String, String), String>("Fabric 加载器下载失败".into()) },
        ))
        .unwrap_err();
    assert_eq!(error, "Fabric 加载器下载失败");
    let jobs = state.control.list();
    assert_eq!(jobs.len(), 1);
    let row = &jobs[0];
    assert_eq!((row.kind.as_str(), row.status.as_str()), ("instance-create", "failed"));
    assert_eq!(row.label, "创建实例 Survival");
    assert!(row.retry.is_none(), "no retry payload is recorded");
    assert!(!row.retryable, "the history offers no retry");
    let refused = state.control.queue_retry(&row.id).unwrap_err();
    assert_eq!(expected(refused).code, "download.retryUnsupported");
    assert_eq!(state.control.list().len(), 1, "nothing was queued");
    assert!(!root.join("versions/Survival").exists());
    assert!(state.snapshot().unwrap().instances.is_empty());
}

#[test]
fn a_forge_build_without_an_installer_is_refused_before_the_vanilla_download() {
    let (_holder, root, state) = version_fixture();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime
        .block_on(create_game_instance_with(
            &state,
            Some("Survival".into()),
            "1.4.7".into(),
            "forge".into(),
            async { panic!("nothing may be installed") },
        ))
        .unwrap_err();
    assert_eq!(expected(error).code, "loader.buildUnsupported");
    assert!(state.control.list().is_empty(), "no failed task is left in the history");
    assert!(!root.join("versions/Survival").exists());
}

#[test]
fn a_name_that_is_another_official_version_is_refused_before_installing() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(&root).unwrap();
    let config = Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..Config::default()
    };
    let state = std::sync::Arc::new(LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    ));
    let sha1 = "a".repeat(40);
    let manifest = json!({
        "latest": { "release": "1.21.1", "snapshot": "1.21.1" },
        "versions": [
            { "id": "1.21.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/a/1.21.1.json", "sha1": sha1 },
            { "id": "1.20.1", "type": "release", "url": "https://piston-meta.mojang.com/v1/packages/b/1.20.1.json", "sha1": "b".repeat(40) }
        ]
    });
    std::fs::write(
        state.data_dir.join("version-manifest-mojang.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let installed = std::sync::Arc::new(AtomicBool::new(false));
    let flag = installed.clone();
    let install = async move {
        flag.store(true, Ordering::SeqCst);
        Ok::<_, String>(("1.21.1".into(), "1.21.1".into(), String::new()))
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime
        .block_on(create_game_instance_with(
            &state,
            Some("1.20.1".into()),
            "1.21.1".into(),
            "vanilla".into(),
            install,
        ))
        .unwrap_err();
    assert_eq!(
        crate::errors::expected(error).code,
        "instance.officialVersionName"
    );
    assert!(!installed.load(Ordering::SeqCst), "nothing was downloaded");
    assert!(state.snapshot().unwrap().instances.is_empty());
}

#[test]
fn failed_config_persistence_never_publishes_download_limit() {
    let (root, state) = owned_profile();
    let file = root.path().join("state.json");
    fs::create_dir(&file).unwrap(); // A non-file fails the current-state check before writing or renaming.
    let mut draft = state.snapshot().unwrap().config;
    draft.download_limit_kib = 1024;
    draft.download_concurrency = 3;
    assert!(save_config_inner(&state, draft.clone()).is_err());
    assert_eq!(state.snapshot().unwrap().config.download_limit_kib, 128);
    assert_eq!(state.control.limit_for_test(), 128);
    assert_eq!(state.control.connections().limit(), 8, "the connection limit follows only a saved setting");
    fs::remove_dir(&file).unwrap();
    save_config_inner(&state, draft).unwrap();
    let saved: Persisted = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
    assert_eq!(saved.config.download_limit_kib, 1024);
    assert_eq!(state.control.limit_for_test(), 1024);
    assert_eq!(state.control.connections().limit(), 3, "a saved concurrency limits the connections at once");
}

/// A temporary game folder with an installed vanilla base.
fn version_fixture() -> (crate::staging::StagingDirectory, PathBuf, std::sync::Arc<LauncherState>) {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/version-model-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    std::fs::create_dir_all(&root).unwrap();
    write_test_version(&root, "1.21.1", true, json!({
        "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main"
    }));
    let mut config = Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    );
    (holder, root, std::sync::Arc::new(state))
}

fn write_test_version(root: &Path, id: &str, jar: bool, metadata: Value) {
    let directory = root.join("versions").join(id);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(format!("{id}.json")), metadata.to_string()).unwrap();
    if jar {
        std::fs::write(directory.join(format!("{id}.jar")), b"client jar").unwrap();
    }
}

fn read_test_profile(root: &Path, id: &str) -> Value {
    serde_json::from_slice(&std::fs::read(root.join(format!("versions/{id}/{id}.json"))).unwrap()).unwrap()
}

#[test]
fn game_folder_availability_skips_unc_without_probing() {
    let (called, calls) = std::sync::mpsc::channel();
    crate::game_folders::FOLDER_PROBE.set(Some(Box::new(move |_| {
        let _ = called.send(());
        Err(std::io::ErrorKind::NotFound.into())
    })));
    let config = Config {
        game_folders: vec![GameFolder { path: r"\\server\share\game".into(), ..Default::default() }],
        ..Default::default()
    }.with_folder_availability();
    assert!(config.game_folders[0].available);
    assert_eq!(
        calls.recv_timeout(std::time::Duration::from_millis(250)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
    );
}

#[test]
fn game_folder_availability_only_missing_errors_disconnect() {
    use std::io::{Error, ErrorKind};
    let (_holder, _, state) = version_fixture();
    let mut config = state.snapshot().unwrap().config;
    config.game_folders.retain(|folder| folder.active);
    for (error, available) in [
        (Error::from(ErrorKind::NotFound), false),
        #[cfg(windows)]
        (Error::from_raw_os_error(3), false),
        #[cfg(windows)]
        (Error::from_raw_os_error(15), false),
        #[cfg(windows)]
        (Error::from_raw_os_error(21), false),
        (Error::from(ErrorKind::PermissionDenied), true),
        (Error::from(ErrorKind::TimedOut), true),
    ] {
        let reason = error.to_string();
        crate::game_folders::FOLDER_PROBE.set(Some(Box::new(move |_| Err(error))));
        assert_eq!(config.clone().with_folder_availability().game_folders[0].available, available, "{reason}");
    }
}

/// A folder link; removing its target acts like unplugging a drive.
#[cfg(windows)]
fn mount_folder(link: &Path, target: &Path) {
    let text = |path: &Path| path.to_string_lossy().replace('/', "\\");
    let created = std::process::Command::new("cmd").args(["/D", "/C", "mklink", "/J", &text(link), &text(target)])
        .stdout(std::process::Stdio::null()).status().unwrap();
    assert!(created.success(), "mklink /J failed");
}

#[test]
fn a_game_folder_that_was_never_created_is_empty_not_disconnected() {
    let (holder, ..) = version_fixture();
    let available = |path: &Path| Config {
        game_folders: vec![GameFolder { path: path.display().to_string(), ..Default::default() }],
        ..Default::default()
    }.with_folder_availability().game_folders[0].available;
    assert!(available(&holder.path().join("AppData/.minecraft")));
    #[cfg(windows)]
    {
        let letter = (b'D'..=b'Z').rev().map(char::from)
            .find(|letter| !Path::new(&format!("{letter}:\\")).exists())
            .expect("a free drive letter");
        assert!(!available(Path::new(&format!("{letter}:\\games\\.minecraft"))));

        // A folder link whose target is gone is a drive that is away.
        let target = holder.path().join("mounted");
        let link = holder.path().join("link");
        std::fs::create_dir_all(&target).unwrap();
        mount_folder(&link, &target);
        assert!(available(&link.join(".minecraft")));
        std::fs::remove_dir_all(&target).unwrap();
        assert!(!available(&link.join(".minecraft")));
        std::fs::remove_dir(&link).unwrap();
    }
}

#[test]
fn several_slow_game_folders_share_one_wait() {
    let slow = |_: &Path| {
        std::thread::sleep(std::time::Duration::from_secs(2));
        Err(std::io::ErrorKind::NotFound.into())
    };
    let folders: Vec<String> = (0..4).map(|index| format!("C:\\slow-{index}")).collect();
    let started = std::time::Instant::now();
    assert_eq!(crate::game_folders::disconnected_folders(&folders, slow), [false; 4]);
    assert!(started.elapsed() < std::time::Duration::from_millis(700), "{:?}", started.elapsed());
}

#[test]
fn a_game_folder_deleted_from_a_connected_drive_still_explains_a_refused_launch() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let instance = &state.snapshot().unwrap().instances[0];
    let task = state.control.reserve_launch(&instance.version_id, Some(instance.id.clone())).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    let error = tokio::runtime::Runtime::new().unwrap().block_on(crate::game_launch::with_launch_preparation(
        &state, &task, &instance.version_id, Some(&instance.id), |_| async { Ok(()) },
    )).unwrap_err();
    let error = crate::errors::expected(error);
    assert_eq!((error.code.as_str(), &error.params["reason"]), ("gameFolder.unavailable", &serde_json::json!("driveMissing")));
}

fn stall_folder_probe() -> std::sync::mpsc::Sender<()> {
    let (release, wait) = std::sync::mpsc::channel();
    crate::game_folders::FOLDER_PROBE.set(Some(Box::new(move |_| {
        let _ = wait.recv_timeout(std::time::Duration::from_millis(500));
        Err(std::io::ErrorKind::NotFound.into())
    })));
    release
}

#[test]
fn game_folder_availability_timeout_keeps_counts_available() {
    let (_holder, _, state) = version_fixture();
    state.update(|data| {
        data.config.game_folders.retain(|folder| folder.active);
        Ok(())
    }).unwrap();
    let _release = stall_folder_probe();
    let counts = list_game_folder_counts_inner(&state).unwrap();
    assert!(counts[0].available);
}

#[test]
fn game_folder_availability_timeout_does_not_skip_scan() {
    let (_holder, _, state) = version_fixture();
    let _release = stall_folder_probe();
    let report = crate::instance_scan::sync_version_instances_reporting(&state).unwrap();
    assert!(crate::game_folders::FOLDER_PROBE.take().is_some(), "scanning must not probe availability");
    assert!(report.active_versions.iter().any(|version| version.id == "1.21.1"));
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn game_folder_availability_timeout_allows_launch_preparation() {
    let (_holder, _, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let instance = &state.snapshot().unwrap().instances[0];
    let task = state.control.reserve_launch(&instance.version_id, Some(instance.id.clone())).unwrap();
    let _release = stall_folder_probe();
    tokio::runtime::Runtime::new().unwrap().block_on(crate::game_launch::with_launch_preparation(
        &state, &task, &instance.version_id, Some(&instance.id), |_| async { Ok(()) },
    )).unwrap();
}

#[test]
fn game_folder_availability_timeout_does_not_skip_cleanup() {
    let (_holder, root, state) = version_fixture();
    let version = root.join("versions/1.21.1");
    let token = uuid::Uuid::new_v4();
    let world = version.join("saves").join(format!(".voxelight-world-{token}"));
    let backup = version.join(format!("1.21.1.json.backup-{token}"));
    let pack = root.join(crate::pack_staging::PACK_STAGING_DIRECTORY).join(format!(".copy-{token}"));
    for path in [&world, &pack] {
        fs::create_dir_all(path).unwrap();
        crate::staging::make_directory_old(path);
    }
    fs::write(&backup, b"old profile").unwrap();
    let sweep = |cleanup: fn(&LauncherState), target: &Path| {
        let _release = stall_folder_probe();
        cleanup(&state);
        assert!(crate::game_folders::FOLDER_PROBE.take().is_some(), "cleanup must not probe availability");
        assert!(!target.exists(), "{}", target.display());
    };
    sweep(cleanup_stale_world_copies, &world);
    sweep(cleanup_stale_profile_backups, &backup);
    sweep(crate::pack_cleanup::cleanup_stale_pack_staging, &pack);
    let kept = state.data_dir.join(PROFILE_BACKUP_FOLDER).join(format!("1.21.1-{token}.json"));
    assert_eq!(fs::read(kept).unwrap(), b"old profile");
}

#[test]
fn game_folder_availability_is_independent_of_scan_success() {
    let (holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    fs::rename(&root, holder.path().join("parked")).unwrap();
    fs::write(&root, b"not a directory").unwrap();
    let listing = tokio::runtime::Runtime::new().unwrap().block_on(bootstrap_inner(&state)).unwrap();
    let active = listing["config"]["gameFolders"].as_array().unwrap().iter()
        .find(|entry| entry["active"] == true).unwrap();
    assert_eq!(active["available"], true);
    assert_eq!(listing["instances"].as_array().unwrap().len(), 1);
    assert!(listing["installedVersions"].as_array().unwrap().is_empty());
}

#[cfg(windows)]
#[test]
fn game_folder_availability_is_live_and_never_saved() {
    let (holder, root, state) = version_fixture();
    let drive = holder.path().join("drive");
    std::fs::rename(&root, &drive).unwrap();
    mount_folder(&root, &drive);
    let second = holder.path().join("second");
    state.update(|data| {
        data.config.game_folders.retain(|folder| folder.active);
        data.config.game_folders.push(GameFolder {
            path: second.to_string_lossy().into_owned(),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let check = |available: [bool; 2]| {
        let listing = runtime.block_on(bootstrap_inner(&state)).unwrap();
        let counts = serde_json::to_value(list_game_folder_counts_inner(&state).unwrap()).unwrap();
        for (index, expected) in available.into_iter().enumerate() {
            assert_eq!(listing["config"]["gameFolders"][index]["available"], expected);
            assert_eq!(counts[index]["available"], expected);
        }
        assert_eq!(listing["instances"].as_array().unwrap().len(), usize::from(available[0]));
        let snapshot = state.snapshot().unwrap();
        assert_eq!(snapshot.instances.len(), 1);
        assert!(snapshot.instances[0].folder_missing_since.is_none());
        if !available[0] {
            let instance = &snapshot.instances[0];
            let task = state.control.reserve_launch(&instance.version_id, Some(instance.id.clone())).unwrap();
            let error = runtime.block_on(crate::game_launch::with_launch_preparation(
                &state, &task, &instance.version_id, Some(&instance.id), |_| async { Ok(()) },
            )).unwrap_err();
            assert_eq!(crate::errors::expected(error).params["reason"], "driveMissing");
        }
        let saved = serde_json::to_value(&snapshot).unwrap();
        assert!(saved["config"]["gameFolders"][0].get("available").is_none());
    };
    check([true, true]);
    let unplugged = holder.path().join("unplugged");
    std::fs::rename(&drive, &unplugged).unwrap();
    check([false, true]);
    std::fs::rename(&unplugged, &drive).unwrap();
    check([true, true]);
    std::fs::remove_dir(&root).unwrap();
}

#[test]
fn game_folder_counts_cover_each_folder_and_legacy_records_only_join_the_open_one() {
    let (holder, root, state) = version_fixture();
    let second = holder.path().join("second-game");
    std::fs::create_dir_all(&second).unwrap();
    write_test_version(&second, "1.20.1", true, json!({
        "id": "1.20.1", "type": "release", "mainClass": "net.minecraft.client.main.Main"
    }));
    state
        .update(|data| {
            data.config.game_folders = vec![GameFolder {
                path: root.to_string_lossy().into_owned(),
                label: String::new(),
                active: true,
                ..Default::default()
            }, GameFolder {
                path: second.to_string_lossy().into_owned(),
                label: "Second".into(),
                active: false,
                ..Default::default()
            }];
            Ok(())
        })
        .unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    state
        .update(|data| {
            data.instances.push(Instance {
                id: "legacy-open".into(),
                name: "Legacy".into(),
                version_id: "1.21.1".into(),
                game_directory: root.join("legacy").to_string_lossy().into_owned(),
                game_folder: String::new(),
                ..Instance::default()
            });
            data.instances.push(Instance {
                id: "hidden-open".into(),
                name: "Hidden".into(),
                version_id: "1.21.1".into(),
                game_directory: root.join("hidden").to_string_lossy().into_owned(),
                game_folder: root.to_string_lossy().into_owned(),
                hidden: true,
                ..Instance::default()
            });
            Ok(())
        })
        .unwrap();
    let counts = list_game_folder_counts_inner(state.as_ref()).unwrap();
    assert_eq!(counts.len(), 2);
    assert_eq!(counts[0].path, root.to_string_lossy().as_ref());
    assert_eq!(counts[0].instances, 2, "the scanned instance plus the legacy one");
    assert_eq!(counts[1].path, second.to_string_lossy().as_ref());
    assert_eq!(counts[1].instances, 1);
}

#[test]
fn removing_folder_settings_deletes_only_voxelight_files_and_records() {
    let (holder, root, state) = version_fixture();
    let second = holder.path().join("second-game");
    std::fs::create_dir_all(&second).unwrap();
    write_test_version(&second, "1.20.1", true, json!({
        "id": "1.20.1", "type": "release", "mainClass": "net.minecraft.client.main.Main"
    }));
    state
        .update(|data| {
            data.config.game_folders = vec![GameFolder {
                path: root.to_string_lossy().into_owned(),
                label: String::new(),
                active: true,
                ..Default::default()
            }, GameFolder {
                path: second.to_string_lossy().into_owned(),
                label: "Second".into(),
                active: false,
                ..Default::default()
            }];
            Ok(())
        })
        .unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    let root_path = root.to_string_lossy().into_owned();
    let second_path = second.to_string_lossy().into_owned();
    let open_instance = snapshot
        .instances
        .iter()
        .find(|instance| crate::models::same_game_folder_path(&instance.game_folder, &root_path))
        .unwrap()
        .clone();
    let second_instance = snapshot
        .instances
        .iter()
        .find(|instance| crate::models::same_game_folder_path(&instance.game_folder, &second_path))
        .unwrap()
        .clone();

    let pack_icon = root
        .join("versions/1.21.1")
        .join(GAME_FOLDER_SETTINGS_DIRECTORY);
    std::fs::create_dir_all(&pack_icon).unwrap();
    std::fs::write(pack_icon.join("icon.png"), b"voxelight icon").unwrap();
    std::fs::write(pack_icon.join("not-ours.txt"), b"user file").unwrap();
    let profile = root.join("versions/1.21.1/1.21.1.json");
    assert!(profile.is_file(), "the game profile is not a setting");

    let icons = state.data_dir.join("instance-icons");
    std::fs::create_dir_all(&icons).unwrap();
    let custom = icons.join("open.ico");
    let other_custom = icons.join("second.ico");
    std::fs::write(&custom, b"open icon").unwrap();
    std::fs::write(&other_custom, b"second icon").unwrap();
    state
        .update(|data| {
            for instance in &mut data.instances {
                instance.icon_path = Some(
                    (if instance.id == open_instance.id { &custom } else { &other_custom })
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            Ok(())
        })
        .unwrap();

    let result = remove_game_folder_settings_inner(&state, &root.to_string_lossy(), None).unwrap();
    assert!(result["instances"].as_u64().unwrap_or(0) >= 1);
    let deleted = result["deleted"].as_array().unwrap();
    assert!(deleted.iter().any(|path| path.as_str().unwrap().ends_with("icon.png")));
    assert!(deleted.iter().any(|path| path.as_str().unwrap().ends_with("open.ico")));
    assert!(!pack_icon.join("icon.png").exists());
    assert!(pack_icon.join("not-ours.txt").is_file(), "only Voxelight's files are deleted");
    assert!(profile.is_file());
    assert!(!custom.exists());
    assert!(other_custom.is_file(), "another folder's icon is untouched");
    let snapshot = state.snapshot().unwrap();
    assert_eq!(snapshot.config.game_folders.len(), 2);
    assert_eq!(snapshot.config.game_directory, root_path);
    assert!(snapshot.instances.iter().all(|instance| instance.id != open_instance.id));
    assert!(snapshot.instances.iter().any(|instance| instance.id == second_instance.id));
    let error = crate::errors::expected(
        remove_game_folder_settings_inner(&state, r"Z:\not-configured", None).unwrap_err(),
    );
    assert_eq!(error.code, "gameFolder.notFound");
}

#[test]
fn every_launchable_version_folder_is_scanned_as_an_instance_once() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "1.21.1-fabric", false, json!({
        "id": "1.21.1-fabric", "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" }
    }));
    write_test_version(&root, "not-installed", false, json!({
        "id": "not-installed", "mainClass": "net.minecraft.client.main.Main"
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    let mut ids: Vec<_> = snapshot
        .instances
        .iter()
        .map(|instance| instance.version_id.clone())
        .collect();
    ids.sort();
    assert_eq!(ids, vec!["1.21.1", "1.21.1-fabric", "not-installed"]);
    let unlaunchable = snapshot
        .instances
        .iter()
        .find(|instance| instance.version_id == "not-installed")
        .unwrap();
    assert!(unlaunchable.issue.is_some(), "the reason is kept");
    assert!(snapshot.instances.iter().all(|instance| {
        instance.kind == "version"
            && instance.game_folder == snapshot.config.game_directory
            && instance.isolated
            && !instance.hidden
    }));
    let fabric = snapshot
        .instances
        .iter()
        .find(|instance| instance.version_id == "1.21.1-fabric")
        .unwrap();
    assert_eq!((fabric.loader.as_str(), fabric.loader_version.as_str()), ("fabric", "0.16.9"));
    let before: Vec<_> = snapshot
        .instances
        .iter()
        .map(|instance| (instance.id.clone(), instance.game_directory.clone()))
        .collect();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let after: Vec<_> = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .map(|instance| (instance.id.clone(), instance.game_directory.clone()))
        .collect();
    assert_eq!(before, after, "a second scan does not duplicate or move instances");
}

#[test]
fn isolation_is_decided_from_real_game_data_and_never_changes() {
    let (_holder, root, state) = version_fixture();
    std::fs::create_dir_all(root.join("saves/World")).unwrap();
    std::fs::write(root.join("saves/World/level.dat"), b"level").unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let shared = state
        .snapshot()
        .unwrap()
        .instances
        .into_iter()
        .find(|instance| instance.version_id == "1.21.1")
        .unwrap();
    assert!(!shared.isolated, "root game data keeps the classic shared layout");
    assert_eq!(
        PathBuf::from(&shared.game_directory),
        crate::storage::configured_game_root(&root).unwrap()
    );

    // A version folder with its own data is isolated, even with the global
    // flag off and even when the root also has data.
    std::fs::create_dir_all(root.join("versions/1.21.1/mods")).unwrap();
    std::fs::write(root.join("versions/1.21.1/mods/a.jar"), b"mod").unwrap();
    let _holder2 = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/version-model-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root2 = _holder2.path().join("game");
    std::fs::create_dir_all(&root2).unwrap();
    write_test_version(&root2, "1.20.1", true, json!({
        "id": "1.20.1", "mainClass": "net.minecraft.client.main.Main"
    }));
    std::fs::create_dir_all(root2.join("versions/1.20.1/saves")).unwrap();
    let mut config = Config { game_directory: root2.to_string_lossy().into_owned(), version_isolation: false, ..Default::default() };
    config.normalize_game_folders();
    let state2 = LauncherState::test_fixture(
        _holder2.path().join("data"),
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    );
    crate::instance_scan::sync_version_instances(&state2).unwrap();
    let isolated = state2.snapshot().unwrap().instances.into_iter().next().unwrap();
    assert!(isolated.isolated);
    assert_eq!(isolated.version_id, "1.20.1");

    // The stored decision survives later changes to folders and the global flag.
    state.update(|data| {
        data.config.version_isolation = false;
        Ok(())
    }).unwrap();
    std::fs::create_dir_all(root.join("versions/1.21.1/saves")).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let stable = state.snapshot().unwrap().instances;
    let shared = stable.iter().find(|instance| instance.version_id == "1.21.1").unwrap();
    assert!(!shared.isolated, "a shared instance is never silently isolated");
}

#[test]
fn game_logs_open_the_selected_game_directory_when_logs_are_missing() {
    let (_holder, _, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let data = state.snapshot().unwrap();
    let record = &data.instances[0];
    let directory = crate::instance_paths::game_directory(&data.config, &record.version_id, Some(record)).unwrap();
    let resolve = || registered_folder(&state, "gameLogs", Some(&record.version_id), Some(&record.id)).unwrap();
    assert_eq!(resolve(), directory);
    assert!(!directory.join("logs").exists());
    std::fs::create_dir(directory.join("logs")).unwrap();
    assert_eq!(resolve(), directory.join("logs"));
    assert_eq!(registered_folder(&state, "gameLogs", Some(&record.version_id), None).unwrap(), resolve());
    assert_ne!(resolve(), registered_folder(&state, "logs", None, None).unwrap());
    assert!(registered_folder(&state, "gameLogs", Some("other"), Some(&record.id)).is_err());
    assert!(registered_folder(&state, "gameLogs", Some(&record.version_id), Some("unknown")).is_err());
}

#[test]
fn removing_the_active_folder_commits_its_successor_with_the_records() {
    let (holder, root, state) = version_fixture();
    let path = root.to_string_lossy();
    let next = holder.path().join("second-game").to_string_lossy().into_owned();
    state.update(|data| {
        data.config.game_folders.clear();
        data.config.normalize_game_folders();
        data.config.game_folders.push(GameFolder {
            path: next.clone(), label: "Second".into(), active: false,
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    for invalid in [path.as_ref(), "unknown"] {
        assert_eq!(
            remove_game_folder_settings_inner(&state, &path, Some(invalid)).unwrap_err(),
            crate::errors::GAME_FOLDER_NOT_FOUND,
        );
        assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    }
    let result = remove_game_folder_settings_inner(&state, &path, Some(&next)).unwrap();
    assert_eq!(result, json!({ "deleted": [], "instances": 1 }));
    let saved: Persisted = serde_json::from_slice(&std::fs::read(state.data_dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(saved.config.game_directory, next);
    assert_eq!(saved.config.game_folders.len(), 1);
    assert!(saved.config.game_folders[0].active);
    assert!(saved.instances.is_empty());
}

#[test]
fn inactive_folder_removal_respects_pending_recovery_and_keeps_the_active_folder() {
    let (holder, root, state) = version_fixture();
    let active = holder.path().join("active-game").to_string_lossy().into_owned();
    let other = holder.path().join("other-game").to_string_lossy().into_owned();
    state.update(|data| {
        data.config.game_folders.clear();
        data.config.normalize_game_folders();
        data.config.game_folders.push(GameFolder {
            path: other.clone(), label: String::new(), active: false,
            ..Default::default()
        });
        data.config.game_directory = active.clone();
        data.config.normalize_game_folders();
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let entry = &state.snapshot().unwrap().instances[0];
    let journals = state.data_dir.join("instance-conversions");
    std::fs::create_dir_all(&journals).unwrap();
    let journal = journals.join(format!("{}.json", entry.id));
    std::fs::write(&journal, b"incomplete").unwrap();
    let remove = || remove_game_folder_settings_inner(&state, &root.to_string_lossy(), Some(&other));
    assert!(remove().is_err());
    assert_eq!(state.snapshot().unwrap().config.game_folders.len(), 3);
    std::fs::remove_file(&journal).unwrap();
    assert_eq!(remove().unwrap()["instances"], 1);
    let config = state.snapshot().unwrap().config;
    assert_eq!(config.game_directory, active);
    assert_eq!(config.game_folders.len(), 2);
}

#[test]
fn failed_folder_removal_preserves_icons_and_registration() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let icons = root.join("versions/1.21.1").join(GAME_FOLDER_SETTINGS_DIRECTORY);
    std::fs::create_dir(&icons).unwrap();
    std::fs::write(icons.join("icon.png"), b"icon").unwrap();
    std::fs::write(state.data_dir.join("state.json"), b"changed").unwrap();
    assert!(remove_game_folder_settings_inner(&state, &root.to_string_lossy(), None).is_err());
    assert!(icons.join("icon.png").exists());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn incomplete_root_scan_cannot_expire_version_settings() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let old = (chrono::Utc::now() - chrono::Duration::days(31)).to_rfc3339();
    state.update(|data| {
        data.instances[0].folder_missing_since = Some(old.clone());
        Ok(())
    }).unwrap();
    std::fs::rename(root.join("versions"), root.join("offline")).unwrap();
    std::fs::write(root.join("versions"), b"unreadable as directory").unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert_eq!(state.snapshot().unwrap().instances[0].folder_missing_since, Some(old));
    std::fs::remove_file(root.join("versions")).unwrap();
    std::fs::rename(root.join("offline"), root.join("versions")).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert_eq!(state.snapshot().unwrap().instances[0].folder_missing_since, None);
}

#[test]
fn unlisted_game_folder_keeps_settings_without_aging_or_listing() {
    let (holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let other = holder.path().join("other");
    std::fs::create_dir_all(other.join("versions")).unwrap();
    state.update(|data| {
        assert!(crate::models::same_game_folder_path(&data.instances[0].game_folder, &root.to_string_lossy()));
        data.config.game_folders.clear();
        data.config.game_directory = other.to_string_lossy().into_owned();
        data.config.normalize_game_folders();
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    assert_eq!(snapshot.instances[0].folder_missing_since, None);
    assert!(crate::instance_records::visible_instances(&snapshot).is_empty());
    state.update(|data| {
        data.instances[0].folder_missing_since = Some((chrono::Utc::now() - chrono::Duration::days(31)).to_rfc3339());
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn a_folder_added_during_a_scan_is_scanned_before_the_list_is_saved() {
    let (holder, root, state) = version_fixture();
    let other = holder.path().join("other");
    write_test_version(&other, "Added", false, json!({"id":"Added", "inheritsFrom":"1.21.1"}));
    let mut scans = 0;
    let report = crate::instance_scan::sync_version_instances_using(&state, || {
        scans += 1;
        if scans == 1 {
            state.update(|data| {
                let mut folder = data.config.game_folders[0].clone();
                folder.path = other.to_string_lossy().into_owned();
                data.config.game_folders.push(folder);
                Ok(())
            }).unwrap();
        }
    }).unwrap();
    assert_eq!(scans, 2);
    assert!(!report.active_versions.is_empty(), "the active folder {} is still listed", root.display());
    let names: Vec<_> = state.snapshot().unwrap().instances.into_iter().map(|item| item.version_id).collect();
    assert!(names.contains(&"1.21.1".to_owned()) && names.contains(&"Added".to_owned()), "{names:?}");
}

#[test]
fn scan_releases_the_parent_after_deletion_failed_to_save() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "Child", false, json!({"id":"Child", "inheritsFrom":"1.21.1"}));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let child = state.update(|data| {
        let child = data.instances.iter_mut().find(|item| item.version_id == "Child").unwrap();
        child.derived_from = Some("1.21.1".into());
        Ok(child.id.clone())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let file = state.data_dir.join("state.json");
    let original = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"changed").unwrap();
    assert!(delete_instance_inner(&state, &child, true, true).is_err());
    assert!(!root.join("versions/Child").exists());
    std::fs::write(file, original).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    assert!(snapshot.instances.iter().any(|record| record.version_id == "1.21.1" && !record.hidden));
    assert!(snapshot.instances.iter().any(|record| record.id == child && record.folder_missing_since.is_some()));
}

fn assign_custom_icon(state: &LauncherState, id: &str) -> PathBuf {
    let icons = state.data_dir.join("instance-icons");
    std::fs::create_dir_all(&icons).unwrap();
    let path = icons.join(format!("{}.png", uuid::Uuid::new_v4()));
    std::fs::write(&path, b"custom icon").unwrap();
    state.update(|data| {
        let record = data.instances.iter_mut().find(|item| item.id == id).unwrap();
        record.icon_path = Some(path.display().to_string());
        Ok(())
    }).unwrap();
    path
}

#[test]
fn managed_hide_survives_scan_and_show_keeps_the_registration() {
    let (_holder, root, state) = version_fixture();
    let directory = root.join("instances/legacy");
    std::fs::create_dir_all(&directory).unwrap();
    state.update(|data| {
        data.instances.push(Instance {
            id: "legacy".into(),
            name: "Survival".into(),
            version_id: "1.21.1".into(),
            game_folder: data.config.game_directory.clone(),
            game_directory: directory.display().to_string(),
            notes: "Keep these notes".into(),
            max_memory_mb: Some(6144),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    let icon = assign_custom_icon(&state, "legacy");
    let hidden = remove_instance_inner(&state, "legacy", true).unwrap();
    assert!(hidden.iter().any(|item| item.id == "legacy" && item.hidden));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    assert!(!active_folder_instances(&snapshot).iter().any(|item| item.id == "legacy"));
    let listed = hidden_instances(&snapshot);
    assert!(listed.iter().any(|item| item.id == "legacy" && item.kind == "managed"));
    let shown = crate::instance_restore::restore_instance_inner(&state, "legacy").unwrap();
    assert!(!shown.hidden);
    assert_eq!(shown.notes, "Keep these notes");
    assert_eq!(shown.max_memory_mb, Some(6144));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    assert!(active_folder_instances(&snapshot).iter().any(|item| item.id == "legacy"));
    assert!(!hidden_instances(&snapshot).iter().any(|item| item.id == "legacy"));
    assert!(icon.is_file(), "hiding keeps the icon");
    let removed = remove_instance_inner(&state, "legacy", false).unwrap();
    assert!(!removed.iter().any(|item| item.id == "legacy"));
    assert!(!icon.exists(), "removing the registration releases the icon");
    assert!(directory.is_dir());
}

#[test]
fn hidden_instances_and_missing_folders_leave_the_list_but_keep_settings() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "1.20.1", true, json!({
        "id": "1.20.1", "mainClass": "net.minecraft.client.main.Main"
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let target = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "1.20.1")
        .unwrap()
        .id
        .clone();
    let icon = assign_custom_icon(&state, &target);
    remove_instance_inner(&state, &target, false).unwrap();
    assert!(
        !crate::instance_records::visible_instances(&state.snapshot().unwrap())
            .iter()
            .any(|instance| instance.id == target),
        "a removed version-folder instance is hidden"
    );
    assert!(root.join("versions/1.20.1").exists(), "removal never deletes files");
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .any(|instance| instance.id == target && instance.hidden));

    // A folder that disappears leaves the visible list at the next scan and
    // is purged only after the 30-day grace.
    std::fs::remove_dir_all(root.join("versions/1.20.1")).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let missing = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.id == target)
        .cloned()
        .unwrap();
    assert!(missing.folder_missing_since.is_some());
    assert!(icon.is_file(), "the icon survives the grace period");
    assert!(!crate::instance_records::visible_instances(&state.snapshot().unwrap())
        .iter()
        .any(|instance| instance.id == target));
    state.update(|data| {
        let record = data.instances.iter_mut().find(|instance| instance.id == target).unwrap();
        record.folder_missing_since = Some(
            (chrono::Utc::now() - chrono::Duration::days(31)).to_rfc3339(),
        );
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(!state.snapshot().unwrap().instances.iter().any(|instance| instance.id == target));
    assert!(!icon.exists(), "expiry releases the icon");
}

#[test]
fn instance_profiles_are_named_children_with_recorded_ownership() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "fabric-loader-0.16.9-1.21.1", false, json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
    }));
    write_instance_profile(&state, &root, "1.21.1-Survival", "1.21.1", "1.21.1", "vanilla").unwrap();
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/1.21.1-Survival/1.21.1-Survival.json")).unwrap(),
    ).unwrap();
    assert_eq!(profile["id"], "1.21.1-Survival");
    assert_eq!(profile["inheritsFrom"], "1.21.1");
    let path = root.join("versions/1.21.1-Survival/1.21.1-Survival.json");
    assert!(crate::instance_records::profile_is_owned(&state.snapshot().unwrap(), &path));
    assert!(write_instance_profile(&state, &root, "1.21.1-Survival", "1.21.1", "1.21.1", "vanilla").is_err());

    write_instance_profile(
        &state,
        &root,
        "Fabric Pack",
        "1.21.1",
        "fabric-loader-0.16.9-1.21.1",
        "fabric",
    ).unwrap();
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/Fabric Pack/Fabric Pack.json")).unwrap(),
    ).unwrap();
    assert_eq!(profile["id"], "Fabric Pack");
    assert_eq!(profile["inheritsFrom"], "1.21.1");
    assert!(profile.get("jar").is_none());
    assert_eq!(profile["libraries"][0]["name"], "net.fabricmc:fabric-loader:0.16.9");
    assert!(crate::instance_records::profile_is_owned(
        &state.snapshot().unwrap(),
        &root.join("versions/Fabric Pack/Fabric Pack.json")
    ));
}

#[test]
fn version_copy_preserves_unrelated_profile_backups() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state.snapshot().unwrap().instances.into_iter().find(|record| record.version_id == "1.21.1").unwrap();
    let original = root.join("versions/1.21.1");
    let token = uuid::Uuid::new_v4();
    let old = format!("1.21.1.json.backup-{token}");
    let keep = ["1.21.1.json.backup-manual".to_string(), format!("other.json.backup-{token}")];
    std::fs::write(original.join(&old), b"old").unwrap();
    for file in &keep {
        std::fs::write(original.join(file), b"user data").unwrap();
    }
    copy_version_folder(&state, &source, &root, "Copy").unwrap();
    let copy = root.join("versions/Copy");
    assert!(!copy.join(old).exists());
    for file in &keep {
        assert_eq!(std::fs::read(copy.join(file)).unwrap(), b"user data");
    }
    cleanup_stale_profile_backups(&state);
    for file in &keep {
        assert_eq!(std::fs::read(original.join(file)).unwrap(), b"user data");
    }
}

#[test]
fn aurora_copy_refuses_an_instance_with_parked_mods() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state.snapshot().unwrap().instances.remove(0);
    let live = root.join("versions").join(&source.version_id).join("mods");
    let id = uuid::Uuid::new_v4().to_string();
    let transaction = crate::resource_history::history_root(&live).unwrap().join(&id);
    std::fs::create_dir_all(transaction.join("next")).unwrap();
    std::fs::create_dir_all(transaction.join("before")).unwrap();
    std::fs::write(transaction.join("before/Aurora.jar"), b"original").unwrap();
    crate::resource_history::save_journal(&transaction.join("journal.json"), &crate::resource_history::Journal {
        id, name: "Aurora".into(), created_at: chrono::Utc::now().to_rfc3339(),
        status: "parking".into(), directory: live.to_string_lossy().into_owned(),
        projects: vec![], before_exists: true, returning_inventory: None,
        before: crate::file_inventory::collect_files(&transaction.join("before")).unwrap(),
        after: vec![],
    }).unwrap();
    let copied = tokio::runtime::Runtime::new().unwrap()
        .block_on(copy_instance_inner(&state, &source.id, Some("Aurora Copy")));
    assert_eq!(copied.err().as_deref(), Some(crate::errors::RESOURCE_RECOVERY_REQUIRED));
    assert!(!root.join("versions/Aurora Copy").exists());
}

#[test]
fn copying_a_version_folder_renames_its_profile_and_checks_names() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "1.20.1", true, json!({
        "id": "1.20.1", "mainClass": "net.minecraft.client.main.Main",
        "libraries": [],
        "arguments": { "game": ["--username", "${auth_player_name}"] }
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "1.20.1")
        .unwrap()
        .id
        .clone();
    let icon = include_bytes!("../../icons/32x32.png");
    let icon_path = Path::new(crate::instance_records::PACK_ICON_SUBDIRECTORY).join("icon.png");
    let source_icon = root.join("versions/1.20.1").join(&icon_path);
    std::fs::create_dir_all(source_icon.parent().unwrap()).unwrap();
    std::fs::write(source_icon, icon).unwrap();
    state.update(|data| {
        let instance = data.instances.iter_mut().find(|instance| instance.id == source).unwrap();
        instance.icon_path = Some(Path::new(&instance.game_directory).join(&icon_path).to_string_lossy().into_owned());
        Ok(())
    }).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let copied = runtime
        .block_on(copy_instance_inner(&state, &source, Some("1.20.1 Copy")))
        .unwrap();
    assert_eq!(copied.version_id, "1.20.1 Copy");
    assert_eq!(copied.kind, "version");
    let copied_icon = root.join("versions/1.20.1 Copy").join(icon_path);
    assert_eq!(copied.icon_path.as_deref().map(Path::new), Some(copied_icon.as_path()));
    assert_eq!(std::fs::read(copied_icon).unwrap(), icon);
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/1.20.1 Copy/1.20.1 Copy.json")).unwrap(),
    ).unwrap();
    assert_eq!(profile["id"], "1.20.1 Copy");
    assert!(root.join("versions/1.20.1 Copy/1.20.1 Copy.jar").is_file());
    for name in ["../escape", "CON", "bad:name"] {
        let error = runtime
            .block_on(copy_instance_inner(&state, &source, Some(name)))
            .unwrap_err();
        assert_eq!(
            crate::errors::expected(error).code,
            "instance.folderNameInvalid",
            "{name}"
        );
    }
    let taken = runtime
        .block_on(copy_instance_inner(&state, &source, Some("1.21.1")))
        .unwrap_err();
    assert_eq!(crate::errors::expected(taken).code, "instance.folderNameTaken");
}

#[test]
fn shared_root_instances_refuse_loader_switches_and_backups() {
    let (_holder, root, state) = version_fixture();
    let mut config = state.snapshot().unwrap().config;
    config.version_isolation = false;
    let id = "shared-version".to_owned();
    let instance = Instance {
        id: id.clone(),
        name: "Shared".into(),
        version_id: "1.21.1".into(),
        game_directory: root.to_string_lossy().into_owned(),
        kind: "version".into(),
        game_folder: config.game_directory.clone(),
        isolated: false,
        ..Default::default()
    };
    state.update(|data| {
        data.config = config;
        data.instances.push(instance);
        Ok(())
    }).unwrap();
    let error = match crate::instance_loader::plan_loader_switch(&state, &id, "vanilla", None) {
        Ok(_) => panic!("a shared-root loader switch must be refused"),
        Err(error) => error,
    };
    assert_eq!(error.code, "instance.sharedRootRequired");
    let snapshot = state.snapshot().unwrap();
    let error = crate::instance_backups::backup_inner(&state, &snapshot.instances[0]).unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "instance.sharedRootRequired");
    assert!(crate::instance_records::visible_instances(&state.snapshot().unwrap())
        .iter()
        .any(|instance| instance.id == id));
}

#[test]
fn deleting_a_version_instance_removes_only_its_version_folder() {
    let (_holder, root, state) = version_fixture();
    std::fs::create_dir_all(root.join("libraries/net/example")).unwrap();
    std::fs::write(root.join("libraries/net/example/a.jar"), b"library").unwrap();
    std::fs::create_dir_all(root.join("saves/World")).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    let icon = assign_custom_icon(&state, &id);
    let error = delete_instance_inner(&state, &id, false, true).unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "instance.deleteConfirmRequired");
    assert!(icon.is_file(), "a refused deletion keeps the icon");
    delete_instance_inner(&state, &id, true, true).unwrap();
    assert!(!root.join("versions/1.21.1").exists());
    assert!(!icon.exists(), "deletion releases the icon");
    assert!(root.join("libraries/net/example/a.jar").is_file(), "libraries are shared");
    assert!(root.join("saves/World").is_dir(), "root saves are never deleted");
    assert!(state.snapshot().unwrap().instances.is_empty());
}

#[test]
fn isolation_world_copy_is_complete_or_absent() {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("game");
    let version = root.join("versions/Survival");
    std::fs::create_dir_all(root.join("saves/World")).unwrap();
    std::fs::write(root.join("saves/World/level.dat"), b"level").unwrap();
    std::fs::write(root.join("saves/World/region.mca"), b"region").unwrap();
    std::fs::create_dir_all(&version).unwrap();
    copy_shared_worlds(&root, &version).unwrap();
    assert_eq!(
        std::fs::read(version.join("saves/World/level.dat")).unwrap(),
        b"level"
    );
    assert_eq!(
        std::fs::read(version.join("saves/World/region.mca")).unwrap(),
        b"region"
    );
    let leftovers: Vec<_> = std::fs::read_dir(version.join("saves"))
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".voxelight-world-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // A copy that cannot be published removes its temporary directory and
    // never creates the final name.
    let target = holder.path().join("target-saves");
    std::fs::create_dir_all(target.join("Occupied")).unwrap();
    std::fs::write(target.join("Occupied/keep.txt"), b"existing world").unwrap();
    let error =
        copy_world_atomically(&root, &root.join("saves/World"), &target, std::ffi::OsStr::new("Occupied"))
            .unwrap_err();
    assert!(error.contains("无法提交存档"), "{error}");
    let stages = std::fs::read_dir(root.join(crate::pack_staging::PACK_STAGING_DIRECTORY)).unwrap();
    assert_eq!(stages.count(), 0);
    let leftovers: Vec<_> = std::fs::read_dir(&target)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".voxelight-world-"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert_eq!(
        std::fs::read(target.join("Occupied/keep.txt")).unwrap(),
        b"existing world",
        "the occupied name is untouched"
    );
}

#[test]
fn the_isolation_switch_waits_for_an_unfinished_restore_or_pack_update() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "Survival", false, json!({ "id": "Survival", "inheritsFrom": "1.21.1" }));
    let folder = root.join("versions/Survival");
    let game_folder = state.snapshot().unwrap().config.game_directory;
    let record = crate::instance_scan::register_version_instance(
        &state,
        crate::instance_scan::build_version_instance("Survival", "Survival", &folder, &game_folder, "vanilla", "")
            .unwrap(),
    )
    .unwrap();
    // A pack update of this instance stopped after it wrote its record.
    let backups = state.data_dir.join("instance-backups").join(&record.id);
    std::fs::create_dir_all(&backups).unwrap();
    let intent = backups.join("restore-in-progress.json");
    std::fs::write(
        &intent,
        serde_json::to_vec_pretty(&json!({
            "token": uuid::Uuid::new_v4(), "kind": "packUpdate",
            "before": record, "after": record, "original": null,
            "selected": { "id": uuid::Uuid::new_v4(), "manifestSha256": "0".repeat(64) }
        }))
        .unwrap(),
    )
    .unwrap();
    let before = serde_json::to_value(state.snapshot().unwrap().instances).unwrap();
    for (isolated, copy_worlds) in [(false, false), (true, true)] {
        let error = set_instance_isolation_inner(&state, &record.id, isolated, copy_worlds).unwrap_err();
        assert_eq!(expected(error).code, "instance.restorePending", "{isolated}");
    }
    assert_eq!(serde_json::to_value(state.snapshot().unwrap().instances).unwrap(), before);
    assert!(!folder.join("saves").exists() && !folder.join("mods").exists(), "nothing was prepared");
    // Its recovery still finds the game directory the record names.
    assert!(crate::instance_guards::require_no_pending_restore(&state, &record.id).is_err());
    // Once nothing is pending the switch works again.
    std::fs::remove_file(&intent).unwrap();
    let shared = set_instance_isolation_inner(&state, &record.id, false, false).unwrap();
    assert!(!shared.isolated);
}

#[test]
fn version_deletion_requires_readable_profiles_but_ignores_non_profiles() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let base = state.snapshot().unwrap().instances[0].id.clone();
    let child = root.join("versions/Child");
    std::fs::create_dir(&child).unwrap();
    std::fs::write(root.join("versions/notes.txt"), b"notes").unwrap();
    assert!(list_instance_dependants_inner(&state, &base).unwrap().is_empty());

    std::fs::write(child.join("Child.json"), b"{").unwrap();
    let preview = list_instance_dependants_inner(&state, &base);
    let deletion = delete_instance_inner(&state, &base, true, true);
    assert!(preview.unwrap_err().contains("Child"));
    assert!(deletion.unwrap_err().contains("Child"));
    assert!(root.join("versions/1.21.1/1.21.1.json").is_file());
}

#[cfg(windows)]
#[test]
fn version_deletion_refuses_a_locked_child_and_retries_a_brief_lock() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let base = state.snapshot().unwrap().instances[0].id.clone();
    write_test_version(&root, "Child", false, json!({"id":"Child", "inheritsFrom":"1.21.1"}));
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0)
        .open(root.join("versions/Child/Child.json")).unwrap();
    let error = delete_instance_inner(&state, &base, true, true).unwrap_err();
    assert!(error.contains("Child"), "{error}");
    assert!(root.join("versions/1.21.1/1.21.1.json").is_file());

    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(10));
        drop(lock);
    });
    assert_eq!(list_instance_dependants_inner(&state, &base).unwrap(), ["Child"]);
    release.join().unwrap();
}

#[test]
fn deleting_a_version_folder_refuses_instances_that_inherit_from_it() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "1.21.1-child", false, json!({
        "id": "1.21.1-child", "inheritsFrom": "1.21.1",
        "mainClass": "net.minecraft.client.main.Main"
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let snapshot = state.snapshot().unwrap();
    let base = snapshot
        .instances
        .iter()
        .find(|instance| instance.version_id == "1.21.1")
        .unwrap()
        .clone();
    let child = snapshot
        .instances
        .iter()
        .find(|instance| instance.version_id == "1.21.1-child")
        .unwrap()
        .clone();
    let listed = list_instance_dependants_inner(&state, &base.id).unwrap();
    assert_eq!(listed, vec!["1.21.1-child"], "the confirmation lists the child");
    let error = crate::errors::expected(
        delete_instance_inner(&state, &base.id, true, true).unwrap_err(),
    );
    assert_eq!(error.code, "instance.deleteDependants");
    assert_eq!(error.params["instances"], "1.21.1-child");
    assert!(root.join("versions/1.21.1/1.21.1.json").is_file(), "base kept");
    assert!(root.join("versions/1.21.1-child/1.21.1-child.json").is_file());

    // A running dependant is a running game, even when it shares the root.
    state
        .games
        .fixture_running_directory(Path::new(&child.game_directory), Some(&child.id));
    let running = crate::errors::expected(
        delete_instance_inner(&state, &base.id, true, true).unwrap_err(),
    );
    assert_eq!(running.code, "instance.running");
    assert!(root.join("versions/1.21.1").is_dir());
}

#[test]
fn deleting_a_version_folder_uses_the_recycle_bin_by_default() {
    use std::sync::{Arc, Mutex};
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    let seen = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let recorded = seen.clone();
    set_recycle_hook(Some(Box::new(move |path: &Path, _owner: Option<isize>| {
        recorded.lock().unwrap().push(path.to_path_buf());
        Ok(())
    })));
    delete_instance_inner(&state, &id, true, false).unwrap();
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [root.join("versions/1.21.1")],
        "the default delete moves the folder to the recycle bin"
    );
    assert!(root.join("versions/1.21.1").is_dir(), "the test hook did not delete");
    assert!(state.snapshot().unwrap().instances.is_empty());

    // A recycle failure keeps the files and the record, and is coded.
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    set_recycle_hook(Some(Box::new(|_: &Path, _: Option<isize>| Err("disk full".into()))));
    let error = crate::errors::expected(
        delete_instance_inner(&state, &id, true, false).unwrap_err(),
    );
    assert_eq!(error.code, "instance.recycleFailed");
    assert!(root.join("versions/1.21.1").is_dir());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    set_recycle_hook(None);
}

fn ambient_test_profile() -> (crate::staging::StagingDirectory, LauncherState) {
    let root = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/command-tests")
            .join(format!("ambient-{}", uuid::Uuid::new_v4())),
    )
    .unwrap();
    let config = Config {
        game_directory: root
            .path()
            .join("isolated-game")
            .to_string_lossy()
            .into_owned(),
        max_memory_mb: 16384,
        ..Config::default()
    };
    let state = LauncherState::test_fixture(
        root.path().to_path_buf(),
        Persisted {
            config,
            ..Persisted::default()
        },
        crate::storage::test_client(),
    );
    (root, state)
}

#[test]
fn appearance_patch_accepts_ambient_and_background_boundary_values_and_saves_them() {
    let (root, state) = ambient_test_profile();
    let file = root.path().join("state.json");

    let min_patch = serde_json::from_value(json!({
        "ambientLightEnabled": false,
        "ambientLightIntensity": 0,
        "backgroundBlur": 0,
        "backgroundDim": 0,
        "backgroundDrift": true,
    }))
    .unwrap();
    let saved_min = save_appearance_config_inner(&state, min_patch).unwrap();
    assert!(!saved_min.ambient_light_enabled);
    assert_eq!(saved_min.ambient_light_intensity, 0);
    assert_eq!(saved_min.background_blur, 0);
    assert_eq!(saved_min.background_dim, 0);
    assert!(saved_min.background_drift);

    let persisted_min: Persisted =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(!persisted_min.config.ambient_light_enabled);
    assert_eq!(persisted_min.config.ambient_light_intensity, 0);
    assert_eq!(persisted_min.config.background_blur, 0);
    assert_eq!(persisted_min.config.background_dim, 0);
    assert!(persisted_min.config.background_drift);

    let max_patch = serde_json::from_value(json!({
        "ambientLightEnabled": true,
        "ambientLightIntensity": 100,
        "backgroundBlur": 24,
        "backgroundDim": 80,
        "backgroundDrift": false,
    }))
    .unwrap();
    let saved_max = save_appearance_config_inner(&state, max_patch).unwrap();
    assert!(saved_max.ambient_light_enabled);
    assert_eq!(saved_max.ambient_light_intensity, 100);
    assert_eq!(saved_max.background_blur, 24);
    assert_eq!(saved_max.background_dim, 80);
    assert!(!saved_max.background_drift);

    let persisted_max: Persisted =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(persisted_max.config.ambient_light_enabled);
    assert_eq!(persisted_max.config.ambient_light_intensity, 100);
    assert_eq!(persisted_max.config.background_blur, 24);
    assert_eq!(persisted_max.config.background_dim, 80);
    assert!(!persisted_max.config.background_drift);
}

#[test]
fn appearance_patch_rejects_out_of_range_ambient_and_background_values_without_writing() {
    let (root, state) = ambient_test_profile();
    let file = root.path().join("state.json");
    for patch in [
        json!({"ambientLightIntensity": 101}),
        json!({"backgroundBlur": 25}),
        json!({"backgroundDim": 81}),
    ] {
        assert!(
            save_appearance_config_inner(&state, serde_json::from_value(patch).unwrap())
                .is_err()
        );
    }
    assert!(!file.exists());
    let current = state.snapshot().unwrap().config;
    assert_eq!(current.ambient_light_intensity, 60);
    assert_eq!(current.background_blur, 8);
    assert_eq!(current.background_dim, 35);
}

#[test]
fn preserve_appearance_keeps_saved_ambient_and_background_settings_on_nonvisual_save() {
    let (_root, state) = ambient_test_profile();
    let previous = state.snapshot().unwrap().config;
    let mut pending = previous.clone();
    pending.max_memory_mb = 4096;
    pending.ambient_light_enabled = true;
    pending.ambient_light_intensity = 60;
    pending.background_blur = 8;
    pending.background_dim = 35;
    pending.background_drift = false;

    let patch = serde_json::from_value(json!({
        "ambientLightEnabled": false,
        "ambientLightIntensity": 25,
        "backgroundBlur": 18,
        "backgroundDim": 60,
        "backgroundDrift": true,
    }))
    .unwrap();
    save_appearance_config_inner(&state, patch).unwrap();

    let saved =
        save_approved_config_with_scope(&state, pending, Some(&previous), true).unwrap();
    assert_eq!(saved.max_memory_mb, 4096);
    assert!(!saved.ambient_light_enabled);
    assert_eq!(saved.ambient_light_intensity, 25);
    assert_eq!(saved.background_blur, 18);
    assert_eq!(saved.background_dim, 60);
    assert!(saved.background_drift);
}

#[test]
fn copy_reservations_reject_explicit_names_and_follow_the_source_owner() {
    let (holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state.snapshot().unwrap().instances.remove(0);
    let name = "Copied É";
    let id = crate::instance_records::version_instance_id(&source.game_folder, name);
    let other = holder.path().join("other");
    fs::create_dir_all(other.join("versions")).unwrap();
    state.update(|data| {
        data.config.game_directory = other.to_string_lossy().into_owned();
        data.config.normalize_game_folders();
        data.instances.push(Instance {
            id: id.clone(), name: "Stale".into(), version_id: name.into(), kind: "version".into(),
            game_folder: source.game_folder.clone(), game_directory: source.game_folder.clone(),
            folder_missing_since: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        });
        let default_name = format!("{} Copy", source.name);
        data.instances.push(Instance {
            id: crate::instance_records::version_instance_id(&data.config.game_directory, &default_name),
            name: default_name.clone(), version_id: default_name, kind: "version".into(),
            game_folder: data.config.game_directory.clone(),
            folder_missing_since: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for requested in [name, "copied é"] {
        let result = runtime.block_on(copy_instance_inner(&state, &source.id, Some(requested)));
        assert_eq!(result.unwrap_err(), crate::errors::INSTANCE_FOLDER_NAME_TAKEN);
        assert!(!root.join("versions").join(requested).exists());
    }
    let copied = runtime.block_on(copy_instance_inner(&state, &source.id, None)).unwrap();
    assert_eq!(copied.version_id, format!("{} Copy", source.name));
    assert_eq!(copied.game_folder, source.game_folder);
    let data = state.snapshot().unwrap();
    let mut matching = data.instances.iter().filter(|instance| instance.id == id);
    assert!(matching.next().unwrap().folder_missing_since.is_some());
    assert!(matching.next().is_none());
}

#[test]
fn copy_reservations_skip_missing_loader_parents_and_case_variants() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "Étoile", false, json!({"id":"Étoile", "inheritsFrom":"1.21.1"}));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state.snapshot().unwrap().instances.into_iter().find(|item| item.version_id == "Étoile").unwrap();
    state.update(|data| {
        data.instances.push(Instance {
            id: uuid::Uuid::new_v4().to_string(), version_id: "étoile COPY".into(),
            game_folder: source.game_folder.clone(), kind: "version".into(), hidden: true,
            folder_missing_since: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        });
        data.instances.push(Instance {
            id: uuid::Uuid::new_v4().to_string(), version_id: "1.21.1".into(),
            game_folder: source.game_folder.clone(), kind: "managed".into(),
            derived_from: Some("étoile Copy-2".into()),
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let copied = runtime.block_on(copy_instance_inner(&state, &source.id, None)).unwrap();
    assert_eq!(copied.version_id, "Étoile Copy-3");
    assert!(root.join("versions/Étoile Copy-3/Étoile Copy-3.json").is_file());
}

#[test]
fn m1_copying_an_official_vanilla_folder_makes_a_child_of_it() {
    let (_holder, root, state) = version_fixture();
    // A complete official profile, exactly as the vanilla installer
    // writes it. Its copy is the PCL-style child of the vanilla folder, so
    // it keeps the Minecraft version and inherits each argument once.
    write_test_version(&root, "1.21.1", true, json!({
        "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main",
        "libraries": [],
        "arguments": { "game": ["--username", "${auth_player_name}"] }
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "1.21.1")
        .unwrap()
        .clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let copied = runtime
        .block_on(copy_instance_inner(&state, &source.id, Some("Survival")))
        .unwrap();
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/Survival/Survival.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(profile, json!({ "id": "Survival", "inheritsFrom": "1.21.1" }));
    // Discover, loader switches and exports all read the game version
    // through this chain; it must be the vanilla id, not the folder name.
    assert_eq!(
        crate::version_context::version_context(&root, "Survival").unwrap(),
        ("1.21.1".to_owned(), None)
    );
    assert_eq!(
        crate::instance_profiles::resolve_instance_game_version(&state, &copied).unwrap(),
        "1.21.1"
    );
    let merged = crate::version_profiles::resolve_local_metadata(&root, "Survival").unwrap();
    assert_eq!(
        merged["arguments"]["game"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|value| *value == "--username")
            .count(),
        1,
        "each game argument once"
    );
    assert_eq!(merged["_launcherClientId"], "1.21.1");
    // The scan lists the copy as a launchable instance of its own.
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let listed = state
        .snapshot()
        .unwrap()
        .instances
        .into_iter()
        .find(|instance| instance.version_id == "Survival")
        .unwrap();
    assert_eq!(listed.issue, None);

    // A renamed vanilla folder (another launcher's custom name) is still a
    // vanilla terminal profile by its main class, and its copy inherits it.
    write_test_version(&root, "My Vanilla", true, json!({
        "id": "My Vanilla", "mainClass": "net.minecraft.client.main.Main",
        "libraries": [], "arguments": { "game": ["--username", "${auth_player_name}"] }
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let custom = state
        .snapshot()
        .unwrap()
        .instances
        .into_iter()
        .find(|instance| instance.version_id == "My Vanilla")
        .unwrap();
    runtime
        .block_on(copy_instance_inner(&state, &custom.id, Some("My Vanilla Copy")))
        .unwrap();
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/My Vanilla Copy/My Vanilla Copy.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(profile["inheritsFrom"], "My Vanilla");
}

#[test]
fn a_failed_copy_never_leaves_a_half_version_folder() {
    let (_holder, root, state) = version_fixture();
    // A folder whose profile is missing cannot be rewritten; the copy is
    // rejected and the published destination must not remain.
    let source_dir = root.join("versions/Broken Source");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("Broken Source.json"),
        json!({ "id": "Broken Source", "inheritsFrom": "1.21.1" }).to_string(),
    )
    .unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "Broken Source")
        .unwrap()
        .clone();
    std::fs::remove_file(source_dir.join("Broken Source.json")).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime
        .block_on(copy_instance_inner(&state, &source.id, Some("Broken Copy")))
        .unwrap_err();
    assert!(error.contains("版本配置"), "{error}");
    assert!(!root.join("versions/Broken Copy").exists());
}

#[test]
fn bootstrap_migrates_rc4_lumen_before_the_first_settings_edit() {
    let (_holder, _root, state) = version_fixture();
    state.update(|data| {
        data.config.assistant = None;
        data.config.assistant_provider = "openai".into();
        data.config.assistant_base_url.clear();
        data.config.assistant_model = "old-model".into();
        Ok(())
    }).unwrap();
    let legacy: Value = serde_json::from_slice(&fs::read(state.data_dir.join("state.json")).unwrap()).unwrap();
    assert!(legacy["config"].get("assistant").is_none());

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let first = runtime.block_on(bootstrap_inner(&state)).unwrap();
    let mut draft: Config = serde_json::from_value(first["config"].clone()).unwrap();
    let profile = draft.assistant.as_ref().expect("profile in first bootstrap").default_profile().unwrap();
    assert_eq!(profile.model, "old-model");
    assert_eq!(draft.assistant_base_url, "https://api.openai.com/v1");
    assert_eq!(profile.route.base_url(), draft.assistant_base_url);
    let patch = serde_json::from_value(json!({ "theme": "dark" })).unwrap();
    let appearance = save_appearance_config_inner(&state, patch).unwrap();
    assert_eq!(appearance.assistant, draft.assistant);
    assert_eq!(appearance.assistant_base_url, draft.assistant_base_url);

    draft.assistant_model = "new-model".into();
    let saved = save_config_inner(&state, draft.clone()).unwrap();
    let updated = saved.assistant.unwrap();
    assert_eq!(updated.default_profile_id, profile.id);
    assert_eq!(updated.default_profile().unwrap().model, "new-model");
    assert_eq!(updated.default_profile().unwrap().revision, profile.revision + 1);
    let next = runtime.block_on(bootstrap_inner(&state)).unwrap();
    assert_eq!(next["config"]["assistant"], serde_json::to_value(updated).unwrap());
}

#[test]
fn bootstrap_scans_each_configured_folder_once() {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/version-model-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let first = holder.path().join("first");
    let second = holder.path().join("second");
    for root in [&first, &second] {
        write_test_version(root, "1.21.1", true, json!({ "id": "1.21.1" }));
    }
    let mut config = Config {
        game_directory: first.to_string_lossy().into_owned(),
        game_folders: vec![
            crate::models::GameFolder { path: first.to_string_lossy().into_owned(), label: String::new(), active: true, ..Default::default() },
            crate::models::GameFolder { path: second.to_string_lossy().into_owned(), label: String::new(), active: false, ..Default::default() },
        ],
        ..Config::default()
    };
    config.normalize_game_folders();
    let state = std::sync::Arc::new(LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    ));
    crate::installed_versions::SCAN_PATHS.lock().unwrap().clear();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let value = runtime.block_on(bootstrap_inner(&state)).unwrap();
    let scanned = crate::installed_versions::SCAN_PATHS.lock().unwrap().clone();
    let count = |path: &Path| {
        scanned
            .iter()
            .filter(|root| {
                crate::instance_guards::normalized_folder_identity(&root.to_string_lossy())
                    == crate::instance_guards::normalized_folder_identity(&path.to_string_lossy())
            })
            .count()
    };
    assert_eq!(count(&first), 1, "the active folder is scanned once: {scanned:?}");
    assert_eq!(count(&second), 1, "the other folder is scanned once");
    let versions = value["installedVersions"].as_array().unwrap();
    assert_eq!(versions.len(), 1);
    assert_eq!(versions[0]["id"], "1.21.1");
}

#[test]
fn bootstrap_logs_a_scan_failure_and_still_starts() {
    let (_holder, root, state) = version_fixture();
    // A directory where state.json belongs makes the scan's save fail.
    let state_file = state.data_dir.join("state.json");
    std::fs::create_dir_all(&state_file).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let value = runtime
        .block_on(bootstrap_inner(&state))
        .expect("a broken scan must not block startup");
    assert_eq!(value["config"]["gameDirectory"], root.to_string_lossy().as_ref());
    assert!(value["instances"].is_array());
    let logs = std::fs::read_dir(state.data_dir.join("logs"))
        .unwrap()
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .collect::<String>();
    assert!(logs.contains("扫描实例文件夹失败"), "{logs}");
}

#[test]
fn a_folder_that_exists_but_cannot_launch_is_not_missing() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "orphan", false, json!({
        "id": "orphan", "inheritsFrom": "not-installed",
        "mainClass": "net.minecraft.client.main.Main"
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let record = state
        .snapshot()
        .unwrap()
        .instances
        .into_iter()
        .find(|instance| instance.version_id == "orphan")
        .expect("the folder with its own json is listed");
    assert!(record.issue.is_some(), "an unlaunchable folder carries its reason");
    assert_eq!(record.folder_missing_since, None);
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .any(|instance| instance.version_id == "orphan" && instance.folder_missing_since.is_none()));
    // Only a removed `<name>.json` makes the folder missing.
    std::fs::remove_file(root.join("versions/orphan/orphan.json")).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let missing = state
        .snapshot()
        .unwrap()
        .instances
        .into_iter()
        .find(|instance| instance.version_id == "orphan")
        .unwrap();
    assert!(missing.folder_missing_since.is_some());
    assert!(root.join("versions/orphan").is_dir(), "the folder itself is kept");
    state.update(|data| {
        let record = data.instances.iter_mut().find(|record| record.id == missing.id).unwrap();
        record.folder_missing_since = Some((chrono::Utc::now() - chrono::Duration::days(31)).to_rfc3339());
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let saved = state.snapshot().unwrap();
    let record = saved.instances.iter().find(|record| record.id == missing.id).unwrap();
    assert_eq!(record.folder_missing_since.as_deref(), Some(""), "the folder still exists");
    std::fs::remove_dir_all(root.join("versions/orphan")).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let saved = state.snapshot().unwrap();
    let record = saved.instances.iter().find(|record| record.id == missing.id).unwrap();
    assert!(chrono::DateTime::parse_from_rfc3339(record.folder_missing_since.as_deref().unwrap()).is_ok());
}

#[test]
fn a_loader_parent_folder_is_hidden_but_restorable() {
    let (_holder, root, state) = version_fixture();
    let install_root = root.clone();
    let install = async move {
        // This loader folder is created by the same create call, so it is
        // the one case where the parent may be hidden behind the instance.
        write_test_version(&install_root, "fabric-loader-0.16.9-1.21.1", false, json!({
            "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" },
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
        }));
        Ok::<_, String>((
            "1.21.1".into(),
            "fabric-loader-0.16.9-1.21.1".into(),
            "0.16.9".into(),
        ))
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let named = runtime
        .block_on(create_game_instance_with(
            &state,
            Some("Survival".into()),
            "1.21.1".into(),
            "fabric".into(),
            install,
        ))
        .unwrap();
    assert_eq!(named.derived_from.as_deref(), Some("fabric-loader-0.16.9-1.21.1"));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let parent = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "fabric-loader-0.16.9-1.21.1")
        .unwrap()
        .clone();
    let visible = active_folder_instances(&state.snapshot().unwrap());
    assert!(visible.iter().any(|instance| instance.id == named.id));
    assert!(
        !visible.iter().any(|instance| instance.id == parent.id),
        "the loader profile created by this call is hidden"
    );
    assert!(root.join("versions/fabric-loader-0.16.9-1.21.1").is_dir(), "kept on disk");
    let restored = crate::instance_restore::restore_instance_inner(&state, &parent.id).unwrap();
    assert!(!restored.hidden);
    assert_eq!(restored.derived_from, None);
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(active_folder_instances(&state.snapshot().unwrap())
        .iter()
        .any(|instance| instance.id == parent.id));
    assert_eq!(
        state
            .snapshot()
            .unwrap()
            .instances
            .iter()
            .find(|instance| instance.id == named.id)
            .unwrap()
            .derived_from,
        None,
        "restoring the parent detaches the child so the next scan keeps it visible"
    );
}

#[test]
fn instance_ids_are_stable_across_path_spellings_and_old_records_keep_theirs() {
    assert_eq!(
        crate::instance_records::version_instance_id("C:\\Games\\.minecraft\\", "1.21.1"),
        crate::instance_records::version_instance_id("c:/games/.minecraft", "1.21.1")
    );
    let (_holder, root, state) = version_fixture();
    state
        .update(|data| {
            data.instances.push(Instance {
                id: "vx-old-spelling".into(),
                name: "Old".into(),
                version_id: "1.21.1".into(),
                game_directory: root.join("versions/1.21.1").to_string_lossy().into_owned(),
                kind: "version".into(),
                game_folder: root.to_string_lossy().into_owned(),
                isolated: true,
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let record = state
        .snapshot()
        .unwrap()
        .instances
        .into_iter()
        .find(|instance| instance.version_id == "1.21.1")
        .unwrap();
    assert_eq!(record.id, "vx-old-spelling", "existing ids never change under a scan");
}

#[cfg(windows)]
#[test]
fn version_case_rename_keeps_the_record_and_rebases_only_isolated_paths() {
    for isolated in [true, false] {
        let (_holder, root, state) = version_fixture();
        write_test_version(&root, "Pack", false, json!({"id":"Pack", "inheritsFrom":"1.21.1"}));
        if !isolated {
            std::fs::create_dir(root.join("saves")).unwrap();
        }
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let before = state.update(|data| {
            let item = data.instances.iter_mut().find(|i| i.version_id == "Pack").unwrap();
            item.notes = "keep".into();
            item.name = "Custom name".into();
            if isolated {
                item.icon_path = Some(root.join("versions/Pack/icon.png").display().to_string());
            }
            Ok(item.clone())
        }).unwrap();
        let renamed = root.join("versions/pack");
        std::fs::rename(root.join("versions/Pack"), &renamed).unwrap();
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let snapshot = state.snapshot().unwrap();
        assert_eq!(snapshot.instances.len(), 2, "base and one pack");
        let item = snapshot.instances.iter().find(|i| i.id == before.id).unwrap();
        assert_eq!(item.version_id, "pack");
        assert!(item.issue.is_none(), "{:?}", item.issue);
        replace_version_folder_profile(&root, "pack", &json!({"id":"pack","inheritsFrom":"1.21.1"}),
            |_, _, _| Ok(()), |_, _| Ok(())).unwrap();
        assert_eq!(item.name, before.name);
        assert_eq!(item.notes, before.notes);
        assert_eq!(item.isolated, isolated);
        if isolated {
            assert_eq!(Path::new(&item.game_directory), renamed);
            assert_eq!(Path::new(item.icon_path.as_ref().unwrap()), renamed.join("icon.png"));
        } else {
            assert_eq!(item.game_directory, before.game_directory);
        }
    }
}

#[cfg(windows)]
#[test]
fn version_case_rename_reuses_the_registration_before_a_scan() {
    let (_holder, root, state) = version_fixture();
    let folder = &state.snapshot().unwrap().config.game_directory;
    write_test_version(&root, "Pack", false, json!({"id":"Pack", "inheritsFrom":"1.21.1"}));
    let register = |name: &str| {
        let path = root.join("versions").join(name);
        let value = crate::instance_scan::build_version_instance(name, name, &path, folder, "vanilla", "").unwrap();
        crate::instance_scan::register_version_instance(&state, value).unwrap()
    };
    let original = register("Pack");
    std::fs::rename(root.join("versions/Pack"), root.join("versions/pack")).unwrap();
    let renamed = register("pack");
    assert_eq!(renamed.id, original.id);
    assert_eq!(renamed.version_id, "pack");
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn a_second_version_scan_does_not_rewrite_state_json() {
    let (_holder, _root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let file = state.data_dir.join("state.json");
    let first = std::fs::read(&file).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert_eq!(
        std::fs::read(&file).unwrap(),
        first,
        "an unchanged scan must not bump writeGeneration"
    );
}

#[test]
fn several_game_folders_are_scanned_and_only_the_active_one_is_listed() {
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/version-model-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let first_root = holder.path().join("first");
    let second_root = holder.path().join("second");
    for root in [&first_root, &second_root] {
        std::fs::create_dir_all(root).unwrap();
        write_test_version(root, "1.21.1", true, json!({
            "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main"
        }));
    }
    let mut config = Config {
        game_directory: first_root.to_string_lossy().into_owned(),
        game_folders: vec![
            crate::models::GameFolder { path: first_root.to_string_lossy().into_owned(), label: "A".into(), active: true, ..Default::default() },
            crate::models::GameFolder { path: second_root.to_string_lossy().into_owned(), label: "B".into(), active: false, ..Default::default() },
        ],
        ..Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    );
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let first_text = first_root.to_string_lossy().into_owned();
    let second_text = second_root.to_string_lossy().into_owned();
    let snapshot = state.snapshot().unwrap();
    assert_eq!(snapshot.instances.len(), 2);
    assert!(snapshot.instances.iter().any(|instance| instance.game_folder == first_text));
    assert!(snapshot.instances.iter().any(|instance| instance.game_folder == second_text));
    let active = active_folder_instances(&snapshot);
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].game_folder, first_text);
    set_active_game_folder_inner(&state, &second_text).unwrap();
    let active = active_folder_instances(&state.snapshot().unwrap());
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].game_folder, second_text);
}

#[test]
fn the_active_game_folder_refuses_a_path_that_is_not_configured() {
    let (_holder, root, state) = version_fixture();
    let other = root.parent().unwrap().join("other-game");
    std::fs::create_dir_all(&other).unwrap();
    state.update(|data| {
        data.config.game_folders.push(crate::models::GameFolder {
            path: other.to_string_lossy().into_owned(),
            label: "Other".into(),
            active: false,
            ..Default::default()
        });
        Ok(())
    }).unwrap();
    let saved = set_active_game_folder_inner(&state, &other.to_string_lossy()).unwrap();
    assert_eq!(
        crate::storage::configured_game_root(Path::new(&saved.game_directory)).unwrap(),
        crate::storage::configured_game_root(&other).unwrap()
    );
    let other_text = other.to_string_lossy().into_owned();
    assert!(saved.game_folders.iter().any(|folder| folder.active && folder.path == other_text));
    let error = set_active_game_folder_inner(&state, "E:/not-configured").unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "gameFolder.notFound");
}

#[test]
fn n4_a_vanilla_named_create_does_not_hide_the_users_existing_instance() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let before = state.snapshot().unwrap();
    let base = before
        .instances
        .iter()
        .find(|instance| instance.version_id == "1.21.1")
        .unwrap()
        .clone();
    let base_isolated = base.isolated;
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let install = async { Ok::<_, String>(("1.21.1".into(), "1.21.1".into(), String::new())) };
    let named = runtime
        .block_on(create_game_instance_with(
            &state,
            Some("Survival".into()),
            "1.21.1".into(),
            "vanilla".into(),
            install,
        ))
        .unwrap();
    let task = &state.control.list()[0];
    assert_eq!(task.result_instance_id.as_ref(), Some(&named.id));
    assert_eq!(serde_json::to_value(task).unwrap()["resultGameFolder"], named.game_folder);
    assert_eq!(named.derived_from, None, "the pre-existing base is not hidden");
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let visible = active_folder_instances(&state.snapshot().unwrap());
    assert!(visible.iter().any(|instance| instance.id == base.id), "the user's 1.21.1 stays visible");
    assert!(visible.iter().any(|instance| instance.id == named.id));

    // Typing the existing official folder name is refused before install
    // and never rewrites the shared record to isolated.
    let installed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = installed.clone();
    let install = async move {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok::<_, String>(("1.21.1".into(), "1.21.1".into(), String::new()))
    };
    let error = runtime
        .block_on(create_game_instance_with(
            &state,
            Some("1.21.1".into()),
            "1.21.1".into(),
            "vanilla".into(),
            install,
        ))
        .unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "instance.folderNameTaken");
    assert!(!installed.load(std::sync::atomic::Ordering::SeqCst), "nothing was installed");
    let after = state.snapshot().unwrap();
    let base_after = after.instances.iter().find(|instance| instance.id == base.id).unwrap();
    assert_eq!(base_after.isolated, base_isolated, "the existing instance was not silently re-isolated");
    assert!(root.join("versions/1.21.1").is_dir());
}

#[test]
fn n4_deleting_a_named_instance_reveals_the_loader_parent_it_hid() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "fabric-loader-0.16.9-1.21.1", false, json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.16.9" },
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let parent = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "fabric-loader-0.16.9-1.21.1")
        .unwrap()
        .clone();
    // Promoting an already existing profile does not create its parent and
    // therefore must not hide it.
    let promoted = create_instance_from_version_inner(
        &state,
        Some("Survival".into()),
        "fabric-loader-0.16.9-1.21.1".into(),
    )
    .unwrap();
    assert_eq!(promoted.derived_from, None);
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(active_folder_instances(&state.snapshot().unwrap())
        .iter()
        .any(|instance| instance.id == parent.id), "the existing loader folder stays visible");

    // A loader installed by a new create call is created by that call and
    // may be hidden behind the named instance.
    let install_root = root.clone();
    let install = async move {
        write_test_version(&install_root, "fabric-loader-0.18.0-1.21.1", false, json!({
            "id": "fabric-loader-0.18.0-1.21.1", "inheritsFrom": "1.21.1",
            "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
            "launcherMetadata": { "loader": "fabric", "loaderVersion": "0.18.0" },
            "libraries": [{ "name": "net.fabricmc:fabric-loader:0.18.0" }]
        }));
        assert!(install_root
            .join("versions/fabric-loader-0.18.0-1.21.1/fabric-loader-0.18.0-1.21.1.json")
            .is_file());
        Ok::<_, String>((
            "1.21.1".into(),
            "fabric-loader-0.18.0-1.21.1".into(),
            "0.18.0".into(),
        ))
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let child = runtime
        .block_on(create_game_instance_with(
            &state,
            Some("New Survival".into()),
            "1.21.1".into(),
            "fabric".into(),
            install,
        ))
        .unwrap();
    assert_eq!(child.derived_from.as_deref(), Some("fabric-loader-0.18.0-1.21.1"));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(!active_folder_instances(&state.snapshot().unwrap())
        .iter()
        .any(|instance| instance.version_id == "fabric-loader-0.18.0-1.21.1"));
    delete_instance_inner(&state, &child.id, true, true).unwrap();
    let after = state.snapshot().unwrap();
    assert!(crate::instance_records::visible_instances(&after).iter().any(|instance| {
        instance.version_id == "fabric-loader-0.18.0-1.21.1" && !instance.hidden
    }), "deleting the child reveals its parent");
}

fn patched_fabric() -> Value {
    json!({
        "id": "Pack", "jar": "Pack", "root": true,
        "patches": [
            { "id": "fabric", "priority": 30000, "mainClass": "loader.Main",
              "libraries": [{ "name": "net.fabricmc:fabric-loader:0.15.11" }] },
            { "id": "game", "version": "1.20.4", "priority": 0,
              "mainClass": "net.minecraft.client.main.Main", "libraries": [],
              "arguments": { "game": ["--username", "${auth_player_name}"] } }
        ]
    })
}

#[test]
fn copying_a_patches_only_profile_renames_only_the_version() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut game_only = patched_fabric();
    game_only["patches"].as_array_mut().unwrap().remove(0);
    for mut expected in [patched_fabric(), game_only] {
        let (_holder, root, state) = version_fixture();
        write_test_version(&root, "Pack", true, expected.clone());
        crate::instance_scan::sync_version_instances(&state).unwrap();
        let source = state.snapshot().unwrap().instances.into_iter().find(|i| i.version_id == "Pack").unwrap();
        runtime.block_on(copy_instance_inner(&state, &source.id, Some("Second"))).unwrap();
        expected["id"] = json!("Second");
        expected["jar"] = json!("Second");
        let path = root.join("versions/Second/Second.json");
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap(), expected);
        assert!(root.join("versions/Second/Second.jar").is_file());
    }
}

#[test]
fn rescanning_a_vanilla_registration_finds_the_loader_in_patches() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "Pack", true, patched_fabric());
    let registered = crate::instance_scan::build_version_instance(
        "Pack", "Pack", &root.join("versions/Pack"), &root.to_string_lossy(), "vanilla", "",
    ).unwrap();
    let id = registered.id.clone();
    crate::instance_scan::register(&state, registered).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let updated = crate::instance_guards::instance(&state.snapshot().unwrap(), &id).unwrap();
    assert_eq!((updated.loader.as_str(), updated.loader_version.as_str()), ("fabric", "0.15.11"));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let again = crate::instance_guards::instance(&state.snapshot().unwrap(), &id).unwrap();
    assert_eq!((again.loader, again.loader_version), (updated.loader, updated.loader_version));
}

#[test]
fn n7_copying_a_complete_merged_profile_keeps_each_argument_once() {
    let (_holder, root, state) = version_fixture();
    let source_dir = root.join("versions/Merged");
    std::fs::create_dir_all(&source_dir).unwrap();
    let merged = json!({
        "id": "Merged", "jar": "Merged",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }],
        "arguments": { "game": [
            "--username", "${auth_player_name}",
            "--uuid", "${auth_uuid}",
            "--accessToken", "${auth_access_token}"
        ]}
    });
    std::fs::write(source_dir.join("Merged.json"), merged.to_string()).unwrap();
    std::fs::write(source_dir.join("Merged.jar"), b"merged client").unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "Merged")
        .unwrap()
        .clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let copied = runtime
        .block_on(copy_instance_inner(&state, &source.id, Some("Merged Copy")))
        .unwrap();
    let profile: Value = serde_json::from_slice(
        &std::fs::read(root.join("versions/Merged Copy/Merged Copy.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(profile["id"], "Merged Copy");
    assert_eq!(profile["jar"], "Merged Copy", "the copied jar is renamed");
    assert!(profile.get("inheritsFrom").is_none(), "a complete profile is not made to inherit");
    let arguments: Vec<_> = profile["arguments"]["game"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(arguments.iter().filter(|value| **value == "--username").count(), 1);
    assert_eq!(arguments.iter().filter(|value| **value == "--accessToken").count(), 1);
    assert_eq!(copied.version_id, "Merged Copy");

    // A new folder made from it continues it instead of copying it, so the
    // arguments still appear once.
    assert_eq!(
        instance_profile_value(&root, "Continued", "1.21.1", "Merged", "fabric").unwrap(),
        json!({ "id": "Continued", "inheritsFrom": "Merged" })
    );

    // Also when the version carries no loader.
    assert_eq!(
        instance_profile_value(&root, "Continued", "1.21.1", "Merged", "vanilla").unwrap(),
        json!({ "id": "Continued", "inheritsFrom": "Merged" })
    );

    // The source folder can never become the copy's base through jar or id.
    let source_instance = Instance {
        version_id: "Merged".into(),
        ..Instance::default()
    };
    assert_eq!(
        copy_profile_base(&root, &source_instance, "Merged Copy", &merged).unwrap_err(),
        crate::errors::instances::BASE_VERSION_UNKNOWN
    );
}

/// A version folder with everything in one profile, as other launchers
/// install it.
fn complete_version(root: &Path, state: &LauncherState) -> Instance {
    write_test_version(root, "My Fabric", true, json!({
        "id": "My Fabric", "clientVersion": "1.21.1",
        "mainClass": "net.fabricmc.loader.impl.launch.knot.KnotClient",
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }],
        "arguments": { "game": ["--username", "${auth_player_name}", "--mine"] }
    }));
    crate::instance_scan::sync_version_instances(state).unwrap();
    state.snapshot().unwrap().instances.into_iter()
        .find(|instance| instance.version_id == "My Fabric").unwrap()
}

fn standalone_fabric_fixture(root: &Path, state: &LauncherState) -> (Instance, Value) {
    let libraries = |loader: &str, asm: &str| {
        let mut libs: Vec<Value> = ["asm", "asm-analysis", "asm-commons", "asm-util", "asm-tree"]
            .iter().map(|name| json!({"name":format!("org.ow2.asm:{name}:{asm}")})).collect();
        libs.extend([
            json!({"name":"net.fabricmc:intermediary:1.20.4"}),
            json!({"name":"net.fabricmc:sponge-mixin:0.17.5+mixin.0.8.7"}),
            json!({"name":format!("net.fabricmc:fabric-loader:{loader}")}),
        ]);
        libs
    };
    let mut old = libraries("0.15.11", "9.6");
    old.insert(2, json!({"name":"com.mojang:authlib:6.0", "custom":true}));
    let main = "net.fabricmc.loader.impl.launch.knot.KnotClient";
    let emulate = "-DFabricMcEmu= net.minecraft.client.main.Main ";
    write_test_version(root, "Aurora", true, json!({
        "id":"Aurora", "clientVersion":"1.20.4", "mainClass":main,
        "downloads":{"client":{"size":10}}, "libraries":old,
        "arguments":{"game":["--username","Aurora","--custom"],"jvm":[{"rules":[],"value":"-Xss1M"},emulate,"-Dmine=true"]}
    }));
    crate::instance_scan::sync_version_instances(state).unwrap();
    let instance = state.snapshot().unwrap().instances.into_iter().find(|v| v.version_id == "Aurora").unwrap();
    let mut new = libraries("0.20.1", "9.10.1");
    new.reverse();
    let installed = json!({
        "id":"fabric-loader-0.20.1-1.20.4", "inheritsFrom":"1.20.4", "mainClass":main,
        "launcherMetadata":{"loader":"fabric","loaderVersion":"0.20.1"},
        "libraries":new, "arguments":{"game":[],"jvm":["-XX:+UnlockDiagnosticVMOptions","-XX:-UseBASE64Intrinsics",emulate]}
    });
    (instance, installed)
}

#[test]
fn standalone_fabric_updates_in_place_with_a_restorable_backup() {
    let (_holder, root, state) = version_fixture();
    let (instance, installed) = standalone_fabric_fixture(&root, &state);
    let original = read_test_profile(&root, "Aurora");
    let plan = |loader| crate::instance_loader::plan_loader_switch(&state, &instance.id, loader, Some("0.20.1".into()));
    assert!(plan("fabric").is_ok());
    assert_eq!(plan("quilt").err().unwrap().code, crate::errors::INSTANCE_LOADER_SWITCH_SHARED);
    let update = Update::inspect(&state, &instance, "1.20.4").unwrap();
    let result = tokio::runtime::Runtime::new().unwrap().block_on(crate::instance_loader::run_loader_switch(
        &state, &instance, crate::instance_loader::LoaderSwitchBackup::StandaloneFabric(update), "fabric", "0.20.1", async {
            let id = installed["id"].as_str().unwrap().to_owned();
            write_test_version(&root, &id, false, installed);
            Ok((id, "fabric".into(), "0.20.1".into()))
        },
    )).unwrap();
    assert_eq!(result.instance.version_id, "Aurora");
    assert_eq!(result.instance.loader_version, "0.20.1");
    let id = result.backup_id.unwrap();
    let path = state.data_dir.join("instance-backups").join(&instance.id).join(format!("{id}.zip"));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    assert_eq!(serde_json::from_reader::<_, Value>(zip.by_name("Aurora.json").unwrap()).unwrap(), original);
    let profile = read_test_profile(&root, "Aurora");
    assert_eq!(profile["id"], "Aurora");
    assert!(profile.get("inheritsFrom").is_none());
    assert_eq!(profile["arguments"]["game"], original["arguments"]["game"]);
    assert_eq!(profile["arguments"]["jvm"], json!(["-XX:+UnlockDiagnosticVMOptions", "-XX:-UseBASE64Intrinsics",
        "-DFabricMcEmu= net.minecraft.client.main.Main ", {"rules":[],"value":"-Xss1M"}, "-Dmine=true"]));
    assert_eq!(profile["libraries"][0]["name"], "org.ow2.asm:asm:9.10.1");
    assert_eq!(profile["libraries"][2], original["libraries"][2]);
    assert_eq!(profile["libraries"][8]["name"], "net.fabricmc:fabric-loader:0.20.1");
    assert_eq!(std::fs::read(root.join("versions/Aurora/Aurora.jar")).unwrap(), b"client jar");
    assert!(state.snapshot().unwrap().pending_loader_switches.is_empty());
    crate::instance_scan::sync_version_instances(&state).unwrap();
    assert!(state.snapshot().unwrap().instances.iter().any(|v| v.id == instance.id && v.loader_version == "0.20.1"));
}

#[test]
fn standalone_fabric_refuses_unknown_dependencies_and_rolls_back_a_failed_commit() {
    let (_holder, root, state) = version_fixture();
    let (instance, installed) = standalone_fabric_fixture(&root, &state);
    let update = Update::inspect(&state, &instance, "1.20.4").unwrap();
    let id = installed["id"].as_str().unwrap();
    let path = root.join("versions/Aurora/Aurora.json");
    let before = std::fs::read(&path).unwrap();
    let apply = || update.replace(&state, &instance, id, "0.20.1", |_, _, _| Ok(()),
        |_, _| Err::<(), _>("commit failed".to_owned())).unwrap_err();
    for field in ["libraries", "flags", "duplicate", "game"] {
        let mut invalid = installed.clone();
        match field {
            "libraries" => invalid["libraries"][2]["name"] = json!("org.example:other:1"),
            "duplicate" => invalid["libraries"][2] = installed["libraries"][0].clone(),
            "game" => invalid["inheritsFrom"] = json!("1.21.1"),
            _ => invalid["arguments"]["jvm"] = json!(["-Dunknown=true"]),
        }
        write_test_version(&root, id, false, invalid);
        assert_eq!(apply(), crate::errors::INSTANCE_LOADER_SWITCH_SHARED);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    write_test_version(&root, id, false, installed.clone());
    assert_eq!(apply(), "commit failed");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let mut edited = before.clone();
    edited.push(b' ');
    let conflict = update.replace(&state, &instance, id, "0.20.1", |path, _, _| {
        std::fs::write(path, &edited).unwrap();
        Ok(())
    }, |_, _| Ok(()));
    assert_eq!(conflict.unwrap_err(), crate::errors::STORAGE_STATE_CHANGED);
    assert_eq!(apply(), crate::errors::STORAGE_STATE_CHANGED);
    assert_eq!(std::fs::read(&path).unwrap(), edited);
    write_test_version(&root, "AuroraChild", false, json!({"id":"AuroraChild","inheritsFrom":"Aurora"}));
    assert_eq!(apply(), crate::errors::INSTANCE_LOADER_SWITCH_SHARED);
    assert_eq!(Update::inspect(&state, &instance, "1.20.4").unwrap_err(),
        crate::errors::INSTANCE_LOADER_SWITCH_SHARED);
}

#[test]
fn a_loader_switch_never_rewrites_an_unrecognized_complete_version() {
    let (_holder, root, state) = version_fixture();
    let instance = complete_version(&root, &state);
    let path = root.join("versions/My Fabric/My Fabric.json");
    let before = std::fs::read(&path).unwrap();
    for loader_version in ["0.16.9", "0.17.0", "latest"] {
        let error = crate::instance_loader::plan_loader_switch(
            &state, &instance.id, "fabric", Some(loader_version.into()),
        ).err().unwrap();
        assert_eq!(error.code, crate::errors::INSTANCE_LOADER_SWITCH_SHARED, "{loader_version}");
    }
    write_test_version(&root, "fabric-loader-0.17.0-1.21.1", false, json!({
        "id": "fabric-loader-0.17.0-1.21.1", "inheritsFrom": "1.21.1", "mainClass": "loader.Main", "libraries": []
    }));
    assert_eq!(
        rewrite_version_folder_profile(&state, &instance, "fabric-loader-0.17.0-1.21.1", "fabric").unwrap_err(),
        crate::errors::INSTANCE_LOADER_SWITCH_SHARED
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn an_instance_made_from_a_complete_version_knows_its_loader_build() {
    let (_holder, root, state) = version_fixture();
    complete_version(&root, &state);
    let created = create_instance_from_version_impl(&state, Some("Second".into()), "My Fabric".into(), None).unwrap();
    assert_eq!((created.loader.as_str(), created.loader_version.as_str()), ("fabric", "0.16.9"));
    state.update(|data| {
        data.instances.iter_mut().for_each(|instance| instance.loader_version.clear());
        Ok(())
    }).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    for instance in state.snapshot().unwrap().instances.iter().filter(|instance| instance.loader == "fabric") {
        assert_eq!(instance.loader_version, "0.16.9", "{}", instance.version_id);
    }
}

#[test]
fn an_instance_made_from_a_loader_child_keeps_the_loader_between() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "fabric-loader-0.16.9-1.21.1", false, json!({
        "id": "fabric-loader-0.16.9-1.21.1", "inheritsFrom": "1.21.1", "mainClass": "loader.Main",
        "libraries": [{ "name": "net.fabricmc:fabric-loader:0.16.9" }]
    }));
    for (folder, key) in [("Through Jar", "jar"), ("Through Parent", "inheritsFrom")] {
        write_test_version(&root, folder, false, json!({
            "id": folder, (key): "fabric-loader-0.16.9-1.21.1", "arguments": { "jvm": ["-Dcustom=true"] }
        }));
        let name = format!("{folder} Two");
        let created = create_instance_from_version_impl(&state, Some(name.clone()), folder.into(), None).unwrap();
        assert_eq!(created.loader, "fabric", "{key}");
        assert_eq!(read_test_profile(&root, &name), json!({
            "id": name, "inheritsFrom": "fabric-loader-0.16.9-1.21.1", "arguments": { "jvm": ["-Dcustom=true"] }
        }));
        assert_eq!(
            crate::version_context::installed_version(&root, &name).unwrap(),
            ("1.21.1".into(), "fabric".into(), "0.16.9".into()), "{key}"
        );
    }
}

#[test]
fn a_copied_version_brings_its_private_client_under_the_new_name() {
    let (_holder, root, state) = version_fixture();
    complete_version(&root, &state);
    let private = root.join("versions/My Fabric/.voxelight-client");
    std::fs::create_dir_all(&private).unwrap();
    std::fs::write(private.join("My Fabric.jar"), b"official client").unwrap();
    let source = state.snapshot().unwrap().instances.into_iter().find(|record| record.version_id == "My Fabric").unwrap();
    copy_version_folder(&state, &source, &root, "Second").unwrap();
    let copied = root.join("versions/Second/.voxelight-client");
    assert_eq!(std::fs::read(copied.join("Second.jar")).unwrap(), b"official client");
    assert!(!copied.join("My Fabric.jar").exists());
    assert!(private.join("My Fabric.jar").is_file());
}

#[test]
fn copying_a_child_of_an_unknown_loader_keeps_its_start_options() {
    let (_holder, root, state) = version_fixture();
    let arguments = "--username ${auth_player_name} --tweakClass com.mumfrey.liteloader.launch.LiteLoaderTweaker";
    write_test_version(&root, "Lite", false, json!({
        "id": "Lite", "jar": "1.21.1", "mainClass": "net.minecraft.launchwrapper.Launch",
        "minecraftArguments": arguments, "libraries": [{ "name": "com.mumfrey:liteloader:1.8.9" }]
    }));
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state.snapshot().unwrap().instances.into_iter().find(|record| record.version_id == "Lite").unwrap();
    copy_version_folder(&state, &source, &root, "Lite Two").unwrap();
    assert_eq!(read_test_profile(&root, "Lite Two"), json!({
        "id": "Lite Two", "inheritsFrom": "1.21.1", "mainClass": "net.minecraft.launchwrapper.Launch",
        "minecraftArguments": arguments, "libraries": [{ "name": "com.mumfrey:liteloader:1.8.9" }]
    }));
}

#[test]
fn n9_copy_refuses_an_official_name() {
    let (_holder, root, state) = version_fixture();
    let source_dir = root.join("versions/Copy Source");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(source_dir.join("Copy Source.json"), json!({
        "id": "Copy Source", "inheritsFrom": "1.21.1",
        "mainClass": "net.minecraft.client.main.Main", "libraries": []
    }).to_string()).unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "Copy Source")
        .unwrap()
        .clone();
    let manifest = json!({
        "latest": { "release": "1.19.4", "snapshot": "1.19.4" },
        "versions": [{
            "id": "1.19.4", "type": "release",
            "url": "https://piston-meta.mojang.com/v1/packages/a/1.19.4.json",
            "sha1": "a".repeat(40)
        }]
    });
    std::fs::write(state.data_dir.join("version-manifest-mojang.json"), manifest.to_string()).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime
        .block_on(copy_instance_inner(&state, &source.id, Some("1.19.4")))
        .unwrap_err();
    assert_eq!(crate::errors::expected(error).code, "instance.officialVersionName");
    assert!(!root.join("versions/1.19.4").exists());
}

#[test]
fn n8_a_failed_copy_stage_is_never_published() {
    let (_holder, root, state) = version_fixture();
    let source_dir = root.join("versions/Source");
    std::fs::create_dir_all(source_dir.join("mods")).unwrap();
    std::fs::write(source_dir.join("Source.json"), json!({
        "id": "Source", "inheritsFrom": "1.21.1",
        "mainClass": "net.minecraft.client.main.Main", "libraries": []
    }).to_string()).unwrap();
    std::fs::write(source_dir.join("mods/a.jar"), b"a mod").unwrap();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let source = state
        .snapshot()
        .unwrap()
        .instances
        .iter()
        .find(|instance| instance.version_id == "Source")
        .unwrap()
        .clone();
    set_copy_stage_hook(
        "Incomplete Copy",
        Some(Box::new(|stage: &Path| {
            let _ = std::fs::remove_dir_all(stage.join("mods"));
        })),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = runtime
        .block_on(copy_instance_inner(&state, &source.id, Some("Incomplete Copy")))
        .unwrap_err();
    assert!(error.contains("缺少文件"), "{error}");
    assert!(!root.join("versions/Incomplete Copy").exists(), "nothing was published");
    set_copy_stage_hook("Incomplete Copy", None);
}

#[test]
fn n3_a_path_without_a_recycle_bin_is_refused_before_deleting() {
    use std::sync::{Arc, Mutex};
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    let seen = Arc::new(Mutex::new(false));
    let recorded = seen.clone();
    set_recycle_support_hook(Some(Box::new(move |_path: &Path| {
        *recorded.lock().unwrap() = true;
        Err(RECYCLE_NETWORK_SHARE.into())
    })));
    let error = crate::errors::expected(
        delete_instance_inner(&state, &id, true, false).unwrap_err(),
    );
    assert_eq!(error.code, "instance.recycleUnavailable");
    assert_eq!(error.params["reason"], RECYCLE_NETWORK_SHARE);
    assert!(*seen.lock().unwrap());
    assert!(root.join("versions/1.21.1").is_dir());
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
    set_recycle_support_hook(None);
    set_recycle_hook(None);
}

#[test]
fn n3_recycle_flags_include_the_warning_and_error_ui_and_long_paths_are_extended() {
    #[cfg(all(windows, not(target_pointer_width = "32")))]
    {
        let flags = recycle_flags();
        assert_eq!(flags & 0x4000, 0x4000, "FOF_WANTNUKEWARNING");
        assert_eq!(flags & 0x0400, 0x0400, "FOF_NOERRORUI");
        assert_eq!(flags & 0x0040, 0x0040, "FOF_ALLOWUNDO");
    }
}

#[cfg(windows)]
fn shell_text(wide: &[u16]) -> String {
    assert_eq!(&wide[wide.len() - 2..], [0, 0], "the list is double-NUL terminated");
    String::from_utf16(&wide[..wide.len() - 2]).unwrap()
}

#[test]
#[cfg(windows)]
fn h1_the_shell_gets_a_plain_path_and_never_a_verbatim_or_too_long_one() {
    // A verbatim path (what canonicalize returns) loses its prefix: the
    // shell namespace cannot parse `\\?\`.
    let verbatim = recycle_shell_path(Path::new(r"\\?\C:\Games\.minecraft\versions\Pack")).unwrap();
    assert_eq!(shell_text(&verbatim), r"C:\Games\.minecraft\versions\Pack");
    // A plain path is passed unchanged, with forward slashes and a
    // trailing separator normalized.
    let plain = recycle_shell_path(Path::new(r"D:\mc\versions\1.21.1")).unwrap();
    assert_eq!(shell_text(&plain), r"D:\mc\versions\1.21.1");
    let slashes = recycle_shell_path(Path::new("D:/mc/versions/Pack/")).unwrap();
    assert_eq!(shell_text(&slashes), r"D:\mc\versions\Pack");
    // MAX_PATH counts the NUL: 259 characters fit, 260 do not.
    let fits = format!(r"C:\{}", "a".repeat(256));
    assert_eq!(fits.len(), 259);
    assert_eq!(shell_text(&recycle_shell_path(Path::new(&fits)).unwrap()), fits);
    let long = format!(r"C:\{}", "a".repeat(257));
    assert_eq!(recycle_shell_path(Path::new(&long)), Err(RECYCLE_PATH_TOO_LONG));
    let long_verbatim = format!(r"\\?\C:\{}", "b".repeat(300));
    assert_eq!(recycle_shell_path(Path::new(&long_verbatim)), Err(RECYCLE_PATH_TOO_LONG));
    // Shares and names a plain path would misread are refused, never
    // rewritten into another file.
    assert_eq!(
        recycle_shell_path(Path::new(r"\\server\share\versions\Pack")),
        Err(RECYCLE_NETWORK_SHARE)
    );
    assert_eq!(
        recycle_shell_path(Path::new(r"\\?\UNC\server\share\versions\Pack")),
        Err(RECYCLE_NETWORK_SHARE)
    );
    assert_eq!(
        recycle_shell_path(Path::new(r"\\?\C:\Games\versions\Pack.")),
        Err(RECYCLE_UNSUPPORTED_PATH)
    );
    // The same names in a plain spelling: the shell would silently drop
    // the dot or resolve the parent and recycle another folder.
    for misread in [
        r"C:\Games\versions\Pack.",
        r"C:\Games\versions\Pack ",
        r"C:\Games\..\versions\Pack",
        r"C:\Games\versions\CON",
    ] {
        assert_eq!(recycle_shell_path(Path::new(misread)), Err(RECYCLE_UNSUPPORTED_PATH), "{misread}");
    }
    assert_eq!(recycle_shell_path(Path::new(r"versions\Pack")), Err(RECYCLE_UNSUPPORTED_PATH));
}

#[test]
#[cfg(windows)]
fn h1_a_version_folder_too_long_for_the_shell_is_refused_and_kept() {
    // The real delete flow, without any recycle stub: the drive check
    // runs against the real fixed drive, and the path check refuses the
    // folder before the shell is called.
    let holder = crate::staging::StagingDirectory::create(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/version-model-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let root = holder.path().join("g".repeat(200));
    std::fs::create_dir_all(&root).unwrap();
    write_test_version(&root, "1.21.1", true, json!({
        "id": "1.21.1", "type": "release", "mainClass": "net.minecraft.client.main.Main"
    }));
    let mut config = Config {
        game_directory: root.to_string_lossy().into_owned(),
        ..Config::default()
    };
    config.normalize_game_folders();
    let state = LauncherState::test_fixture(
        holder.path().join("data"),
        Persisted { config, ..Default::default() },
        crate::storage::test_client(),
    );
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    let error = crate::errors::expected(
        delete_instance_inner(&state, &id, true, false).unwrap_err(),
    );
    assert_eq!(error.code, "instance.recycleUnavailable");
    assert_eq!(error.params["reason"], RECYCLE_PATH_TOO_LONG);
    assert!(root.join("versions/1.21.1/1.21.1.json").is_file(), "nothing was deleted");
    assert_eq!(state.snapshot().unwrap().instances.len(), 1, "the record stays");
    // The separately confirmed permanent delete still works for it.
    delete_instance_inner(&state, &id, true, true).unwrap();
    assert!(!root.join("versions/1.21.1").exists());
}

#[test]
#[cfg(all(windows, not(target_pointer_width = "32")))]
fn l4_a_removable_drive_is_refused_before_the_shell_could_ask() {
    // The real support check with a reported drive type: removable media
    // have no Recycle Bin, so nothing reaches the shell or its dialog.
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    for (kind, reason) in [
        (DRIVE_REMOVABLE, RECYCLE_NO_BIN),
        (DRIVE_REMOTE, RECYCLE_NETWORK_SHARE),
        (5, RECYCLE_NO_BIN),
        (0, RECYCLE_UNKNOWN_DRIVE),
    ] {
        set_drive_type_hook(Some(kind));
        let error = crate::errors::expected(
            delete_instance_inner(&state, &id, true, false).unwrap_err(),
        );
        set_drive_type_hook(None);
        assert_eq!(error.code, "instance.recycleUnavailable", "drive type {kind}");
        assert_eq!(error.params["reason"], reason, "drive type {kind}");
        assert!(root.join("versions/1.21.1").is_dir());
    }
    assert_eq!(recycle_drive_verdict(DRIVE_FIXED), Ok(()));
    assert_eq!(state.snapshot().unwrap().instances.len(), 1);
}

#[test]
fn l4_the_launcher_window_owns_the_recycle_call() {
    use std::sync::{Arc, Mutex};
    let (_holder, _root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    let seen = Arc::new(Mutex::new(None));
    let recorded = seen.clone();
    set_recycle_hook(Some(Box::new(move |_path: &Path, owner: Option<isize>| {
        *recorded.lock().unwrap() = Some(owner);
        Ok(())
    })));
    delete_instance_with_owner(&state, &id, true, false, Some(0x1234)).unwrap();
    set_recycle_hook(None);
    assert_eq!(*seen.lock().unwrap(), Some(Some(0x1234)), "the window handle reaches the shell call");
}

#[test]
fn l6_an_unusable_game_folder_is_reported_with_a_reason_code() {
    let (_holder, root, state) = version_fixture();
    let mut config = state.snapshot().unwrap().config;
    // A hand-edited list can hold a path the launcher cannot use.
    config.game_folders.push(GameFolder {
        path: r"relative\.minecraft".into(),
        label: String::new(),
        active: false,
        ..Default::default()
    });
    let error = expected(game_folder_to_open(&config, r"relative\.minecraft").unwrap_err());
    assert_eq!(error.code, "gameFolder.unavailable");
    assert_eq!(error.params["reason"], crate::errors::GAME_FOLDER_INVALID_PATH);
    assert_eq!(
        expected(game_folder_to_open(&config, r"D:\Unlisted").unwrap_err()).code,
        "gameFolder.notFound"
    );
    let opened = game_folder_to_open(&config, &root.to_string_lossy()).unwrap();
    assert!(opened.is_dir());
}

#[test]
fn l6_recycle_failures_carry_reason_codes_not_text() {
    use std::sync::{Arc, Mutex};
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let id = state.snapshot().unwrap().instances[0].id.clone();
    // A shell failure keeps its numeric code as a parameter.
    let calls = Arc::new(Mutex::new(0));
    let counted = calls.clone();
    set_recycle_hook(Some(Box::new(move |_: &Path, _: Option<isize>| {
        *counted.lock().unwrap() += 1;
        Err(format!(
            "{}{RECYCLE_SHELL_ERROR}:0x7C",
            crate::errors::INSTANCE_RECYCLE_FAILED_PREFIX
        ))
    })));
    let error = crate::errors::expected(
        delete_instance_inner(&state, &id, true, false).unwrap_err(),
    );
    set_recycle_hook(None);
    assert_eq!(*calls.lock().unwrap(), 1);
    assert_eq!(error.code, "instance.recycleFailed");
    assert_eq!(error.params["reason"], RECYCLE_SHELL_ERROR);
    assert_eq!(error.params["code"], "0x7C");
    assert!(root.join("versions/1.21.1").is_dir());
    // A refusal reason is a code, never a sentence in one language.
    set_drive_type_hook(Some(DRIVE_REMOVABLE));
    let refused = crate::errors::expected(
        delete_instance_inner(&state, &id, true, false).unwrap_err(),
    );
    set_drive_type_hook(None);
    let reason = refused.params["reason"].as_str().unwrap().to_owned();
    assert!(reason.chars().all(|c| c.is_ascii_alphanumeric()), "{reason}");
}

/// Sends one real, tiny temporary folder to this machine's Recycle Bin
/// through the shell. Run it by hand: it leaves the probe folder in the
/// Recycle Bin. `VOXELIGHT_RECYCLE_PROBE_DIR` picks the (fixed-drive)
/// folder it is created in when the system temp folder is not writable.
#[test]
#[ignore = "moves a real temporary folder to the Recycle Bin"]
#[cfg(all(windows, not(target_pointer_width = "32")))]
fn h1_recycle_probe_moves_a_real_folder_to_the_recycle_bin() {
    let parent = std::env::var_os("VOXELIGHT_RECYCLE_PROBE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let probe = parent.join(format!("voxelight-recycle-probe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(probe.join("saves")).unwrap();
    std::fs::write(probe.join("probe.txt"), b"voxelight recycle probe").unwrap();
    // Hand the shell the canonical, verbatim spelling on purpose: the
    // path conversion must strip it for the call to succeed.
    let verbatim = probe.canonicalize().unwrap();
    assert!(verbatim.to_string_lossy().starts_with(r"\\?\"), "{}", verbatim.display());
    recycle_path(&verbatim, None).unwrap();
    assert!(!probe.exists(), "the probe folder left its location");
    eprintln!("recycled {}", probe.display());
}

#[test]
fn n10_legacy_managed_instances_count_as_folder_dependants_and_running_games() {
    let (_holder, root, state) = version_fixture();
    crate::instance_scan::sync_version_instances(&state).unwrap();
    let base = state.snapshot().unwrap().instances[0].clone();
    let managed_dir = root.join("instances/legacy");
    state
        .update(|data| {
            data.instances.push(Instance {
                id: "legacy".into(),
                name: "Legacy Pack".into(),
                version_id: "1.21.1".into(),
                game_directory: managed_dir.to_string_lossy().into_owned(),
                kind: "managed".into(),
                loader: "vanilla".into(),
                ..Default::default()
            });
            Ok(())
        })
        .unwrap();
    assert_eq!(
        list_instance_dependants_inner(&state, &base.id).unwrap(),
        ["Legacy Pack"]
    );
    let error = crate::errors::expected(
        delete_instance_inner(&state, &base.id, true, true).unwrap_err(),
    );
    assert_eq!(error.code, "instance.deleteDependants");
    assert_eq!(error.params["instances"], "Legacy Pack");
    assert!(root.join("versions/1.21.1").is_dir());

    state
        .games
        .fixture_running_directory(&managed_dir, Some("legacy"));
    let running = crate::errors::expected(
        delete_instance_inner(&state, &base.id, true, true).unwrap_err(),
    );
    assert_eq!(running.code, "instance.running");
}

#[test]
fn world_copy_sweep_keeps_real_worlds_and_recent_or_malformed_legacy_names() {
    let (_holder, root, state) = version_fixture();
    let version = root.join("versions/1.21.1");
    let saves = version.join("saves");
    let world = ".voxelight-world-survival";
    std::fs::create_dir_all(root.join("saves").join(world)).unwrap();
    std::fs::write(root.join("saves").join(world).join("level.dat"), b"world").unwrap();
    copy_shared_worlds(&root, &version).unwrap();
    let legacy = || saves.join(format!(".voxelight-world-{}", uuid::Uuid::new_v4()));
    let playable = legacy();
    let recent = legacy();
    let malformed = saves.join(format!(".voxelight-world-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&playable).unwrap();
    std::fs::write(playable.join("level.dat"), b"playable").unwrap();
    std::fs::create_dir_all(&recent).unwrap();
    std::fs::create_dir_all(&malformed).unwrap();
    for path in [&saves.join(world), &playable, &malformed] {
        crate::staging::make_directory_old(path);
    }
    cleanup_stale_world_copies(&state);
    assert_eq!(std::fs::read(saves.join(world).join("level.dat")).unwrap(), b"world");
    assert_eq!(std::fs::read(playable.join("level.dat")).unwrap(), b"playable");
    assert!(recent.is_dir() && malformed.is_dir());
}

#[test]
fn low_world_copy_leftovers_are_cleaned_only_inside_their_version_folder() {
    let (_holder, root, state) = version_fixture();
    let own = root.join("versions/1.21.1/saves").join(format!(".voxelight-world-{}", uuid::Uuid::new_v4()));
    let shared = root.join("saves/.voxelight-world-shared");
    let unrelated = root.join("versions/1.21.1/.voxelight-world-kept");
    for path in [&own, &shared, &unrelated] {
        std::fs::create_dir_all(path).unwrap();
    }
    crate::staging::make_directory_old(&own);
    let profile_backup = root.join("versions/1.21.1/1.21.1.json.backup-00000000-0000-4000-8000-000000000000");
    let not_ours = root.join("versions/1.21.1/notes.json.backup-user");
    std::fs::write(&profile_backup, b"old profile copy").unwrap();
    std::fs::write(&not_ours, b"user file").unwrap();
    let _guard = state.operation.try_lock().unwrap();
    cleanup_stale_world_copies(&state);
    cleanup_stale_profile_backups(&state);
    assert!(!own.exists(), "the interrupted own-folder copy is removed");
    assert!(shared.exists(), "the shared root is never touched");
    assert!(unrelated.exists(), "only the saves folder is a world-copy target");
    assert!(!profile_backup.exists(), "a launcher profile backup never stays in versions/");
    assert!(not_ours.exists(), "an unrecognized file is not ours to remove");
    // L2: it may be the only copy of an overwritten profile, so it moved
    // to the data folder instead of being deleted.
    let kept = state
        .data_dir
        .join(PROFILE_BACKUP_FOLDER)
        .join("1.21.1-00000000-0000-4000-8000-000000000000.json");
    assert_eq!(std::fs::read(kept).unwrap(), b"old profile copy");
}

#[test]
fn low_creating_a_folder_from_an_installed_profile_allows_other_running_games() {
    let (_holder, root, state) = version_fixture();
    write_test_version(&root, "1.20.1", true, json!({
        "id": "1.20.1", "mainClass": "net.minecraft.client.main.Main"
    }));
    state
        .games
        .fixture_running_directory(&root, Some("another-instance"));
    let created = create_instance_inner(
        &state,
        "New From Running Root".into(),
        "1.20.1".into(),
    )
    .unwrap();
    assert_eq!(created.version_id, "New From Running Root");
    assert!(root.join("versions/New From Running Root/New From Running Root.json").is_file());
}
