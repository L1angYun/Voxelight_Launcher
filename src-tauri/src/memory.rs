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
mod tests;
