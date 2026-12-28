//! Finding Java, choosing one that fits the version, and the runtimes the launcher installs.

use crate::{
    launcher_log::{log_optional, progress_optional},
    manifests::{check_publisher_digest, record_active_data_dir},
    merged_profile::required_java_major, metadata_fetch::fetch_bytes_candidates_prefer_resolved,
    models::{Config, JavaRuntime, Persisted},
    sources::{identity_url, parse_json, trusted_url, valid_sha1},
    state::LauncherState,
    storage::{process_path_text, safe_join, to_process_path, validate_id},
    verified_downloads::{Download, download_from, ensure_download_with_source_and_control_resolved_state, ensure_json_download_with_source_and_control_resolved, file_valid},
    version_profiles::resolve_metadata,
};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde_json::Value;
use std::{
    collections::HashSet, fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, atomic::{AtomicU64, AtomicUsize, Ordering}},
    time::Duration,
};
use tauri::AppHandle;

pub(crate) fn java_major(version: &str) -> Option<u32> {
    let mut parts = version.split(['.', '-', '_', '+']);
    let first = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

pub(crate) fn parse_java_version_output(text: &str) -> Option<(String, u32, bool)> {
    let regex = regex::Regex::new(r#"(?:java|openjdk) version "([^"]+)""#).ok()?;
    let version = regex.captures(text)?.get(1)?.as_str().to_owned();
    let major = java_major(&version)?;
    // Require a VM descriptor, rather than matching 64-Bit in an unrelated stderr line.
    let is_64bit = text.lines().any(|line| {
        line.contains("64-Bit") && (line.contains(" VM") || line.contains("J9"))
    });
    Some((version, major, is_64bit))
}

#[cfg(windows)]
pub(crate) const JAVA_EXECUTABLE: &str = "java.exe";
#[cfg(not(windows))]
pub(crate) const JAVA_EXECUTABLE: &str = "java";

pub(crate) fn java_executable_name(name: &std::ffi::OsStr) -> bool {
    #[cfg(windows)]
    { name.eq_ignore_ascii_case(JAVA_EXECUTABLE) || name.eq_ignore_ascii_case("javaw.exe") }
    #[cfg(not(windows))]
    { name == JAVA_EXECUTABLE }
}

pub(crate) fn java_probe_command(path: &Path) -> Option<tokio::process::Command> {
    if !java_executable_name(path.file_name()?) {
        return None;
    }
    let mut command = tokio::process::Command::new(path);
    crate::processes::restrict_java_environment(&mut command);
    command
        .arg("-version")
        .kill_on_drop(true)
        .stdin(Stdio::null());
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    Some(command)
}

pub(crate) async fn inspect_java(path: PathBuf) -> Option<JavaRuntime> {
    let path = to_process_path(&path).ok()?;
    let mut command = java_probe_command(&path)?;
    let output = tokio::time::timeout(Duration::from_secs(7), command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    let (version, major, is_64bit) = parse_java_version_output(&text)?;
    Some(JavaRuntime {
        path: path.to_string_lossy().into_owned(),
        version,
        major,
        is_64bit,
    })
}

pub(crate) fn find_java(directory: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    if depth == 0 || output.len() > 80 {
        return;
    }
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten().take(100) {
            let path = entry.path();
            if entry.file_name() == JAVA_EXECUTABLE {
                output.push(path);
            } else if entry
                .file_type()
                .is_ok_and(|t| t.is_dir() && !t.is_symlink())
            {
                find_java(&path, depth - 1, output);
            }
        }
    }
}

pub(crate) fn java_candidates(config: &Config, data_dir: &Path) -> Vec<PathBuf> {
    java_candidates_with_path(config, data_dir, std::env::var_os("PATH"))
}

pub(crate) fn java_candidates_with_path(config: &Config, data_dir: &Path, paths: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if !config.java_path.trim().is_empty() {
        candidates.push(PathBuf::from(&config.java_path));
    }
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        candidates.push(PathBuf::from(home).join("bin").join(JAVA_EXECUTABLE));
    }
    if let Some(paths) = paths {
        for directory in std::env::split_paths(&paths) {
            candidates.push(directory.join(JAVA_EXECUTABLE));
        }
    }
    let mut unique = HashSet::new();
    let mut keep = |p: &PathBuf| p.is_file() && crate::storage::checked_absolute(p).is_ok()
        && unique.insert(p.canonicalize().unwrap_or_else(|_| p.clone()));
    candidates.retain(&mut keep);
    let mut discovered = Vec::new();
    for key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(key) {
            for directory in [
                "Java",
                "Eclipse Adoptium",
                "Microsoft",
                "Zulu",
                "BellSoft",
                "Programs/Eclipse Adoptium",
            ] {
                find_java(&PathBuf::from(&base).join(directory), 4, &mut discovered);
            }
        }
    }
    // Choosing a game-data directory never authorizes arbitrary executables in it.
    let mut managed = Vec::new();
    find_java(&data_dir.join("runtimes"), 5, &mut managed);
    candidates.extend(discovered.into_iter().chain(managed).filter(keep));
    candidates
}

pub async fn detect_java(config: &Config, data_dir: &Path) -> Vec<JavaRuntime> {
    record_active_data_dir(data_dir);
    let mut runtimes: Vec<_> = stream::iter(java_candidates(config, data_dir).into_iter().map(inspect_java))
        .buffer_unordered(4)
        .filter_map(|runtime| async { runtime })
        .collect()
        .await;
    runtimes.sort_by(|a, b| b.major.cmp(&a.major).then(a.path.cmp(&b.path)));
    runtimes
}

#[derive(Debug)]
pub(crate) enum JavaUse {
    Game,
    Server(u32),
    Installer,
}

#[derive(Debug)]
pub(crate) struct JavaConstraint {
    pub(crate) usage: JavaUse,
    pub(crate) required: u32,
    pub(crate) min: u32,
    pub(crate) hard_max: Option<u32>,
    pub(crate) preferred_max: Option<u32>,
    pub(crate) reason: &'static str,
}

impl JavaConstraint {
    fn check_architecture(&self, java: &JavaRuntime) -> Result<(), JavaMismatch> {
        match self.usage {
            // The game only prepares 64-bit native libraries.
            JavaUse::Game if !java.is_64bit => Err(JavaMismatch(format!(
                "{}，当前选择的是 32 位 Java。请清空 Java 路径以自动选择，或改用 64 位 Java",
                crate::errors::GAME_JAVA_64BIT_PREFIX,
            ))),
            JavaUse::Server(heap) => validate_java_heap(java, heap).map_err(JavaMismatch),
            _ => Ok(()),
        }
    }

    fn allows(&self, major: u32) -> bool {
        major >= self.min && self.hard_max.is_none_or(|max| major <= max)
    }

    fn range(&self) -> String {
        match self.hard_max {
            Some(max) if self.min == max => max.to_string(),
            Some(max) => format!("{}–{max}", self.min),
            None => format!("{}{}", self.min, crate::errors::JAVA_OR_NEWER),
        }
    }

    fn validate(&self) -> Result<(), JavaMismatch> {
        if let Some(max) = self.hard_max.filter(|max| *max < self.min) {
            return Err(JavaMismatch(format!(
                "{}，但版本元数据要求 Java {}，最高只能使用 Java {max}。请检查游戏版本元数据",
                self.reason, self.min
            )));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct JavaMismatch(String);

impl std::fmt::Display for JavaMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub(crate) fn numeric_release(id: &str) -> Option<(u32, u32, u32)> {
    let mut parts = id.split('.');
    fn part(text: &str) -> Option<u32> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        text.parse().ok()
    }
    let major = part(parts.next()?)?;
    let minor = part(parts.next()?)?;
    let patch = part(parts.next().unwrap_or("0"))?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub(crate) fn java_constraint(metadata: &Value, loader: Option<&str>) -> JavaConstraint {
    let required = required_java_major(metadata);
    let legacy_wrapper = metadata["mainClass"].as_str() == Some("net.minecraft.launchwrapper.Launch")
        && metadata["libraries"].as_array().is_some_and(|libraries| {
            libraries.iter().any(|library| {
                library["name"]
                    .as_str()
                    // group:artifact:version[:classifier][@extension], as maven_path reads it.
                    .and_then(|name| name.split('@').next())
                    .and_then(|name| name.strip_prefix("net.minecraft:launchwrapper:"))
                    .and_then(|coordinate| numeric_release(coordinate.split(':').next()?))
                    .is_some_and(|version| version < (1, 13, 0))
            })
        });
    let preferred_max = match loader {
        Some("forge" | "neoforge") => metadata["_launcherBaseId"]
            .as_str()
            .and_then(numeric_release)
            .and_then(|release| match release {
                (1, 7, 10..) | (1, 8..=16, _) => Some(8),
                (1, 17, _) => Some(16),
                (1, 18..=19, _) | (1, 20, 0..=4) => Some(17),
                // Only the 1.x line; 26.x and later declare their own Java.
                (1, 20, 5..) | (1, 21.., _) => Some(21),
                _ => None,
            }),
        _ => None,
    };
    let reason = if legacy_wrapper {
        "使用旧版 LaunchWrapper 的版本"
    } else {
        match (loader, preferred_max) {
            (Some("forge"), Some(_)) => "此版本的 Forge 加载器",
            (Some("neoforge"), Some(_)) => "此版本的 NeoForge 加载器",
            _ => "此游戏版本",
        }
    };
    JavaConstraint {
        usage: JavaUse::Game,
        required,
        min: required,
        hard_max: legacy_wrapper.then_some(8),
        preferred_max,
        reason,
    }
}

pub(crate) fn pick_java(runtimes: &[JavaRuntime], constraint: &JavaConstraint) -> Result<JavaRuntime, JavaMismatch> {
    constraint.validate()?;
    runtimes
        .iter()
        .filter(|java| constraint.allows(java.major) && constraint.check_architecture(java).is_ok())
        // Soft loader ranges only warn: every allowed runtime is at least `min`,
        // so lowest-major-first already prefers the newest runtime they accept.
        .min_by_key(|java| (
            java.major != constraint.required,
            java.major,
            !java.is_64bit,
            java.path.as_str(),
        ))
        .cloned()
        .ok_or_else(|| {
            let mut found: Vec<_> = runtimes.iter().map(|java| java.major).collect();
            found.sort_unstable();
            found.dedup();
            let found = if found.is_empty() {
                "无".to_owned()
            } else {
                found.iter().map(u32::to_string).collect::<Vec<_>>().join("、")
            };
            JavaMismatch(format!(
                "{}{}{}{}{found}。请在设置中启用“自动准备 Java”，或安装兼容的 64 位 Java",
                constraint.reason,
                crate::errors::JAVA_NEEDED,
                constraint.range(),
                crate::errors::JAVA_FOUND,
            ))
        })
}

/// Names which Java path setting a pinned-Java error is about. An instance
/// path overrides the global one, so clearing the global field cannot help.
pub(crate) fn name_java_pin_source(error: String, instance_pin: bool) -> String {
    let (field, invalid) = if instance_pin {
        ("请清空实例设置中的 Java 路径", "实例设置中的 Java 路径无效")
    } else {
        ("请在“设置 › Java”中清空 Java 路径", "“设置 › Java”中的 Java 路径无效")
    };
    error
        .replace("设置中的 Java 路径无效", invalid)
        .replace("请清空 Java 路径", field)
}

pub(crate) fn pick_configured_java(
    runtimes: &[JavaRuntime],
    configured_path: &str,
    constraint: &JavaConstraint,
) -> Result<JavaRuntime, JavaMismatch> {
    if configured_path.trim().is_empty() {
        return pick_java(runtimes, constraint);
    }
    constraint.validate()?;
    let process_path = to_process_path(Path::new(configured_path)).map_err(JavaMismatch)?;
    let runtime = runtimes
        .iter()
        .find(|runtime| runtime.path.eq_ignore_ascii_case(&process_path.to_string_lossy()))
        .ok_or_else(|| JavaMismatch(format!("设置中的 {}；请重新扫描 Java", crate::errors::JAVA_PATH_INVALID)))?;
    constraint.check_architecture(runtime)?;
    if !constraint.allows(runtime.major) {
        return Err(JavaMismatch(format!(
            "{}{}{}{}{}。请清空 Java 路径以自动选择，或安装兼容的 Java",
            constraint.reason,
            crate::errors::JAVA_NEEDED,
            constraint.range(),
            crate::errors::JAVA_SELECTED,
            runtime.major,
        )));
    }
    Ok(runtime.clone())
}

pub(crate) fn validate_java_heap(java: &JavaRuntime, max_mb: u32) -> Result<(), String> {
    let limit = crate::errors::MAX_32BIT_CHOSEN_HEAP_MB;
    if !java.is_64bit && max_mb > limit {
        return Err(format!("{}{limit} MiB，请改用 64 位 Java 或降低最大内存", crate::errors::JAVA_HEAP_32BIT_PREFIX));
    }
    Ok(())
}

pub(crate) fn java_preference_warning(java: &JavaRuntime, constraint: &JavaConstraint) -> Option<String> {
    let max = constraint.preferred_max.filter(|max| java.major > *max)?;
    if constraint.min > max {
        return Some(format!(
            "{}建议使用不高于 Java {max} 的运行时，但版本元数据至少要求 Java {}，正在使用 Java {}",
            constraint.reason, constraint.min, java.major
        ));
    }
    Some(format!(
        "{}建议使用不高于 Java {max} 的运行时，正在使用 Java {}；如果加载器报错，请改用匹配的 Java",
        constraint.reason, java.major
    ))
}

pub(crate) fn needs_official_install(
    config: &Config,
    selected: &Result<JavaRuntime, JavaMismatch>,
    constraint: &JavaConstraint,
) -> bool {
    config.java_path.trim().is_empty()
        && config.java_auto_download
        && constraint.allows(constraint.required)
        && !selected
            .as_ref()
            .is_ok_and(|java| java.major == constraint.required)
}

pub(crate) async fn select_java(
    config: &Config,
    data_dir: &Path,
    constraint: &JavaConstraint,
) -> Result<JavaRuntime, JavaMismatch> {
    constraint.validate()?;
    let runtimes = detect_java(config, data_dir).await;
    let picked = pick_intact_java(runtimes, config, data_dir, constraint).await;
    if let Ok(java) = &picked {
        if let Some(root) = managed_runtime_root(data_dir, &java.path) {
            touch_runtime_marker(&root);
        }
    }
    picked
}

/// Verify launcher-managed runtimes even when pinned. A failed automatic
/// choice can be repaired, but a pin must never be silently replaced.
pub(crate) async fn pick_intact_java(
    mut runtimes: Vec<JavaRuntime>,
    config: &Config,
    data_dir: &Path,
    constraint: &JavaConstraint,
) -> Result<JavaRuntime, JavaMismatch> {
    loop {
        let picked = pick_configured_java(&runtimes, &config.java_path, constraint);
        let Ok(java) = &picked else { return picked };
        let Some(root) = managed_runtime_root(data_dir, &java.path) else { return picked };
        if managed_runtime_intact(&root).await {
            touch_runtime_marker(&root);
            return picked;
        }
        if !config.java_path.trim().is_empty() {
            return Err(JavaMismatch(crate::errors::JAVA_MANAGED_DAMAGED.into()));
        }
        let damaged = java.path.clone();
        runtimes.retain(|runtime| runtime.path != damaged);
    }
}

/// The folder of a runtime install_official_java published, which is
/// runtimes/<component>/<version> with Java at bin/java.exe.
pub(crate) fn managed_runtime_root(data_dir: &Path, java: &str) -> Option<PathBuf> {
    use std::path::Component::Normal;
    let java = Path::new(java);
    if !java_executable_name(java.file_name()?) {
        return None;
    }
    // Resolve the directories so aliases still match if Java disappears after probing.
    let runtimes = data_dir.join("runtimes");
    let bin = java.parent()?;
    let (runtimes, bin) = match (runtimes.canonicalize(), crate::storage::canonical_existing_ancestor(bin)) {
        (Ok(root), Ok(directory)) => (root, directory),
        _ => (to_process_path(&runtimes).ok()?, bin.to_owned()),
    };
    let rest: Vec<_> = crate::storage::directory_tail(&bin, &runtimes)?.components().collect();
    let [Normal(_), Normal(_), Normal(name)] = rest[..] else { return None };
    if !name.eq_ignore_ascii_case("bin") {
        return None;
    }
    bin.parent().map(Path::to_owned)
}

/// Automatic reuse requires a readable manifest and verified regular files.
pub(crate) async fn managed_runtime_intact(root: &Path) -> bool {
    let Ok(bytes) = tokio::fs::read(root.join("runtime-manifest.json")).await else { return false };
    let Ok(manifest) = serde_json::from_slice::<Value>(&bytes) else { return false };
    let Some(files) = manifest["files"].as_object() else { return false };
    let mut listed = Vec::new();
    for (path, entry) in files {
        match entry["type"].as_str() {
            Some("directory") => {}
            Some("file") => match download_from(&entry["downloads"]["raw"], root, Some(path)) {
                Ok(file) => listed.push(file),
                Err(_) => return false,
            },
            _ => return false,
        }
    }
    if listed.is_empty() {
        return false;
    }
    stream::iter(listed.iter().map(file_valid))
        .buffer_unordered(8)
        .all(|valid| async move { matches!(valid, Ok(true)) })
        .await
}

pub(crate) const JAVA_RUNTIME_INDEX:&str="https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

pub(crate) async fn java_runtime_index(
    state: &LauncherState,
    component: &str,
    source: &str,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Value, String> {
    let mut publisher_digest = None;
    let (_, runtime, _) = fetch_bytes_candidates_prefer_resolved(
        state.client()?, JAVA_RUNTIME_INDEX, 4 * 1024 * 1024, source, resolver, Some(&state.control),
        |bytes, candidate| {
            let index = parse_json(bytes)?;
            let runtime = index["windows-x64"][component]
                .as_array()
                .and_then(|entries| entries.first())
                .ok_or("Mojang 未提供该组件的 Windows x64 运行时")?;
            let manifest = &runtime["manifest"];
            let digest = manifest["sha1"].as_str().filter(|hash| valid_sha1(hash))
                .ok_or("Java运行时清单缺少有效 SHA-1")?;
            check_publisher_digest(&mut publisher_digest, candidate.mirror, digest)?;
            validate_id(runtime["version"]["name"].as_str().ok_or("Java运行时版本信息缺失")?)?;
            trusted_url(manifest["url"].as_str().ok_or("Java运行时清单缺少 URL")?)?;
            Ok(runtime.clone())
        },
        |_, _| true,
        None,
    ).await?;
    Ok(runtime)
}

pub(crate) fn create_runtime_stage(data_dir: &Path) -> Result<crate::staging::StagingDirectory, String> {
    // Discovery scans only runtimes. The sibling lock protects long-running installs.
    let staging = safe_join(data_dir, "runtime-staging")?;
    clean_runtime_stages(&staging, std::time::SystemTime::now());
    crate::staging::StagingDirectory::create_locked(staging.join(uuid::Uuid::new_v4().to_string()))
}

pub(crate) fn clean_runtime_stages(staging: &Path, now: std::time::SystemTime) {
    if let Ok(entries) = fs::read_dir(staging) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if uuid::Uuid::parse_str(name).is_err() {
                continue;
            }
            let Ok(path) = safe_join(staging, name) else { continue };
            let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
            if !metadata.is_dir() || !metadata.modified().ok().and_then(|time| now.duration_since(time).ok())
                .is_some_and(|age| age > Duration::from_secs(24 * 60 * 60))
            {
                continue;
            }
            let Ok(lock_path) = safe_join(staging, &format!("{name}.lock")) else { continue };
            let Ok(lock) = fs::OpenOptions::new().read(true).write(true).open(&lock_path) else { continue };
            if lock.try_lock().is_ok() && remove_runtime_tree(&path).is_ok() {
                drop(lock);
                let _ = fs::remove_file(lock_path);
            }
        }
    }
}

pub(crate) const RUNTIME_MARKER: &str = ".voxelight-last-used";
pub(crate) const RUNTIME_KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Refreshes the last-used marker of a managed runtime. Its modified time is
/// the only state; the file itself stays empty.
pub(crate) fn touch_runtime_marker(root: &Path) {
    let marker = root.join(RUNTIME_MARKER);
    match fs::symlink_metadata(&marker) {
        Ok(metadata) => {
            if crate::storage::linked(&metadata) || !metadata.is_file() {
                return;
            }
            let mut options = fs::OpenOptions::new();
            options.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.access_mode(0x100); // FILE_WRITE_ATTRIBUTES
            }
            #[cfg(not(windows))]
            options.write(true);
            match options.open(&marker) {
                Ok(file) => {
                    if let Err(error) = file.set_modified(std::time::SystemTime::now()) {
                        eprintln!("[voxelight/runtimes] cannot refresh {}: {error}", marker.display());
                    }
                }
                Err(error) => eprintln!("[voxelight/runtimes] cannot open {}: {error}", marker.display()),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match fs::OpenOptions::new().write(true).create_new(true).open(&marker) {
                Ok(file) => {
                    if let Err(error) = file.set_modified(std::time::SystemTime::now()) {
                        eprintln!("[voxelight/runtimes] cannot stamp {}: {error}", marker.display());
                    }
                }
                Err(error) => eprintln!("[voxelight/runtimes] cannot create {}: {error}", marker.display()),
            }
        }
        Err(error) => eprintln!("[voxelight/runtimes] cannot read {}: {error}", marker.display()),
    }
}

pub(crate) fn known_runtime_component_major(component: &str) -> Option<u32> {
    match component {
        "jre-legacy" => Some(8),
        "java-runtime-alpha" => Some(16),
        "java-runtime-beta" | "java-runtime-gamma" => Some(17),
        "java-runtime-delta" => Some(21),
        "java-runtime-epsilon" => Some(25),
        _ => None,
    }
}

pub(crate) fn runtime_release_major(root: &Path) -> Option<u32> {
    let path = root.join("release");
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || crate::storage::linked(&metadata) || metadata.len() > 64 * 1024 {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    text.lines().find_map(|line| {
        let (key, value) = line.trim().split_once('=')?;
        if key.trim() != "JAVA_VERSION" {
            return None;
        }
        java_major(value.trim().trim_matches('"'))
    })
}

pub(crate) fn runtime_version_order(left: &str, right: &str) -> std::cmp::Ordering {
    fn key(version: &str) -> Vec<u64> {
        version
            .split(|character: char| !character.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .map(|part| part.parse().unwrap_or(0))
            .collect()
    }
    key(left).cmp(&key(right)).then_with(|| left.cmp(right))
}

/// Removes a tree without following symbolic links or junction points.
pub(crate) fn remove_runtime_tree(path: &Path) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if crate::storage::linked(&metadata) {
        return fs::remove_dir(path).or_else(|_| fs::remove_file(path));
    }
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            remove_runtime_tree(&entry?.path())?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

pub(crate) fn runtime_tree_size(path: &Path) -> u64 {
    let Ok(metadata) = fs::symlink_metadata(path) else { return 0 };
    if crate::storage::linked(&metadata) {
        return 0;
    }
    if metadata.is_dir() {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                total = total.saturating_add(runtime_tree_size(&entry.path()));
            }
        }
        total
    } else if metadata.is_file() {
        metadata.len()
    } else {
        0
    }
}

pub(crate) fn runtime_components(runtimes: &Path) -> Vec<(String, Vec<(String, PathBuf, PathBuf)>)> {
    let Ok(root_metadata) = fs::symlink_metadata(runtimes) else { return Vec::new() };
    if !root_metadata.is_dir() || crate::storage::linked(&root_metadata) {
        return Vec::new();
    }
    let Some(canonical_root) = canonical_runtime_path(runtimes) else { return Vec::new() };
    let Ok(entries) = fs::read_dir(runtimes) else { return Vec::new() };
    let mut components = Vec::new();
    for entry in entries.flatten() {
        let Some(component) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if validate_id(&component).is_err() {
            continue;
        }
        let component_path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&component_path) else { continue };
        if !metadata.is_dir() || crate::storage::linked(&metadata) {
            continue;
        }
        let Some(canonical_component) = canonical_runtime_path(&component_path) else { continue };
        let Some(tail) = crate::storage::directory_tail(&canonical_component, &canonical_root) else { continue };
        let mut parts = tail.components();
        if !matches!(parts.next(), Some(std::path::Component::Normal(_))) || parts.next().is_some() {
            continue;
        }
        let Ok(versions) = fs::read_dir(&component_path) else { continue };
        let mut candidates = Vec::new();
        for version_entry in versions.flatten() {
            let Some(version) = version_entry.file_name().to_str().map(str::to_owned) else { continue };
            if validate_id(&version).is_err() {
                continue;
            }
            let version_path = version_entry.path();
            let Ok(metadata) = fs::symlink_metadata(&version_path) else { continue };
            if !metadata.is_dir() || crate::storage::linked(&metadata) {
                continue;
            }
            let Some(canonical_version) = canonical_runtime_path(&version_path) else { continue };
            let Some(tail) = crate::storage::directory_tail(&canonical_version, &canonical_root) else { continue };
            let parts: Vec<_> = tail.components().collect();
            let [std::path::Component::Normal(_), std::path::Component::Normal(_)] = parts[..] else { continue };
            candidates.push((version, version_path, canonical_version));
        }
        if !candidates.is_empty() {
            components.push((component, candidates));
        }
    }
    components
}

pub(crate) fn canonical_runtime_path(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    Some(comparable_path(&canonical))
}

pub(crate) fn comparable_path(path: &Path) -> PathBuf {
    if let Ok(processed) = to_process_path(path) {
        return processed;
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let units: Vec<u16> = path.as_os_str().encode_wide().collect();
        let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
        if units.starts_with(&prefix) {
            let rest = &units[prefix.len()..];
            let unc: Vec<u16> = r"UNC\".encode_utf16().collect();
            if rest.starts_with(&unc) {
                let mut output: Vec<u16> = r"\\".encode_utf16().collect();
                output.extend_from_slice(&rest[unc.len()..]);
                return PathBuf::from(OsString::from_wide(&output));
            }
            if rest.len() >= 2 && rest[1] == b':' as u16 {
                return PathBuf::from(OsString::from_wide(rest));
            }
        }
    }
    path.to_path_buf()
}

pub(crate) fn normalize_java_pin(path: &str) -> Option<PathBuf> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let raw = Path::new(trimmed);
    if let Ok(canonical) = raw.canonicalize() {
        return Some(comparable_path(&canonical));
    }
    let cleaned = comparable_path(raw);
    if let Ok(canonical) = cleaned.canonicalize() {
        return Some(comparable_path(&canonical));
    }
    if let (Some(parent), Some(name)) = (cleaned.parent(), cleaned.file_name()) {
        if let Ok(parent) = parent.canonicalize() {
            return Some(comparable_path(&parent.join(name)));
        }
    }
    Some(cleaned)
}

pub(crate) fn runtime_pinned(root: &Path, canonical_root: &Path, pins: &[PathBuf]) -> bool {
    pins.iter().any(|pin| {
        crate::storage::directory_tail(pin, canonical_root).is_some()
            || crate::storage::directory_tail(pin, root).is_some()
    })
}

pub(crate) fn runtime_pins(data: &Persisted) -> Vec<PathBuf> {
    let mut raw = Vec::new();
    if !data.config.java_path.trim().is_empty() {
        raw.push(data.config.java_path.clone());
    }
    for instance in &data.instances {
        if let Some(path) = instance.java_path.as_deref() {
            raw.push(path.to_owned());
        }
    }
    raw.iter().filter_map(|path| normalize_java_pin(path)).collect()
}

pub(crate) fn runtime_staging_directory(data_dir: &Path, create: bool) -> Option<PathBuf> {
    let staging = safe_join(data_dir, "runtime-staging").ok()?;
    match fs::symlink_metadata(&staging) {
        Ok(metadata) => (metadata.is_dir() && !crate::storage::linked(&metadata)).then_some(staging),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && create => {
            fs::create_dir_all(&staging).ok()?;
            let metadata = fs::symlink_metadata(&staging).ok()?;
            (metadata.is_dir() && !crate::storage::linked(&metadata)).then_some(staging)
        }
        Err(_) => None,
    }
}

pub(crate) fn clean_removing_runtime_stages(staging: &Path) -> Vec<(String, u64)> {
    let mut removed = Vec::new();
    let Ok(entries) = fs::read_dir(staging) else { return removed };
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else { continue };
        if crate::staging::stage_token(name, "removing-").is_none() {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
        if !metadata.is_dir() || crate::storage::linked(&metadata) {
            continue;
        }
        let size = runtime_tree_size(&path);
        match remove_runtime_tree(&path) {
            Ok(()) => removed.push((name.to_owned(), size)),
            Err(error) => eprintln!("[voxelight/runtimes] cannot finish removing {name}: {error}"),
        }
    }
    removed
}

pub(crate) async fn verify_runtime_files(
    control: &crate::downloads::DownloadControl,
    manifest: &Download,
    files: &[Download],
) -> Result<(), String> {
    for file in std::iter::once(manifest).chain(files) {
        control.checkpoint().await?;
        if !control.during_cancellable_io(file_valid(file)).await?? {
            return Err("SHA-1 或文件大小校验失败".into());
        }
    }
    Ok(())
}

fn retire_previous_runtime(staging: &Path, previous: &Path) {
    // After this move the existing removal sweep can finish a partial delete.
    let removing = staging.join(format!("removing-{}", uuid::Uuid::new_v4()));
    if crate::storage::rename_owned_directory(previous, &removing).is_ok() {
        let _ = remove_runtime_tree(&removing);
    }
}

/// The parked tree mirrors runtimes/<component>/<version>. The profile
/// lock excludes another publisher while startup resolves the two renames.
pub(crate) fn recover_runtime_replacements(data_dir: &Path) {
    let Some(staging) = runtime_staging_directory(data_dir, false) else { return };
    for (component, versions) in runtime_components(&staging.join("previous")) {
        for (version, previous, _) in versions {
            let Ok(target) = safe_join(data_dir, &format!("runtimes/{component}/{version}")) else { continue };
            match target.try_exists() {
                Ok(false) => {
                    let Some(parent) = target.parent() else { continue };
                    if fs::create_dir_all(parent).is_err() { continue }
                    let _ = crate::storage::retry_transient_io(|| {
                        crate::storage::rename_owned_directory(&previous, &target)
                    });
                }
                Ok(true) if target.join("bin").join(JAVA_EXECUTABLE).is_file() => {
                    retire_previous_runtime(&staging, &previous);
                }
                _ => {} // Keep the backup when the destination cannot be identified.
            }
        }
    }
}

pub(crate) fn publish_runtime(
    stage: &mut crate::staging::StagingDirectory,
    target: &Path,
) -> Result<(), String> {
    use crate::storage::rename_owned_directory;
    fs::create_dir_all(target.parent().ok_or("下载路径缺少父目录")?).map_err(|e| e.to_string())?;
    let staging = stage.path().parent().ok_or("Missing runtime staging folder")?.to_owned();
    let component = target.parent().and_then(Path::file_name).and_then(|s| s.to_str()).ok_or("Missing runtime component")?;
    let version = target.file_name().and_then(|s| s.to_str()).ok_or("Missing runtime version")?;
    let previous = safe_join(&staging, &format!("previous/{component}/{version}"))?;
    let replacing = target.is_dir();
    // A sync tool can recreate the destination while the original is parked.
    // Neither tree then belongs to this attempt. Keep both outside the sweeps.
    let conflict = (replacing && previous.try_exists().map_err(|e| e.to_string())?)
        .then(uuid::Uuid::new_v4);
    let parked = match conflict {
        Some(id) => staging.join(format!("recreated-{id}")),
        None => previous.clone(),
    };
    if replacing {
        fs::create_dir_all(parked.parent().unwrap()).map_err(|e| e.to_string())?;
        rename_owned_directory(target, &parked).map_err(|e| e.to_string())?;
    }
    if let Err(error) = stage.publish(target) {
        if replacing {
            crate::storage::retry_transient_io(|| rename_owned_directory(&parked, target)).map_err(|e| e.to_string())?;
        }
        return Err(error.to_string());
    }
    if let Some(id) = conflict {
        // Only now can we take the original out of startup recovery. Leave an
        // unrelated file occupying the backup name exactly where it was.
        if previous.is_dir() {
            let saved = staging.join(format!("original-{id}"));
            if let Err(error) = crate::storage::retry_transient_io(|| rename_owned_directory(&previous, &saved)) {
                eprintln!("[voxelight/runtimes] cannot set aside {component}/{version}: {error}");
            }
        }
    } else if replacing {
        retire_previous_runtime(&staging, &previous);
    }
    Ok(())
}

pub(crate) async fn install_official_java(
    state: &LauncherState,
    app: Option<&AppHandle>,
    metadata: &Value,
    config: &Config,
    constraint: &JavaConstraint,
    resolver: &(dyn Fn(&str) -> String + Sync),
    emit_final_progress: bool,
) -> Result<JavaRuntime, String> {
    constraint.validate().map_err(|error| error.to_string())?;
    let effective = crate::source_select::with_effective_source(state, config).await?;
    let config = &effective;
    let required = constraint.required;
    let component = metadata["javaVersion"]["component"]
        .as_str()
        .or_else(|| match required {
            8 => Some("jre-legacy"),
            16 => Some("java-runtime-alpha"),
            17 => Some("java-runtime-gamma"),
            21 => Some("java-runtime-delta"),
            25 => Some("java-runtime-epsilon"),
            _ => None,
        })
        .ok_or("Mojang 未提供此 Java 主版本的运行时组件")?;
    validate_id(component)?;
    state.control.checkpoint().await?;
    let mut stage = create_runtime_stage(&state.data_dir)?;
    let runtime = java_runtime_index(state, component, &config.download_source, resolver).await?;
    let vendor_version = runtime["version"]["name"]
        .as_str()
        .ok_or("Java运行时版本信息缺失")?;
    validate_id(vendor_version)?;
    let target = safe_join(
        &state.data_dir,
        &format!("runtimes/{component}/{vendor_version}"),
    )?;
    let root = stage.path();
    let manifest_download =
        download_from(&runtime["manifest"], root, Some("runtime-manifest.json"))?;
    let (runtime_manifest, _) = ensure_json_download_with_source_and_control_resolved(
        state.client(),
        &manifest_download,
        &config.download_source,
        Some(&state.control),
        resolver,
        |value| {
            let files = value["files"].as_object().ok_or("Java运行时文件清单无效")?;
            for (path, entry) in files {
                match entry["type"].as_str() {
                    Some("directory") => {
                        safe_join(root, path)?;
                    }
                    Some("file") => {
                        download_from(&entry["downloads"]["raw"], root, Some(path))?;
                    }
                    Some("link") => {
                        return Err(
                            "Windows运行时清单包含符号链接，当前安装器拒绝不安全的链接条目".into(),
                        )
                    }
                    _ => return Err("Java运行时清单包含未知文件类型".into()),
                }
            }
            Ok(())
        },
    )
    .await?;
    let mut files = Vec::new();
    for (path, entry) in runtime_manifest["files"]
        .as_object()
        .ok_or("Java运行时文件清单无效")?
    {
        state.control.checkpoint().await?;
        match entry["type"].as_str() {
            Some("directory") => {
                tokio::fs::create_dir_all(safe_join(root, path)?)
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Some("file") => files.push(download_from(
                &entry["downloads"]["raw"],
                root,
                Some(path),
            )?),
            Some("link") => {
                return Err("Windows运行时清单包含符号链接，当前安装器拒绝不安全的链接条目".into())
            }
            _ => return Err("Java运行时清单包含未知文件类型".into()),
        }
    }
    let total = files.len();
    if total > 20_000 {
        return Err("Java运行时文件数量超出限制".into());
    }
    let total_bytes = files.iter().filter_map(|file| file.size).sum::<u64>();
    if total_bytes > 2 * 1024 * 1024 * 1024 {
        return Err("Java运行时总体积超出限制".into());
    }
    let done = AtomicUsize::new(0);
    let bytes = AtomicU64::new(0);
    let version_id = metadata["id"].as_str().unwrap_or(component);
    log_optional(app,state,None,"info",format!("安装Mojang Windows x64 Java {required} ({vendor_version})，共{total}个文件，逐文件SHA-1校验"));
    progress_optional(
        app,
        state,
        version_id,
        "java-runtime",
        0,
        total,
        0,
        total_bytes,
        format!("下载官方Java {required}"),
    );
    let download_source = config.download_source.as_str();
    let files = stream::iter(files.into_iter().map(|file| {
        let done = &done;
        let bytes = &bytes;
        async move {
            ensure_download_with_source_and_control_resolved_state(
                state,
                &file,
                download_source,
                Some(&state.control),
                resolver,
            )
            .await?;
            let completed = done.fetch_add(1, Ordering::Relaxed) + 1;
            let completed_bytes =
                bytes.fetch_add(file.size.unwrap_or(0), Ordering::Relaxed) + file.size.unwrap_or(0);
            let report = if emit_final_progress {
                completed == 1 || completed % 10 == 0 || completed == total
            } else {
                completed < total && (completed == 1 || completed % 10 == 0)
            };
            if report {
                progress_optional(
                    app,
                    state,
                    version_id,
                    "java-runtime",
                    completed,
                    total,
                    completed_bytes,
                    total_bytes,
                    format!("官方Java已校验{completed}/{total}个文件"),
                );
            }
            Ok::<_, String>(file)
        }
    }))
    .buffer_unordered(config.download_concurrency.clamp(1, 16))
    .try_collect::<Vec<_>>()
    .await?;
    verify_runtime_files(&state.control, &manifest_download, &files).await?;
    let java_path = safe_join(root, "bin/java.exe")?;
    let mut java = state.control.during_cancellable_io(inspect_java(java_path))
        .await?
        .ok_or("官方Java文件校验通过，但java -version无法运行；请检查系统兼容性和文件权限")?;
    constraint.check_architecture(&java).map_err(|error| error.to_string())?;
    if java.major != required || !constraint.allows(java.major) {
        return Err(format!(
            "官方Java实际主版本{}与游戏要求{required}不一致",
            java.major
        ));
    }
    java.path = process_path_text(&safe_join(&target, "bin/java.exe")?)?;
    state.control.checkpoint().await?;
    publish_runtime(&mut stage, &target)?;
    touch_runtime_marker(&target);
    log_optional(
        app,
        state,
        None,
        "info",
        format!("官方Java {} 已安装并通过实际运行检测", java.version),
    );
    Ok(java)
}

pub(crate) async fn select_or_install_java(
    state: &LauncherState,
    app: &AppHandle,
    config: &Config,
    metadata: &Value,
    usage: JavaUse,
) -> Result<JavaRuntime, String> {
    // The managed vanilla server and loader installers pass Mojang metadata.
    let constraint = JavaConstraint { usage, ..java_constraint(metadata, None) };
    select_or_install_java_constrained(state, Some(app), config, metadata, constraint, &identity_url, true).await
}

pub(crate) fn java_download_unavailable(error: &str) -> bool {
    if error.contains("SHA-1") || error.contains(crate::downloads::CANCELLED) {
        return false;
    }
    // An unusable session client returns its proxy error before the first request.
    if crate::errors::network::Error::is_code(error) || error == "Mojang 未提供此 Java 主版本的运行时组件" {
        return true;
    }
    // The download helpers aggregate all attempts. A later timeout must never
    // hide a failed validation or a local write error from an earlier source.
    let attempts = error.strip_prefix("元数据候选均失败：").or_else(|| {
        error.strip_prefix("资源下载失败（")?.split_once("）：").map(|(_, details)| details)
    });
    attempts.is_some_and(|attempts| attempts.split('；').all(|attempt| {
        let Some((_, reason)) = attempt.split_once('：') else { return false; };
        matches!(reason, crate::parts::STALLED | "下载在预期大小之前结束" | "Mojang 未提供该组件的 Windows x64 运行时")
            || [
                "元数据请求失败：", "下载服务返回错误：", "下载失败（HTTP ",
                "error sending request", "HTTP status client error", "HTTP status server error",
                "request or response body error", "error decoding response body", "operation timed out",
            ].iter().any(|prefix| reason.starts_with(prefix))
    }))
}

pub(crate) fn java_install_result(
    installed: Result<JavaRuntime, String>,
    selected: Result<JavaRuntime, JavaMismatch>,
    constraint: &JavaConstraint,
    warn: impl FnOnce(String),
) -> Result<JavaRuntime, String> {
    match (installed, selected) {
        (Err(error), Ok(java)) if constraint.allows(java.major) && java_download_unavailable(&error) => {
            warn(format!("无法下载首选的 Java {}，改用已安装的 Java {}", constraint.required, java.major));
            Ok(java)
        }
        (result, _) => result,
    }
}

pub(crate) async fn select_or_install_java_constrained(
    state: &LauncherState,
    app: Option<&AppHandle>,
    config: &Config,
    metadata: &Value,
    constraint: JavaConstraint,
    resolver: &(dyn Fn(&str) -> String + Sync),
    emit_final_progress: bool,
) -> Result<JavaRuntime, String> {
    // Probing installed runtimes can take seconds each; a cancel ends the wait.
    let selected = state.control.during_cancellable_io(select_java(config, &state.data_dir, &constraint)).await?;
    let java = if needs_official_install(config, &selected, &constraint) {
        let installed = install_official_java(
            state,
            app,
            metadata,
            config,
            &constraint,
            resolver,
            emit_final_progress,
        )
        .await;
        state.control.checkpoint().await?;
        java_install_result(installed, selected, &constraint, |message| log_optional(app, state, None, "warn", message))?
    } else {
        selected.map_err(|error| error.to_string())?
    };
    if let Some(root) = managed_runtime_root(&state.data_dir, &java.path) {
        touch_runtime_marker(&root);
    }
    if let Some(warning) = java_preference_warning(&java, &constraint) {
        log_optional(app, state, None, "warn", warning);
    }
    Ok(java)
}

#[tauri::command]
pub async fn install_java(
    app: AppHandle,
    state: tauri::State<'_, Arc<LauncherState>>,
    game_version: String,
    request_id: Option<String>,
) -> Result<JavaRuntime, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            validate_id(&game_version)?;
            let _guard = state
                .operation
                .try_lock()
                .map_err(|_| "已有安装或启动准备任务运行")?;
            let task = state
                .control
                .begin("java", &game_version, "安装Mojang官方Java")?;
            let result = async {
                let config = state.snapshot()?.config;
                let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
                let metadata = resolve_metadata(&state, &game_version, &root).await?;
                let constraint = java_constraint(&metadata, crate::version_context::detect_loader(&metadata));
                install_official_java(&state, Some(&app), &metadata, &config, &constraint, &identity_url, true).await
            }
            .await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            result
        })
        .await
}
