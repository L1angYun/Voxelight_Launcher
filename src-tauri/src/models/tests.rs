
use super::*;

#[test]
fn theme_defaults_to_system_for_new_and_missing_preferences() {
    assert_eq!(Config::default().theme, "system");
    let missing: Config = serde_json::from_value(serde_json::json!({})).unwrap();
    assert_eq!(missing.theme, "system");
}

#[test]
fn theme_deserialization_preserves_explicit_light_and_dark_preferences() {
    for theme in ["light", "dark"] {
        let config: Config =
            serde_json::from_value(serde_json::json!({ "theme": theme })).unwrap();
        assert_eq!(config.theme, theme);
    }
}

#[test]
fn default_skin_is_steve_and_old_configs_remain_compatible() {
    let config = Config::default();
    assert_eq!(config.default_skin, "steve");
    assert_eq!(
        serde_json::to_value(&config).unwrap()["defaultSkin"],
        "steve"
    );

    let mut old_config = serde_json::to_value(&config).unwrap();
    old_config.as_object_mut().unwrap().remove("defaultSkin");
    let decoded: Config = serde_json::from_value(old_config).unwrap();
    assert_eq!(decoded.default_skin, "steve");
}

#[test]
fn patched_lwjgl_is_enabled_and_undisclosed_on_new_and_older_profiles() {
    let older: Persisted = serde_json::from_value(serde_json::json!({"config": {}})).unwrap();
    for profile in [Persisted::default(), older] {
        let saved = serde_json::to_value(profile).unwrap();
        assert_eq!(saved["config"]["usePatchedLwjgl"], true);
        assert_eq!(saved["config"]["patchedLwjglNoticeShown"], false);
    }
}

#[test]
fn u1_the_first_run_tour_is_remembered_and_older_profiles_have_not_seen_it() {
    let mut config = Config::default();
    assert!(!config.tour_completed);
    let mut old_config = serde_json::to_value(&config).unwrap();
    old_config.as_object_mut().unwrap().remove("tourCompleted");
    assert!(!serde_json::from_value::<Config>(old_config).unwrap().tour_completed);
    config.tour_completed = true;
    let saved = serde_json::to_value(&config).unwrap();
    assert_eq!(saved["tourCompleted"], true);
    assert!(serde_json::from_value::<Config>(saved).unwrap().tour_completed);
}

#[test]
fn aurora_only_migrates_completed_legacy_tours() {
    for (config, seen) in [
        (serde_json::json!({}), None),
        (serde_json::json!({ "tourCompleted": false }), None),
        (serde_json::json!({ "tourCompleted": true }), Some("0.7")),
        (serde_json::json!({ "tourCompleted": true, "tourVersion": "0.8" }), Some("0.8")),
    ] {
        let state: Persisted = serde_json::from_value(serde_json::json!({ "config": config })).unwrap();
        assert_eq!(state.config.tour_version.as_deref(), seen);
        let saved = serde_json::to_value(&state).unwrap();
        assert_eq!(saved["config"]["tourVersion"].as_str(), seen);
    }
}

#[test]
fn visual_preferences_have_consistent_defaults() {
    let config = Config::default();
    assert_eq!(config.theme, "system");
    assert_eq!(config.effects, "full");
    assert_eq!(config.accent_source, "system");
    assert_eq!(config.accent_color, DEFAULT_ACCENT_COLOR);
    assert_eq!(config.accent_color, "#0078d4");
    assert_eq!(config.language, "system");
    assert_eq!(config.proxy_mode, "system");
    assert_eq!(config.game_proxy_mode, "system");
    assert!(!config.sound_enabled);
    assert!(config.notifications_enabled);
}

#[test]
fn old_brand_accent_migrates_for_system_source_on_load() {
    let persisted: Persisted = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1,
        "config": {
            "accentSource": "system",
            "accentColor": "#b4f17a"
        }
    }))
    .unwrap();
    assert_eq!(persisted.config.accent_source, "system");
    assert_eq!(persisted.config.accent_color, DEFAULT_ACCENT_COLOR);

    // Older files had no source at all; the default source is system, so
    // the old brand green is still only a picker starting value.
    let legacy: Persisted = serde_json::from_value(serde_json::json!({
        "config": { "accentColor": "#B4F17A" }
    }))
    .unwrap();
    assert_eq!(legacy.config.accent_source, "system");
    assert_eq!(legacy.config.accent_color, DEFAULT_ACCENT_COLOR);
}

#[test]
fn the_retired_voxelight_source_follows_the_system_accent() {        let persisted: Persisted = serde_json::from_value(serde_json::json!({
        "config": {
            "accentSource": "voxelight",
            "accentColor": "#b4f17a"
        }
    }))
    .unwrap();
    assert_eq!(persisted.config.accent_source, "system");
    assert_eq!(persisted.config.accent_color, DEFAULT_ACCENT_COLOR);
}

#[test]
fn a_users_saved_custom_green_is_preserved() {
    let persisted: Persisted = serde_json::from_value(serde_json::json!({
        "config": {
            "accentSource": "custom",
            "accentColor": "#b4f17a"
        }
    }))
    .unwrap();
    assert_eq!(persisted.config.accent_source, "custom");
    assert_eq!(persisted.config.accent_color, "#b4f17a");

    let mut config = Config {
        accent_source: "custom".into(),
        accent_color: "#b4f17a".into(),
        ..Default::default()
    };
    config.migrate_legacy_accent();
    assert_eq!(config.accent_color, "#b4f17a");
}

#[test]
fn a_non_brand_system_picker_start_is_not_rewritten() {
    let persisted: Persisted = serde_json::from_value(serde_json::json!({
        "config": {
            "accentSource": "system",
            "accentColor": "#123456"
        }
    }))
    .unwrap();
    assert_eq!(persisted.config.accent_color, "#123456");
}

#[test]
fn ambient_and_background_preferences_default_and_round_trip_via_camelcase() {
    let config = Config::default();
    assert!(config.ambient_light_enabled);
    assert_eq!(config.ambient_light_intensity, 60);
    assert_eq!(config.background_blur, 8);
    assert_eq!(config.background_dim, 35);
    assert!(!config.background_drift);
    assert!(config.background_world);

    let empty: Config = serde_json::from_value(serde_json::json!({})).unwrap();
    assert!(empty.ambient_light_enabled);
    assert_eq!(empty.ambient_light_intensity, 60);
    assert_eq!(empty.background_blur, 8);
    assert_eq!(empty.background_dim, 35);
    assert!(!empty.background_drift);
    assert!(empty.background_world);

    let mut old_json = serde_json::to_value(&config).unwrap();
    let obj = old_json.as_object_mut().unwrap();
    for key in [
        "ambientLightEnabled",
        "ambientLightIntensity",
        "backgroundBlur",
        "backgroundDim",
        "backgroundDrift",
        "backgroundWorld",
    ] {
        obj.remove(key);
    }
    let legacy: Config = serde_json::from_value(old_json).unwrap();
    assert!(legacy.ambient_light_enabled);
    assert_eq!(legacy.ambient_light_intensity, 60);
    assert_eq!(legacy.background_blur, 8);
    assert_eq!(legacy.background_dim, 35);
    assert!(!legacy.background_drift);
    assert!(legacy.background_world);

    let custom: Config = serde_json::from_value(serde_json::json!({
        "ambientLightEnabled": false,
        "ambientLightIntensity": 85,
        "backgroundBlur": 16,
        "backgroundDim": 50,
        "backgroundDrift": true,
        "backgroundWorld": false,
    }))
    .unwrap();
    assert!(!custom.ambient_light_enabled);
    assert_eq!(custom.ambient_light_intensity, 85);
    assert_eq!(custom.background_blur, 16);
    assert_eq!(custom.background_dim, 50);
    assert!(custom.background_drift);
    assert!(!custom.background_world);

    let serialized = serde_json::to_value(&custom).unwrap();
    assert_eq!(serialized["ambientLightEnabled"], false);
    assert_eq!(serialized["ambientLightIntensity"], 85);
    assert_eq!(serialized["backgroundBlur"], 16);
    assert_eq!(serialized["backgroundDim"], 50);
    assert_eq!(serialized["backgroundDrift"], true);
    assert_eq!(serialized["backgroundWorld"], false);
}

#[test]
fn a_legacy_single_game_directory_becomes_the_active_folder() {
    let persisted: Persisted = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1,
        "config": { "gameDirectory": "D:/Legacy/.minecraft", "maxMemoryMb": 2048 }
    }))
    .unwrap();
    assert_eq!(persisted.config.game_directory, "D:/Legacy/.minecraft");
    assert_eq!(persisted.config.game_folders.len(), 1);
    assert_eq!(persisted.config.game_folders[0].path, "D:/Legacy/.minecraft");
    assert!(persisted.config.game_folders[0].active);
    assert_eq!(persisted.config.max_memory_mb, 2048, "nothing else is lost");
}

#[test]
fn an_instance_written_before_the_play_ledger_decodes_with_an_empty_map() {
    let mut old = serde_json::to_value(Instance::default()).unwrap();
    old.as_object_mut().unwrap().remove("playDays");
    let decoded: Instance = serde_json::from_value(old).unwrap();
    assert!(decoded.play_days.is_empty());

    let saved = serde_json::to_value(&decoded).unwrap();
    assert_eq!(saved["playDays"], serde_json::json!({}));

    let with_history: Instance = serde_json::from_value(serde_json::json!({
        "playDays": { "2026-06-15": 3600, "2026-06-16": 1800 }
    }))
    .unwrap();
    assert_eq!(with_history.play_days.get("2026-06-15"), Some(&3600));
    assert_eq!(with_history.play_days.get("2026-06-16"), Some(&1800));
}

#[test]
fn several_game_folders_keep_exactly_one_active_mirroring_game_directory() {
    let mut config = Config {
        game_directory: "C:/A".into(),
        game_folders: vec![
            GameFolder { path: "C:/A".into(), label: "Vanilla".into(), active: false, ..Default::default() },
            GameFolder { path: "D:/B".into(), label: "PCL".into(), active: true, ..Default::default() },
            GameFolder { path: "D:/B".into(), label: "duplicate".into(), active: false, ..Default::default() },
        ],
        ..Default::default()
    };
    assert!(config.normalize_game_folders());
    assert_eq!(config.game_directory, "C:/A");
    assert_eq!(config.game_folders.len(), 2);
    assert!(config.game_folders[0].active);
    assert!(!config.game_folders[1].active);
    assert_eq!(config.game_folder_roots(), vec!["C:/A", "D:/B"]);
    config.game_directory = "D:/B".into();
    assert!(config.normalize_game_folders());
    assert!(config.game_folders[1].active);
    assert_eq!(config.game_folder_label("D:/B"), "PCL");
    // An unknown path joins the list instead of replacing it.
    config.game_directory = "E:/HMCL".into();
    assert!(config.normalize_game_folders());
    assert_eq!(config.game_folders.len(), 3);
    assert_eq!(config.game_folders[2].path, "E:/HMCL");
    assert!(config.game_folders[2].active);
}

#[cfg(windows)]
#[test]
fn old_verbatim_profile_paths_are_cleaned_when_deserialized() {
    let persisted: Persisted = serde_json::from_value(serde_json::json!({
        "config": {
            "gameDirectory": r"\\?\C:\Games",
            "gameFolders": [{ "path": r"\\?\C:\Games", "label": "", "active": true }],
            "javaPath": r"\\?\C:\Program Files\Java\bin\javaw.exe",
            "customBackground": r"\\?\C:\Users\Test\background.png"
        },
        "instances": [{
            "id": "old", "name": "Old", "versionId": "1.21.1",
            "gameDirectory": r"\\?\C:\Games\versions\old",
            "gameFolder": r"\\?\C:\Games",
            "javaPath": r"\\?\C:\Program Files\Java\bin\javaw.exe",
            "iconPath": r"\\?\C:\Games\versions\old\icon.png"
        }]
    }))
    .unwrap();
    assert_eq!(persisted.config.game_directory, r"C:\Games");
    assert_eq!(persisted.config.game_folders[0].path, r"C:\Games");
    assert_eq!(persisted.config.java_path, r"C:\Program Files\Java\bin\javaw.exe");
    assert_eq!(
        persisted.config.custom_background.as_deref(),
        Some(r"C:\Users\Test\background.png")
    );
    let instance = &persisted.instances[0];
    assert_eq!(instance.game_directory, r"C:\Games\versions\old");
    assert_eq!(instance.game_folder, r"C:\Games");
    assert_eq!(instance.java_path.as_deref(), Some(r"C:\Program Files\Java\bin\javaw.exe"));
    assert_eq!(instance.icon_path.as_deref(), Some(r"C:\Games\versions\old\icon.png"));

    let kept = r"\\?\C:\Games\versions\Pack.";
    let decoded: Persisted = serde_json::from_value(serde_json::json!({
        "config": { "javaPath": kept },
        "instances": [{ "javaPath": kept }]
    }))
    .unwrap();
    assert_eq!(decoded.config.java_path, kept);
    assert_eq!(decoded.instances[0].java_path.as_deref(), Some(kept));
}

#[cfg(windows)]
#[test]
fn verbatim_and_plain_spellings_describe_the_same_path() {
    let plain = r"C:\Program Files\Java\bin\javaw.exe";
    let verbatim = r"\\?\C:\Program Files\Java\bin\javaw.exe";
    assert!(same_game_folder_path(verbatim, plain));
    assert!(same_game_folder_path(plain, verbatim));
    assert!(!same_game_folder_path(r"\\?\C:\Java\bin\javaw.exe", r"C:\Java\bin\java.exe"));
}

#[cfg(windows)]
#[test]
fn missing_leaf_uses_the_canonical_existing_parent() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(uuid::Uuid::new_v4().to_string());
    let existing = base.join("Existing");
    std::fs::create_dir_all(&existing).unwrap();
    let left = existing.join("New").to_string_lossy().into_owned();
    let other_parent_case = base.join("eXiStInG").join("New").to_string_lossy().into_owned();
    let other_leaf = existing.join("Other").to_string_lossy().into_owned();
    let other_leaf_case = existing.join("new").to_string_lossy().into_owned();
    assert!(
        same_game_folder_path(&left, &other_parent_case),
        "an existing parent's case difference must not create a second folder"
    );
    assert!(same_game_folder_path(&other_parent_case, &left));
    assert!(!same_game_folder_path(&left, &other_leaf));
    assert!(!same_game_folder_path(&left, &other_leaf_case));
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn case_different_missing_folders_are_distinct() {
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target/core-tests")
        .join(uuid::Uuid::new_v4().to_string());
    let left = base.join("FutureGame");
    let right = base.join("futuregame");
    let left = left.to_string_lossy().into_owned();
    let right = right.to_string_lossy().into_owned();
    assert!(!same_game_folder_path(&left, &right), "a case-only spelling does not prove one folder");
    assert!(!same_game_folder_path(&right, &left));
    assert!(same_game_folder_path(&left, &left));
    assert!(same_game_folder_path(&left, &left.replace('\\', "/")));
}
