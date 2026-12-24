
use super::*;

#[test]
fn u1675_system_memory_reports_plausible_values() {
    #[cfg(windows)]
    {
        let memory = system_memory().expect("system memory is available on this Windows host");
        assert!(memory.total_mb > 0 && memory.available_mb <= memory.total_mb);
    }
    #[cfg(not(windows))]
    assert!(system_memory().is_none());
}

const LARGE: MemorySnapshot = MemorySnapshot {
    total_mb: 32_768,
    available_mb: 20_000,
};

#[test]
fn u1054_auto_heap_respects_low_memory_ceiling() {
    let plan = auto_heap_mb(
        Some(MemorySnapshot { total_mb: 4096, available_mb: 1800 }),
        None, 0, true, 4096,
    );
    // A 4 GB PC keeps 2 GB for Windows, so the game gets the other 2 GB.
    assert_eq!(plan, MemoryPlan { max_mb: 2048, reason: HeapReason::LowAvailable });
    let plan = auto_heap_mb(
        Some(MemorySnapshot { total_mb: 3000, available_mb: 1000 }),
        Some("fabric"), 400, true, 4096,
    );
    assert_eq!(plan, MemoryPlan { max_mb: 768, reason: HeapReason::LowAvailable });
}

#[test]
fn u1054_mod_count_boundaries_follow_the_adjudicated_tiers() {
    // Every game gets at least 4 GB where the PC has it (owner, 2026-12-18).
    assert_eq!(auto_heap_mb(Some(LARGE), Some("vanilla"), 400, true, 4096).max_mb, 4096);
    assert_eq!(auto_heap_mb(Some(LARGE), None, 0, true, 4096).max_mb, 4096);
    for (mods, mb) in [
        (0, 4096), (1, 4096), (30, 4096), (31, 4096), (80, 4096),
        (81, 5120), (120, 5120), (150, 5120), (151, 6144), (250, 6144),
        (251, 8192), (400, 8192),
    ] {
        assert_eq!(auto_heap_mb(Some(LARGE), Some("forge"), mods, true, 4096).max_mb, mb, "{mods}");
    }
}

#[test]
fn u1054_auto_heap_applies_physical_available_and_bitness_caps() {
    let physical_limit = MemorySnapshot { total_mb: 8192, available_mb: 8100 };
    assert_eq!(auto_heap_mb(Some(physical_limit), Some("fabric"), 400, true, 4096).max_mb, 6144);
    let available_limit = MemorySnapshot { total_mb: 32768, available_mb: 5001 };
    // Little free memory holds a big pack back, but never below 4 GB:
    // -Xmx is only a limit, and Windows pages other programs out first.
    assert_eq!(auto_heap_mb(Some(available_limit), Some("fabric"), 400, true, 4096),
        MemoryPlan { max_mb: 4096, reason: HeapReason::LowAvailable });
    let roomy = MemorySnapshot { total_mb: 32768, available_mb: 7000 };
    assert_eq!(auto_heap_mb(Some(roomy), Some("fabric"), 400, true, 4096).max_mb, 5888);
    let limited = auto_heap_mb(Some(LARGE), Some("fabric"), 400, false, 4096);
    assert_eq!(limited, MemoryPlan { max_mb: 1024, reason: HeapReason::BitnessCap });
}

#[test]
fn u1054_auto_heap_without_snapshot_uses_configured_fallback() {
    let plan = auto_heap_mb(None, Some("fabric"), 400, true, 5376);
    assert_eq!(plan, MemoryPlan { max_mb: 5376, reason: HeapReason::ManualFallback });
    assert_eq!(auto_heap_mb(None, None, 0, false, 5376).max_mb, 1024);
}

#[test]
fn u1054_existing_manual_setting_beats_default_auto_for_instances() {
    let mut global = Config::default();
    assert_eq!(effective_mode(&global, None), "auto");
    let legacy = Instance { max_memory_mb: Some(6144), ..Default::default() };
    assert_eq!(effective_mode(&global, Some(&legacy)), "manual");
    assert_eq!(manual_max(&global, Some(&legacy)), 6144);
    global.memory_mode = "manual".into();
    let automatic = Instance { memory_mode: Some("auto".into()), ..legacy };
    assert_eq!(effective_mode(&global, Some(&automatic)), "auto");
}


#[test]
fn u1054_missing_persisted_mode_preserves_manual_value() {
    let saved: Config = serde_json::from_value(serde_json::json!({ "maxMemoryMb": 6144 })).unwrap();
    assert_eq!(effective_mode(&saved, None), "manual");
    assert_eq!(manual_max(&saved, None), 6144);
}
#[test]
fn u0880_initial_heap_arguments_clamp_only_when_set() {
    let (args, clamped) = memory_arguments(4096, Some(1024));
    assert_eq!(args, ["-Xmx4096M", "-Xms1024M"]);
    assert!(!clamped);
    let (args, clamped) = memory_arguments(4096, Some(8192));
    assert_eq!(args, ["-Xmx4096M", "-Xms4096M"]);
    assert!(clamped);
    let (args, clamped) = memory_arguments(4096, None);
    assert_eq!(args, ["-Xmx4096M"]);
    assert!(!clamped);
    assert!(validate_min("manual", Some(8192), 4096).is_err());
    assert!(validate_min("auto", Some(8192), 4096).is_ok());
    assert!(validate_min("auto", Some(255), 4096).is_err());
}

#[test]
fn c5_launch_heap_keeps_manual_values_and_falls_back_when_mods_are_unreadable() {
    let never = || -> Option<MemorySnapshot> { panic!("manual mode must not read system memory") };
    let legacy = Instance { max_memory_mb: Some(16_384), ..Default::default() };
    let heap = launch_heap(&Config::default(), Some(&legacy), Some("forge"), Ok(200), never, true);
    assert_eq!(heap.max_mb, 16_384);
    assert!(heap.logs.is_empty());

    let auto = Config { max_memory_mb: 5376, ..Default::default() };
    let unread = || -> Option<MemorySnapshot> { panic!("an unreadable mods folder must not use system memory") };
    let heap = launch_heap(&auto, None, Some("forge"), Err("模组目录是链接".into()), unread, true);
    assert_eq!(heap.max_mb, 5376);
    assert_eq!(heap.logs[0], ("warn", "模组目录是链接".to_owned()));
    assert!(heap.logs[1].1.contains("使用设置的备用值") && heap.logs[1].1.contains("启用模组 未知 个"));

    let heap = launch_heap(&auto, None, Some("forge"), Ok(200), || Some(LARGE), true);
    assert_eq!(heap.max_mb, 6144);
    assert_eq!(heap.logs.len(), 1);
}

#[test]
fn c5_overview_matches_launch_inputs_and_hides_on_unreadable_mods() {
    assert_eq!(overview_loader("vanilla", Some("fabric".into())).as_deref(), Some("fabric"));
    assert_eq!(overview_loader("forge", Some("fabric".into())).as_deref(), Some("forge"));
    assert_eq!(overview_loader("vanilla", None), None);
    let instance = Instance { memory_mode: Some("auto".into()), ..Default::default() };
    let config = Config::default();
    let overview = memory_overview(&config, Some(&instance), Some("forge"), Ok(200), Some(LARGE));
    assert_eq!((overview.total_mb, overview.mod_count, overview.recommended_mb), (Some(32_768), Some(200), Some(6144)));
    assert!(overview.automatic_inputs_readable);
    assert_eq!(overview.fallback_mb, None);
    let hidden = memory_overview(&config, Some(&instance), Some("forge"), Err("链接".into()), Some(LARGE));
    assert_eq!((hidden.total_mb, hidden.available_mb), (None, None));
    assert_eq!((hidden.mod_count, hidden.recommended_mb), (None, None));
    assert!(!hidden.automatic_inputs_readable);
    assert_eq!(hidden.fallback_mb, Some(manual_max(&config, Some(&instance))));
}

#[test]
fn c5_automatic_overview_names_the_fallback_when_an_input_is_unreadable() {
    let instance = Instance { memory_mode: Some("auto".into()), ..Default::default() };
    let config = Config { max_memory_mb: 5376, ..Default::default() };
    let fallback = manual_max(&config, Some(&instance));
    let no_memory = memory_overview(&config, Some(&instance), Some("forge"), Ok(200), None);
    assert_eq!(no_memory.mod_count, Some(200));
    assert_eq!(no_memory.recommended_mb, None);
    assert_eq!(no_memory.fallback_mb, Some(fallback));
    assert!(!no_memory.automatic_inputs_readable);

    let unreadable_mods = memory_overview(
        &config, Some(&instance), Some("forge"), Err("链接".into()), Some(LARGE),
    );
    assert_eq!(unreadable_mods.mod_count, None);
    assert_eq!(unreadable_mods.recommended_mb, None);
    assert_eq!(unreadable_mods.fallback_mb, Some(fallback));
    assert!(!unreadable_mods.automatic_inputs_readable);
}

#[test]
fn c5_heap_log_names_every_input_and_warns_when_memory_is_low() {
    let (level, text) = heap_log(
        MemoryPlan { max_mb: 6144, reason: HeapReason::Recommended },
        Some(LARGE), Some(200), true,
    );
    assert_eq!(level, "info");
    for part in ["6144 MiB", "总内存 32768 MiB", "可用 20000 MiB", "启用模组 200 个", "64 位 Java"] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let low = MemorySnapshot { total_mb: 16_384, available_mb: 500 };
    let plan = auto_heap_mb(Some(low), Some("forge"), 10, true, 4096);
    assert_eq!(plan.max_mb, 4096);
    let (level, text) = heap_log(plan, Some(low), Some(10), true);
    assert_eq!(level, "warn");
    assert!(text.contains("可用 500 MiB"));
    let (level, text) = heap_log(
        MemoryPlan { max_mb: 1024, reason: HeapReason::BitnessCap }, Some(LARGE), Some(0), false,
    );
    assert_eq!(level, "info");
    assert!(text.contains("32 位 Java") && text.contains("启用模组 0 个"));
}

#[test]
fn c5_inherited_initial_memory_does_not_block_unrelated_instance_saves() {
    let global = Config {
        memory_mode: "manual".into(),
        max_memory_mb: 8192,
        min_memory_mb: Some(4096),
        ..Default::default()
    };
    let legacy = Instance { max_memory_mb: Some(2048), ..Default::default() };
    // A rename resubmits the same memory fields; the form maps the legacy row to manual.
    let renamed = Instance { name: "renamed".into(), memory_mode: Some("manual".into()), ..legacy.clone() };
    assert!(validate_instance_memory(&global, &legacy, &renamed).is_ok());
    // Changing the instance's own memory still rejects a new conflict.
    let lowered = Instance { max_memory_mb: Some(1024), ..legacy.clone() };
    assert!(validate_instance_memory(&global, &legacy, &lowered).is_err());
    let own_min = Instance { min_memory_mb: Some(3072), ..legacy.clone() };
    assert!(validate_instance_memory(&global, &legacy, &own_min).is_err());
    let fitting = Instance { min_memory_mb: Some(1024), ..legacy.clone() };
    assert!(validate_instance_memory(&global, &legacy, &fitting).is_ok());
}

#[test]
fn u0880_new_heap_flags_are_rejected_but_saved_and_unrelated_flags_are_allowed() {
    assert!(validate_changed_heap_arguments("-Xmx2G -XX:+UseG1GC", "-Xmx2G -XX:+UseG1GC").is_ok());
    assert!(validate_changed_heap_arguments("-Xmx2G", "-Xmx3G").is_err());
    assert!(validate_changed_heap_arguments("", "'-Xms512M'").is_err());
    assert!(validate_changed_heap_arguments("-Xmx2G", "-Dexample=-Xmx2G").is_ok());
    for spelling in ["-XX:MaxHeapSize=1g", "-XX:InitialHeapSize=512m", "-XX:MinHeapSize=256m"] {
        assert!(is_memory_argument(spelling), "{spelling}");
        assert!(validate_changed_heap_arguments("", spelling).is_err(), "{spelling}");
    }
    assert!(!is_memory_argument("-XX:MaxRAMPercentage=50"));
}

#[test]
fn u0880_equal_initial_and_maximum_is_accepted_without_a_clamp() {
    assert!(validate_min("manual", Some(4096), 4096).is_ok());
    assert_eq!(memory_arguments(4096, Some(4096)), (vec!["-Xmx4096M".to_owned(), "-Xms4096M".to_owned()], false));
    assert!(validate_min("auto", Some(65_536), 70_000).is_ok());
    assert!(validate_min("auto", Some(65_537), 70_000).is_err());
    assert!(validate_min("auto", Some(256), 4096).is_ok());
}

#[test]
fn lumen_is_told_which_game_a_memory_recommendation_is_for() {
    let mut data = crate::models::Persisted::default();
    data.config.memory_mode = "manual".into();
    data.config.max_memory_mb = 4096;
    data.instances.push(Instance {
        id: "aurora-pack".into(),
        name: "Aurora's pack".into(),
        loader: "forge".into(),
        version_id: "Aurora's pack".into(),
        ..Default::default()
    });

    let global = assistant_memory_overview(&data, None).unwrap();
    assert_eq!(global["scope"], "global");
    assert_eq!(global["effectiveMode"], "manual");
    assert_eq!(global["manualMaxMb"], 4096);
    let note = global["note"].as_str().expect("the global answer explains its recommendation");
    assert!(note.contains("unmodded") && note.contains("instanceId"), "{note}");
    assert!(note.contains("fallback") && note.contains("cannot be read"), "{note}");
    assert!(!note.contains(['\r', '\n']) && !note.contains("  "), "{note:?}");

    let instance = assistant_memory_overview(&data, Some("aurora-pack")).unwrap();
    assert_eq!(instance["scope"], "instance");
    assert_eq!(instance["instanceId"], "aurora-pack");
    assert_eq!(instance["instanceName"], "Aurora's pack");
    assert_eq!(instance["manualMaxMb"], 4096);
    assert!(instance.get("note").is_none());
}

#[test]
fn lumen_is_told_when_an_automatic_recommendation_is_only_a_fallback() {
    let root = crate::instances::StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/memory-overview-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let game = root.path().join("game");
    let instance_dir = game.join("instances/inst-1");
    std::fs::create_dir_all(&instance_dir).unwrap();
    let mut data = crate::models::Persisted::default();
    data.config.game_directory = game.to_string_lossy().into_owned();
    data.config.memory_mode = "auto".into();
    data.config.max_memory_mb = 5376;
    data.instances.push(Instance {
        id: "inst-1".into(),
        name: "Broken mods".into(),
        loader: "fabric".into(),
        version_id: "1.21.1".into(),
        game_directory: instance_dir.to_string_lossy().into_owned(),
        memory_mode: Some("auto".into()),
        ..Default::default()
    });
    std::fs::write(instance_dir.join("mods"), b"not a directory").unwrap();

    let unreadable = assistant_memory_overview(&data, Some("inst-1")).unwrap();
    assert_eq!(unreadable["effectiveMode"], "auto");
    assert_eq!(unreadable["automaticInputsReadable"], false);
    assert!(unreadable["modCount"].is_null());
    assert!(unreadable["recommendedMb"].is_null());
    assert_eq!(unreadable["fallbackMb"], 5376);
    assert_eq!(unreadable["manualMaxMb"], 5376);
    assert!(unreadable["totalMb"].is_null());

    std::fs::remove_file(instance_dir.join("mods")).unwrap();
    std::fs::create_dir(instance_dir.join("mods")).unwrap();
    let readable = assistant_memory_overview(&data, Some("inst-1")).unwrap();
    assert_eq!(readable["automaticInputsReadable"], true);
    assert_eq!(readable["modCount"], 0);
    assert!(readable.get("fallbackMb").is_none());
    if readable["totalMb"].is_number() && readable["availableMb"].is_number() {
        assert!(readable["recommendedMb"].is_number());
    }
}
