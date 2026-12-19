use crate::models::{Config, Instance};

pub(crate) fn effective_mode<'a>(config: &'a Config, instance: Option<&'a Instance>) -> &'a str {
    if let Some(instance) = instance {
        if let Some(mode) = instance.memory_mode.as_deref() {
            return mode;
        }
        // Configs made before memory modes stored just this override.
        if instance.max_memory_mb.is_some() {
            return "manual";
        }
    }
    &config.memory_mode
}

pub(crate) fn manual_max(config: &Config, instance: Option<&Instance>) -> u32 {
    instance
        .and_then(|instance| instance.max_memory_mb)
        .unwrap_or(config.max_memory_mb)
        .clamp(512, 65_536)
}

pub(crate) fn validate_mode(mode: &str) -> Result<(), String> {
    if !matches!(mode, "auto" | "manual") {
        return Err("不支持所选内存分配模式".into());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MemorySnapshot {
    pub total_mb: u64,
    pub available_mb: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HeapReason {
    Recommended,
    LowAvailable,
    ManualFallback,
    BitnessCap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MemoryPlan {
    pub max_mb: u32,
    pub reason: HeapReason,
}

#[cfg(windows)]
pub(crate) fn system_memory() -> Option<MemorySnapshot> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // The structure is writable for this call and has its ABI size set above.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    let total_mb = status.ullTotalPhys / (1024 * 1024);
    let available_mb = status.ullAvailPhys / (1024 * 1024);
    (total_mb > 0 && available_mb <= total_mb).then_some(MemorySnapshot { total_mb, available_mb })
}

#[cfg(not(windows))]
pub(crate) fn system_memory() -> Option<MemorySnapshot> {
    None
}

/// The least a game gets when the PC has it: today's versions, modded or not,
/// want about 4 GB.
const MIN_AUTO_HEAP_MB: u32 = 4096;

fn request(loader: Option<&str>, enabled_mods: usize) -> u32 {
    match loader {
        None | Some("" | "vanilla") => MIN_AUTO_HEAP_MB,
        Some(_) => match enabled_mods {
            0..=80 => MIN_AUTO_HEAP_MB,
            81..=150 => 5120,
            151..=250 => 6144,
            // c247b6c: a separate tier for very large packs.
            _ => 8192,
        },
    }
}

pub(crate) const MAX_32BIT_HEAP_MB: u32 = 1024;
/// A 32-bit process on 64-bit Windows can reserve about 1.5 GB in one piece, so a chosen
/// heap up to that still starts. Only the automatic value stays at the safer limit above.
pub(crate) const MAX_32BIT_CHOSEN_HEAP_MB: u32 = 1536;

pub(crate) fn auto_heap_mb(
    snapshot: Option<MemorySnapshot>,
    loader: Option<&str>,
    enabled_mods: usize,
    java_64bit: bool,
    fallback_mb: u32,
) -> MemoryPlan {
    let (mut max_mb, mut reason) = match snapshot {
        Some(memory) => {
            let floor = if memory.total_mb <= 3072 { 768 } else { 1024 };
            // What the PC can give at all, with room left for Windows.
            let physical = (memory.total_mb.saturating_mul(3) / 4)
                .min(memory.total_mb.saturating_sub(2048));
            // Little free memory holds a big pack back, but never below 4 GB:
            // -Xmx is only a limit, and Windows pages other programs out first.
            let minimum = u64::from(MIN_AUTO_HEAP_MB).min(physical).max(floor);
            let free = memory.available_mb.saturating_sub(1024);
            let ceiling = physical.min(free).max(minimum);
            let recommended = u64::from(request(loader, enabled_mods)).clamp(floor, ceiling);
            let reason = if physical < u64::from(MIN_AUTO_HEAP_MB) || free < recommended {
                HeapReason::LowAvailable
            } else {
                HeapReason::Recommended
            };
            ((recommended / 256 * 256) as u32, reason)
        }
        None => (fallback_mb.clamp(512, 65_536), HeapReason::ManualFallback),
    };
    if !java_64bit && max_mb > MAX_32BIT_HEAP_MB {
        max_mb = MAX_32BIT_HEAP_MB;
        if reason != HeapReason::LowAvailable {
            reason = HeapReason::BitnessCap;
        }
    }
    MemoryPlan { max_mb, reason }
}

/// The heap one launch gets, plus the log lines that explain it.
pub(crate) struct LaunchHeap {
    pub max_mb: u32,
    pub logs: Vec<(&'static str, String)>,
}

/// Chooses the launch heap. Manual mode uses the configured value. Automatic
/// mode sizes by mod count and system memory; when the mods folder cannot be
/// read safely it falls back to the configured value. `snapshot` is only
/// consulted when the mod count is known.
pub(crate) fn launch_heap(
    config: &Config,
    instance: Option<&Instance>,
    loader: Option<&str>,
    mods: Result<usize, String>,
    snapshot: impl FnOnce() -> Option<MemorySnapshot>,
    java_64bit: bool,
) -> LaunchHeap {
    let fallback_mb = manual_max(config, instance);
    if effective_mode(config, instance) != "auto" {
        return LaunchHeap { max_mb: fallback_mb, logs: Vec::new() };
    }
    let mut logs = Vec::new();
    let (memory, mods) = match mods {
        Ok(count) => (snapshot(), Some(count)),
        Err(error) => {
            logs.push(("warn", error));
            (None, None)
        }
    };
    let plan = auto_heap_mb(memory, loader, mods.unwrap_or(0), java_64bit, fallback_mb);
    logs.push(heap_log(plan, memory, mods, java_64bit));
    LaunchHeap { max_mb: plan.max_mb, logs }
}

/// One launch-log line with every input of the automatic plan. Unknown inputs
/// are written as such, never as zero.
pub(crate) fn heap_log(
    plan: MemoryPlan,
    memory: Option<MemorySnapshot>,
    mods: Option<usize>,
    java_64bit: bool,
) -> (&'static str, String) {
    let reason = match plan.reason {
        HeapReason::Recommended => "按当前物理内存和启用模组数推荐",
        HeapReason::LowAvailable => "电脑内存或当前空闲内存不足，按能给出的最低档分配",
        HeapReason::ManualFallback => "无法读取自动分配所需数据，使用设置的备用值",
        HeapReason::BitnessCap => "受 32 位 Java 上限约束",
    };
    let (total, available) = memory.map_or_else(
        || ("未知".to_owned(), "未知".to_owned()),
        |value| (format!("{} MiB", value.total_mb), format!("{} MiB", value.available_mb)),
    );
    let mods = mods.map_or_else(|| "未知".to_owned(), |count| count.to_string());
    let bits = if java_64bit { 64 } else { 32 };
    let level = if plan.reason == HeapReason::LowAvailable { "warn" } else { "info" };
    (
        level,
        format!(
            "自动分配游戏内存：{} MiB（{reason}；总内存 {total}，可用 {available}，启用模组 {mods} 个，{bits} 位 Java）",
            plan.max_mb
        ),
    )
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MemoryOverview {
    total_mb: Option<u64>,
    available_mb: Option<u64>,
    recommended_mb: Option<u32>,
    effective_mode: String,
    mod_count: Option<usize>,
    /// False when automatic mode cannot read both the mods folder and system
    /// memory, so `recommended_mb` is not a recommendation and launch uses the
    /// configured fallback instead.
    automatic_inputs_readable: bool,
    /// The configured manual amount automatic mode falls back to when its
    /// inputs cannot be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    fallback_mb: Option<u32>,
}

/// Resolves the loader the way launch does: a known instance loader wins,
/// otherwise the installed version profile decides.
pub(crate) fn overview_loader(recorded: &str, installed: Option<String>) -> Option<String> {
    Some(recorded)
        .filter(|loader| matches!(*loader, "forge" | "neoforge" | "fabric" | "quilt"))
        .map(str::to_owned)
        .or(installed)
}

/// Builds the overview. An instance whose mods folder cannot be read safely
/// gets no snapshot, so the hint is hidden instead of the command failing;
/// launch falls back to the configured value in the same case.
pub(crate) fn memory_overview(
    config: &Config,
    instance: Option<&Instance>,
    loader: Option<&str>,
    mods: Result<usize, String>,
    snapshot: Option<MemorySnapshot>,
) -> MemoryOverview {
    let (memory, mod_count) = match mods {
        Ok(count) => (snapshot, Some(count)),
        Err(_) => (None, None),
    };
    let fallback = manual_max(config, instance);
    let automatic_inputs_readable = mod_count.is_some() && memory.is_some();
    let (recommended_mb, fallback_mb) = if automatic_inputs_readable {
        (
            Some(auto_heap_mb(memory, loader, mod_count.unwrap_or(0), true, fallback).max_mb),
            None,
        )
    } else {
        (None, Some(fallback))
    };
    MemoryOverview {
        total_mb: memory.map(|value| value.total_mb),
        available_mb: memory.map(|value| value.available_mb),
        recommended_mb,
        effective_mode: effective_mode(config, instance).into(),
        mod_count,
        automatic_inputs_readable,
        fallback_mb,
    }
}

pub(crate) fn memory_overview_from_snapshot(
    data: &crate::models::Persisted,
    instance_id: Option<&str>,
) -> Result<MemoryOverview, String> {
    let instance = instance_id.map(|id| {
        data.instances.iter().find(|row| row.id == id).ok_or("实例不存在")
    }).transpose()?;
    let (loader, mods) = if let Some(instance) = instance {
        let installed = crate::processes::configured_game_root(std::path::Path::new(&data.config.game_directory))
            .ok()
            .and_then(|root| crate::resources::version_context(&root, &instance.version_id).ok())
            .and_then(|(_, loader)| loader);
        let mods = crate::resources::resource_directory(data, &instance.version_id,
            Some(&instance.id), crate::resources::ResourceKind::Mod)
            .and_then(|directory| crate::resources::count_enabled_mods(&directory));
        (overview_loader(&instance.loader, installed), mods)
    } else {
        (None, Ok(0))
    };
    Ok(memory_overview(&data.config, instance, loader.as_deref(), mods, system_memory()))
}

/// What Lumen reads. Besides the settings hint's numbers it says which game the
/// recommendation is for and the manual amount, so an answer about a modded
/// instance is not built on the recommendation for an unmodded game.
pub(crate) fn assistant_memory_overview(
    data: &crate::models::Persisted,
    instance_id: Option<&str>,
) -> Result<serde_json::Value, String> {
    let overview = memory_overview_from_snapshot(data, instance_id)?;
    let instance = instance_id.and_then(|id| data.instances.iter().find(|row| row.id == id));
    let mut value = serde_json::to_value(overview).map_err(|error| error.to_string())?;
    let object = value.as_object_mut().ok_or("内存信息格式错误")?;
    object.insert("manualMaxMb".into(), manual_max(&data.config, instance).into());
    object.insert("minMb".into(), effective_min(&data.config, instance).into());
    match instance {
        Some(row) => {
            object.insert("scope".into(), "instance".into());
            object.insert("instanceId".into(), row.id.clone().into());
            object.insert("instanceName".into(), row.name.clone().into());
        }
        None => {
            object.insert("scope".into(), "global".into());
            object.insert("note".into(), "recommendedMb here is for an unmodded game. In automatic mode every \
                instance gets its own amount at launch from its loader and mod count; call again with \
                that instance's instanceId (from list_instances) for its recommendation. manualMaxMb is \
                the launch amount when effectiveMode is manual, and the fallback in automatic mode when \
                the mods folder or system memory cannot be read.".into());
        }
    }
    Ok(value)
}

#[tauri::command]
pub(crate) async fn get_memory_overview(
    state: tauri::State<'_, std::sync::Arc<crate::storage::LauncherState>>,
    instance_id: Option<String>,
) -> Result<MemoryOverview, String> {
    let data = state.snapshot()?;
    tokio::task::spawn_blocking(move || memory_overview_from_snapshot(&data, instance_id.as_deref()))
        .await.map_err(|error| format!("读取内存信息失败：{error}"))?
}

pub(crate) fn effective_min(config: &Config, instance: Option<&Instance>) -> Option<u32> {
    instance.and_then(|row| row.min_memory_mb).or(config.min_memory_mb)
}

pub(crate) fn validate_min(mode: &str, min_mb: Option<u32>, max_mb: u32) -> Result<(), String> {
    if let Some(min) = min_mb {
        if !(256..=65_536).contains(&min) {
            return Err("最小内存需要在 256–65536 MB 之间".into());
        }
        if mode == "manual" && min > max_mb {
            return Err("最小内存不能大于最大内存".into());
        }
    }
    Ok(())
}

/// Validates the memory part of an instance save. Only a change to the
/// instance's own effective memory settings may be rejected: a conflict that
/// comes from an inherited global value is left to the launch-time clamp, so
/// unrelated edits such as a rename or notes still save.
pub(crate) fn validate_instance_memory(
    config: &Config,
    current: &Instance,
    candidate: &Instance,
) -> Result<(), String> {
    let own = |row: &Instance| {
        (effective_mode(config, Some(row)).to_owned(), row.max_memory_mb, row.min_memory_mb)
    };
    if own(current) == own(candidate) {
        return Ok(());
    }
    validate_min(
        effective_mode(config, Some(candidate)),
        effective_min(config, Some(candidate)),
        manual_max(config, Some(candidate)),
    )
}

pub(crate) fn memory_arguments(max_mb: u32, min_mb: Option<u32>) -> (Vec<String>, bool) {
    let mut args = vec![format!("-Xmx{max_mb}M")];
    if let Some(min_mb) = min_mb {
        args.push(format!("-Xms{}M", min_mb.clamp(256, max_mb)));
    }
    (args, min_mb.is_some_and(|min| min > max_mb))
}

pub(crate) fn is_memory_argument(arg: &str) -> bool {
    // HotSpot takes the last value, so the -XX spellings would override the
    // launcher's own -Xmx/-Xms and bypass the automatic and 32-bit caps.
    ["-Xms", "-Xmx", "-XX:MaxHeapSize=", "-XX:InitialHeapSize=", "-XX:MinHeapSize="]
        .iter()
        .any(|prefix| arg.starts_with(prefix))
}

pub(crate) fn validate_changed_heap_arguments(previous: &str, candidate: &str) -> Result<(), String> {
    if previous == candidate {
        return Ok(());
    }
    let args = crate::minecraft::custom_jvm_arguments(candidate)?;
    if args.iter().any(|arg| is_memory_argument(arg)) {
        return Err("请使用最小和最大内存设置，不要在自定义 JVM 参数里使用 -Xms 或 -Xmx".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
}
