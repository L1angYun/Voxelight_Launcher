//! Optional core DLL for an otherwise unmodified Minecraft launch.

use crate::{
    game_libraries::{classpath_artifact, classpath_artifact_path, native_classifier, native_download},
    jvm_arguments::custom_jvm_arguments, launch_files::PatchedLwjgl, merged_profile::rules_allow,
    models::{Instance, JavaRuntime},
    patched_lwjgl::{self, Build},
    state::LauncherState,
    storage::{process_path_text, safe_join},
};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::{
    collections::HashSet, ffi::OsString, fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[cfg(all(windows, target_arch = "x86_64"))]
pub(super) fn windows_x64() -> bool {
    use windows::Win32::System::{
        SystemInformation::{IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_AMD64},
        Threading::{GetCurrentProcess, IsWow64Process2},
    };
    // An x64 launcher can also run under emulation on ARM64.
    let mut process = IMAGE_FILE_MACHINE::default();
    let mut native = IMAGE_FILE_MACHINE::default();
    unsafe { IsWow64Process2(GetCurrentProcess(), &mut process, Some(&mut native)) }.is_ok()
        && native == IMAGE_FILE_MACHINE_AMD64
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub(super) fn windows_x64() -> bool {
    false
}

fn java_x64(path: &Path) -> io::Result<bool> {
    // Both ARM64 and x64 VMs can print "64-Bit". Read the PE machine field
    // from the very executable we selected, without starting Java again.
    let mut file = fs::File::open(path)?;
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    if &dos[..2] != b"MZ" || offset < 64 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut header = [0; 6];
    file.read_exact(&mut header)?;
    Ok(&header == b"PE\0\0\x64\x86")
}

fn overrides(args: &[String]) -> bool {
    args.iter().any(|arg| {
        let key = arg.split_once('=').map_or(arg.as_str(), |(key, _)| key);
        matches!(key, "-Dorg.lwjgl.libname" | "-Dorg.lwjgl.librarypath" | "-XX:VMOptionsFile")
            || arg.starts_with("-Xbootclasspath")
            || arg.starts_with('@')
    })
}

fn text_override(text: &str) -> bool {
    // Unknown/indirect options are not proof that the player made no choice.
    custom_jvm_arguments(text).map_or(true, |arguments| overrides(&arguments))
}

pub(super) fn environment_override(read: impl Fn(&str) -> Option<OsString>) -> bool {
    ["JAVA_TOOL_OPTIONS", "_JAVA_OPTIONS", "JDK_JAVA_OPTIONS"]
        .into_iter()
        .filter_map(read)
        .any(|text| text.to_str().is_none_or(text_override))
}

fn sha1_matches(path: &Path, expected: &str) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut digest = Sha1::new();
    io::copy(&mut file, &mut digest).is_ok() && format!("{:x}", digest.finalize()) == expected
}

fn original_dll(path: &Path, build: &Build) -> bool {
    let Ok(file) = fs::File::open(path) else { return false };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return false;
    };
    let Ok(entry) = archive.by_name(build.entry) else {
        return false;
    };
    if entry.size() != build.original_size || !entry.is_file() {
        return false;
    }
    let mut digest = sha2::Sha256::new();
    io::copy(&mut entry.take(build.original_size + 1), &mut digest).ok() == Some(build.original_size)
        && format!("{:x}", digest.finalize()) == build.original_sha256
}

// A loader can supply the same classes under any Maven coordinates. Inspect
// each unpinned jar's directory, including versioned entries and the client jar.
fn no_competing_lwjgl(path: &str, allowed_native: Option<&str>) -> bool {
    let Ok(file) = fs::File::open(path) else { return false };
    let Ok(mut archive) = zip::ZipArchive::new(file) else { return false };
    let mut manifest = None;
    for entry in archive.file_names() {
        let Ok(entry) = entry else { return false };
        if entry.eq_ignore_ascii_case("META-INF/MANIFEST.MF") {
            if manifest.replace(entry.into_owned()).is_some() {
                return false;
            }
            continue;
        }
        let name: &str = &entry;
        if Some(name) == allowed_native {
            continue;
        }
        let name = name.strip_prefix("META-INF/versions/")
            .and_then(|rest| rest.split_once('/'))
            .map_or(name, |(_, resource)| resource);
        if matches!(name,
            "lwjgl.dll" | "org/lwjgl/lwjgl.dll" | "windows/x64/lwjgl.dll" | "windows/x64/org/lwjgl/lwjgl.dll"
        ) {
            return false;
        }
        if let Some(class) = name.strip_prefix("org/lwjgl/").filter(|name| name.ends_with(".class")) {
            // Other modules (e.g. opengl and system/jemalloc) have their own packages.
            if !class.contains('/') || (class.starts_with("system/") && !class.starts_with("system/jemalloc/")) {
                return false;
            }
        }
    }
    // A manifest Class-Path can silently add more jars. Never follow it.
    // Only the main section matters, even in a large signed manifest.
    let Some(manifest) = manifest else { return true };
    let Ok(entry) = archive.by_name(&manifest) else { return false };
    const LIMIT: u64 = 64 * 1024;
    let mut bytes = Vec::new();
    if entry.take(LIMIT + 1).read_to_end(&mut bytes).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n").replace('\r', "\n");
    for line in text.lines() {
        if line.is_empty() {
            return true;
        }
        if line.split_once(':').is_some_and(|(key, _)| key.eq_ignore_ascii_case("Class-Path")) {
            return false;
        }
    }
    bytes.len() as u64 <= LIMIT
}

pub(super) struct Launch<'a> {
    pub enabled: bool,
    pub windows_x64: bool,
    pub java: &'a JavaRuntime,
    pub instance: Option<&'a Instance>,
    pub global_jvm: &'a str,
    pub environment_override: bool,
    pub metadata: &'a Value,
    pub libraries: &'a Path,
    pub classpath: &'a str,
    pub natives: &'a Path,
}

impl Launch<'_> {
    // 3.2.x uses a separate extraction classifier. 3.3.x has native artifacts
    // on the classpath, including other architectures in the same profile.
    fn jars(&self, expected_version: Option<&str>) -> Option<(PathBuf, PathBuf)> {
        let mut core = None;
        let mut natives = None;
        let add = |target: &mut Option<PathBuf>, path: PathBuf| {
            if target.as_ref().is_some_and(|old| old != &path) {
                return None;
            }
            *target = Some(path);
            Some(())
        };
        for library in self.metadata["libraries"].as_array()? {
            if !rules_allow(library.get("rules")) {
                continue;
            }
            let name = library["name"].as_str()?;
            let Some(coordinate) = name.strip_prefix("org.lwjgl:lwjgl:") else {
                continue;
            };
            let coordinate = coordinate.strip_suffix("@jar").unwrap_or(coordinate);
            let (version, classifier) = coordinate.split_once(':').unwrap_or((coordinate, ""));
            if matches!(classifier, "natives-windows-x86" | "natives-windows-arm64") {
                continue;
            }
            if expected_version.is_some_and(|expected| version != expected) {
                return None;
            }
            if let Some(path) = classpath_artifact(library, self.libraries).ok()? {
                let arg = process_path_text(&path).ok()?;
                if !self.classpath.split(';').any(|entry| entry == arg) {
                    return None;
                }
                match classifier {
                    "" => add(&mut core, path)?,
                    "natives-windows" => add(&mut natives, path)?,
                    _ => return None,
                }
            }
            if let Some(download) = native_download(library, self.libraries).ok()? {
                add(&mut natives, download.path)?;
            }
        }
        Some((core?, natives?))
    }

    fn check_providers(&self, jvm: &[String]) -> Result<(), &'static str> {
        // jvm already contains the effective custom options and expanded
        // version options. Check the global options even for an instance pin.
        if self.environment_override || overrides(jvm) || text_override(self.global_jvm) {
            return Err("existing LWJGL override");
        }
        if let Some(path) = jvm.iter().rev().find_map(|arg| {
            arg.strip_prefix("-Djava.library.path=").or_else(|| (arg == "-Djava.library.path").then_some(""))
        }) {
            if process_path_text(self.natives).as_deref() != Ok(path) {
                return Err("existing LWJGL override");
            }
        }
        let mut found = false;
        for (i, arg) in jvm.iter().enumerate() {
            let cp = if matches!(arg.as_str(), "-cp" | "-classpath" | "--class-path") {
                Some(jvm.get(i + 1).map_or("", String::as_str))
            } else {
                arg.strip_prefix("--class-path=")
            };
            if let Some(value) = cp {
                if value != self.classpath {
                    return Err("custom Java classpath");
                }
                found = true;
            }
        }
        if !found {
            return Err("custom Java classpath");
        }
        Ok(())
    }

    pub(super) fn race_warning(&self, jvm: &[String], choice: &Result<Applied, String>) -> Option<String> {
        let reason = choice.as_ref().err()?;
        // A skipped patch is only a stock launch when the selected providers still apply.
        self.check_providers(jvm).ok()?;
        if !lwjgl_load_race(self.metadata) {
            return None;
        }
        let (core, natives) = self.jars(None)?;
        self.check_classpath(&core, &natives, None).ok()?;
        Some(skipped_message(reason))
    }

    fn select<'a>(&self, jvm: &[String], builds: &'a [Build]) -> Result<&'a Build, &'static str> {
        if !self.enabled {
            return Err("setting disabled");
        }
        let instance = self.instance.filter(|row| !row.id.is_empty()).ok_or("no instance")?;
        if !self.windows_x64 {
            return Err("requires Windows x64");
        }
        if !self.java.is_64bit || !java_x64(Path::new(&self.java.path)).unwrap_or(false) {
            return Err("Java is not confirmed x64");
        }
        self.check_providers(jvm)?;
        let release = self.metadata["_launcherBaseId"].as_str().unwrap_or_default();
        let build = builds
            .iter()
            .find(|build| build.minecraft.contains(&release))
            .ok_or("Minecraft release is not covered")?;
        if instance.failed_patched_lwjgl_sha256.as_deref() == Some(build.patched_sha256) {
            return Err("this build failed to load for this instance");
        }
        let (core, natives) = self.jars(Some(build.version)).ok_or("missing or ambiguous LWJGL libraries")?;
        if !sha1_matches(&core, build.core_sha1) {
            return Err("LWJGL core jar does not match Mojang's file");
        }
        let pinned_natives = sha1_matches(&natives, build.natives_sha1);
        if !pinned_natives && !original_dll(&natives, build) {
            return Err("Windows natives do not match Mojang's files");
        }
        self.check_classpath(&core, &natives, (!pinned_natives).then_some(build.entry))?;
        // Another classifier could replace or exclude the extracted library.
        // Newer profiles normally load directly from the classpath instead.
        const MISMATCH: &str = "unpacked lwjgl.dll does not match Mojang's file";
        let dll = safe_join(self.natives, "lwjgl.dll").map_err(|_| MISMATCH)?;
        if (build.entry == "lwjgl.dll" || dll.try_exists().map_err(|_| MISMATCH)?)
            && crate::storage::sha256(&dll).as_deref() != Ok(build.original_sha256)
        {
            return Err(MISMATCH);
        }
        Ok(build)
    }

    fn check_classpath(&self, core: &Path, natives: &Path, repacked_entry: Option<&str>) -> Result<(), &'static str> {
        const AMBIGUOUS: &str = "competing or unreadable LWJGL classpath entry";
        let core = process_path_text(core).map_err(|_| AMBIGUOUS)?;
        let natives = process_path_text(natives).map_err(|_| AMBIGUOUS)?;
        for path in self.classpath.split(';') {
            if path == core || (path == natives && repacked_entry.is_none()) {
                continue;
            }
            // A repack proved the DLL's identity only. Check its other entries too.
            let allowed = if path == natives { repacked_entry } else { None };
            if !no_competing_lwjgl(path, allowed) {
                return Err(AMBIGUOUS);
            }
        }
        Ok(())
    }

    pub(super) fn prepare(
        &self,
        jvm: &[String],
        builds: &[Build],
        state: &LauncherState,
        command: &tokio::process::Command,
        tail: &[String],
    ) -> Result<Applied, String> {
        // The previous process can save a failure between the launch snapshot
        // and the check that the instance has stopped. Use its latest state.
        let id = &self.instance.ok_or("no instance")?.id;
        let latest = state.snapshot()?;
        let current = Launch {
            enabled: self.enabled && latest.config.use_patched_lwjgl,
            instance: latest.instances.iter().find(|row| row.id == *id),
            ..*self
        };
        let build = current.select(jvm, builds)?;
        let path = library_path(&patched_lwjgl::prepare(&state.data_dir, build)?)?;
        if !command_fits(command.as_std(), tail, &path) {
            return Err("library path exceeds Java command line limit".into());
        }
        Ok(Applied::new(build, path, id, latest.patched_lwjgl_generation))
    }
}

pub(super) fn skipped_message(reason: &str) -> String {
    format!("Voxelight LWJGL patch skipped: {reason}")
}

const OPTION: &str = "-Dorg.lwjgl.libname=";

fn command_fits(command: &std::process::Command, tail: &[String], path: &str) -> bool {
    // CreateProcessW counts UTF-16 units, including the terminating NUL.
    // Bound quoting, escaping and separators even on the direct Java 8 path.
    let units = |arg: &std::ffi::OsStr| {
        let text = arg.to_string_lossy();
        text.encode_utf16().count() + text.matches(['\\', '"']).count() + 3
    };
    let existing = units(command.get_program())
        + command.get_args().map(units).sum::<usize>()
        + tail.iter().map(|arg| units(arg.as_ref())).sum::<usize>();
    existing + OPTION.len() + units(path.as_ref()) < 32_767
}

fn library_path(path: &Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err("relative library path".into());
    }
    let text = process_path_text(path)?.replace('/', "\\");
    #[cfg(windows)]
    if crate::process_output::encode_args(&text, unsafe { windows::Win32::Globalization::GetACP() }).is_none() {
        return Err("library path cannot be represented for Java".into());
    }
    Ok(text)
}

/// Keep this option outside the optional @file. The final DLL check takes
/// place after any pause and immediately before the process is started.
pub(super) fn append_game(command: &mut tokio::process::Command, tail: &[String], path: Option<&str>) {
    if let Some(path) = path {
        command.arg(format!("{OPTION}{path}"));
    }
    command.args(tail);
}

pub(super) struct Applied {
    pub info: PatchedLwjgl,
    pub path: String,
    instance_id: String,
    generation: u64,
    load_attempt: AtomicBool,
    link_error: AtomicBool,
}

pub(super) async fn next_game_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    patch: Option<&Applied>,
    code_page: u32,
) -> Result<Option<String>, String> {
    crate::process_output::next_process_line_with(reader, |bytes| {
        let text = crate::process_output::decode_output(bytes, code_page);
        if let Some(patch) = patch {
            patch.observe(&text);
            // A Windows path can also be valid UTF-8. Check both interpretations
            // against the deployed DLL, but keep the UTF-8 rendering for the log.
            if code_page != 65001 && !bytes.is_ascii() && text.as_bytes() == bytes {
                patch.observe(&crate::process_output::decode_code_page(bytes, code_page));
            }
        }
        text
    }).await
}

impl Applied {
    fn new(build: &Build, path: String, instance_id: &str, generation: u64) -> Self {
        Self {
            info: PatchedLwjgl {
                version: build.version.into(),
                sha256: build.patched_sha256.into(),
            },
            path,
            instance_id: instance_id.into(),
            generation,
            load_attempt: AtomicBool::new(false),
            link_error: AtomicBool::new(false),
        }
    }

    pub(super) fn still_valid(&self, state: &LauncherState) -> bool {
        state.snapshot().is_ok_and(|latest| {
            latest.config.use_patched_lwjgl && latest.patched_lwjgl_generation == self.generation
                && latest.instances.iter().any(|row| row.id == self.instance_id
                    && row.failed_patched_lwjgl_sha256.as_deref() != Some(&self.info.sha256))
        }) && crate::storage::sha256(Path::new(&self.path)).as_deref() == Ok(self.info.sha256.as_str())
    }

    pub(super) fn observe(&self, line: &str) {
        // Only the child's pipes count. Never match our own header or logs.
        if !line
            .as_bytes()
            .windows(9)
            .any(|part| part.eq_ignore_ascii_case(b"lwjgl.dll"))
        {
            return;
        }
        let normalized = line.replace('/', "\\").to_lowercase();
        let path = self.path.to_lowercase();
        for (index, _) in normalized.match_indices(&path) {
            let prefix = normalized[..index].trim_end_matches(['\'', '"']);
            if normalized[index + path.len()..].chars().next()
                .is_some_and(|c| !c.is_whitespace() && !":,;'\")]}>".contains(c))
                || prefix.contains("org.lwjgl.libname")
            {
                continue;
            }
            if prefix.contains("unsatisfiedlinkerror:") {
                self.link_error.store(true, Ordering::Release);
            } else if ["loading ", "loading library ", "loading native library ", "failed to load ",
                "can't load library: ", "could not load library: "].iter().any(|marker| {
                prefix.strip_suffix(marker).is_some_and(|before| !before.ends_with(char::is_alphanumeric))
            }) {
                self.load_attempt.store(true, Ordering::Release);
            }
        }
    }

    pub(super) fn failure_notice(
        &self,
        state: &LauncherState,
        success: bool,
        requested_stop: bool,
        graphics_started: bool,
    ) -> Option<Value> {
        if success
            || requested_stop
            || !(self.link_error.load(Ordering::Acquire)
                || (!graphics_started && self.load_attempt.load(Ordering::Acquire)))
        {
            return None;
        }
        let persisted = state
            .update(|data| {
                if !data.config.use_patched_lwjgl || data.patched_lwjgl_generation != self.generation {
                    return Ok(false);
                }
                let Some(instance) = data.instances.iter_mut().find(|row| row.id == self.instance_id) else {
                    return Ok(false);
                };
                instance.failed_patched_lwjgl_sha256 = Some(self.info.sha256.clone());
                Ok(true)
            })
            .unwrap_or(false);
        Some(json!({
            "code": "patchedLwjglLoadFailed",
            "params": {
                "instanceId": self.instance_id, "version": self.info.version,
                "sha256": self.info.sha256, "persisted": persisted
            }
        }))
    }
}

/// In LWJGL 3.1.6, 3.2.x and 3.3.0 through 3.3.4, a thread exiting during load can make
/// `DllMain` query the JVM before `JNI_OnLoad` sets its pointer. Since 3.3.5, LWJGL
/// only queries the JVM on detach for threads it attached itself (upstream 9a485c1).
pub(crate) fn lwjgl_load_race(metadata: &Value) -> bool {
    let Some(libraries) = metadata["libraries"].as_array() else { return false };
    let (mut core, mut native) = (HashSet::new(), HashSet::new());
    for library in libraries {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        let Some(name) = library["name"].as_str().and_then(|name| name.strip_prefix("org.lwjgl:lwjgl:")) else {
            continue;
        };
        let name = name.strip_suffix("@jar").unwrap_or(name);
        let (version, classifier) = name.split_once(':').unwrap_or((name, ""));
        if matches!(classifier, "natives-windows-x86" | "natives-windows-arm64") {
            continue;
        }
        let Ok(artifact) = classpath_artifact_path(library) else { return false };
        if let Some(path) = artifact {
            let slot = match classifier {
                "" => &mut core,
                "natives-windows" => &mut native,
                _ => return false,
            };
            slot.insert((version, PathBuf::from(path)));
        }
        match native_classifier(library) {
            Ok(Some(download)) => {
                let Some(path) = download["path"].as_str() else { return false };
                native.insert((version, PathBuf::from(path)));
            }
            Err(_) => return false,
            Ok(None) => {}
        }
    }
    if core.len() != 1 || native.len() != 1 {
        return false;
    }
    let (version, _) = core.into_iter().next().unwrap();
    let (dll, _) = native.into_iter().next().unwrap();
    let Some((series, patch)) = version.rsplit_once('.') else { return false };
    version == dll && matches!((series, patch.parse::<u32>()),
        ("3.1", Ok(6)) | ("3.2", Ok(_)) | ("3.3", Ok(0..=4)))
}

#[cfg(test)]
mod tests;
