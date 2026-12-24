//! Running the installers of Forge and NeoForge and checking what they produce.

use crate::{
    loader_profiles::{LibraryProgress, check_declared_loader_destination, controlled_loader_fetch, generated_artifact, library_progress, prepare_loader_profiles, set_library_artifact, sha1_file, validate_profile, write_profile},
    loader_versions::{loader_display_name, unavailable_version},
    state::LauncherState,
    storage::{safe_join, validate_id},
    verified_downloads::Download,
};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    fs, io::Read,
    path::{Path, PathBuf},
    process::Stdio, time::Duration,
};
use tauri::AppHandle;
use tokio::io::BufReader;

pub(crate) fn read_zip_json(path: &Path, name: &str) -> Result<Value, String> {
    let input = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(input).map_err(|e| e.to_string())?;
    let mut entry = archive
        .by_name(name.trim_start_matches('/'))
        .map_err(|e| format!("安装器缺少 {name}：{e}"))?;
    if entry.size() > 8 * 1024 * 1024 {
        return Err("安装器元数据超出大小限制".into());
    }
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    crate::sources::parse_json(&bytes)
}

pub(crate) fn installer_cache_path(root: &Path, file: &str, digest: &str, source: &str) -> Result<PathBuf, String> {
    if !crate::sources::valid_sha1(digest) {
        return Err("官方安装器校验值无效，请切换到官方源重试".into());
    }
    let lane = match source {
        "official" => "official",
        "auto" | "bmclapi" => "verified-mirror",
        _ => return Err("下载源无效".into()),
    };
    safe_join(root, &format!("installers/cache/{lane}/{digest}/{file}"))
}

pub(crate) async fn installer_jar(
    state: &LauncherState,
    loader: &str,
    game_version: &str,
    version: &str,
) -> Result<PathBuf, String> {
    let (coordinate, name, base) = if loader == "forge" {
        (
            format!("{game_version}-{version}"),
            "forge",
            "https://maven.minecraftforge.net/net/minecraftforge/forge",
        )
    } else if game_version == "1.20.1" {
        (
            format!("{game_version}-{version}"),
            "forge",
            "https://maven.neoforged.net/releases/net/neoforged/forge",
        )
    } else {
        (
            version.into(),
            "neoforge",
            "https://maven.neoforged.net/releases/net/neoforged/neoforge",
        )
    };
    let file = format!("{name}-{coordinate}-installer.jar");
    let url = format!("{base}/{coordinate}/{file}");
    let checksum = controlled_loader_fetch(&state.control, crate::metadata_fetch::fetch_official_installer_sha1(state.client()?, &url))
        .await
        .map_err(|error| unavailable_version(loader, game_version, version, error))?;
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    let download = Download {
        path: installer_cache_path(&state.data_dir, &file, &checksum, &source)?,
        url,
        sha1: checksum,
        size: None,
    };
    crate::verified_downloads::ensure_loader_download(state, &download, &source, Some(&state.control)).await?;
    Ok(download.path)
}

pub(crate) async fn read_process_output<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    level: &str,
) -> Result<(), String> {
    let mut lines = BufReader::new(reader);
    while let Some(line) = crate::process_output::next_process_line(&mut lines).await? {
        crate::launcher_log::log(app, state, level, format!("[{loader} installer] {line}"));
    }
    Ok(())
}

pub(crate) async fn wait_for_installer(
    control: &crate::downloads::DownloadControl,
    wait: impl std::future::Future<Output = Result<(), String>>,
    stdout: impl std::future::Future<Output = Result<(), String>>,
    stderr: impl std::future::Future<Output = Result<(), String>>,
    limit: Duration,
    timeout: &str,
) -> Result<(), String> {
    use futures_util::future::{select, try_join, Either};
    let joined = async {
        let pipes = try_join(stdout, stderr);
        futures_util::pin_mut!(wait, pipes);
        match select(wait, pipes).await {
            Either::Left((status, pipes)) => {
                // Descendants can retain an inherited pipe after the installer exits.
                if let Ok(output) = tokio::time::timeout(Duration::from_secs(5), pipes).await {
                    output?;
                }
                status
            }
            Either::Right((output, wait)) => {
                output?;
                wait.await
            }
        }
    };
    control.during_cancellable_io(tokio::time::timeout(limit, joined)).await?
        .map_err(|_| timeout.to_owned())?
}

pub(crate) fn installer_command(java: &Path, jar: &Path, stage: &Path, temp: &Path, proxy: &crate::network::Settings) -> Result<tokio::process::Command, String> {
    use crate::storage::{process_path_text, to_process_path};
    let proxy_args = proxy.installer_args().map_err(|error| error.code().to_owned())?;
    let mut command = tokio::process::Command::new(to_process_path(java)?);
    crate::processes::restrict_java_environment(&mut command);
    command
        .arg(format!("-Djava.io.tmpdir={}", process_path_text(temp)?))
        .arg("-Dfile.encoding=UTF-8")
        .arg("-Djava.awt.headless=true")
        .args(proxy_args)
        .arg("-Dsun.stdout.encoding=UTF-8")
        .arg("-Dsun.stderr.encoding=UTF-8")
        .arg("-jar")
        .arg(to_process_path(jar)?)
        .arg("--installClient")
        .arg(to_process_path(stage)?)
        .current_dir(to_process_path(stage)?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    Ok(command)
}

pub(crate) fn loader_installer_failure(loader: &str, code: Option<i32>) -> String {
    let technical = format!("{loader} 安装器失败，退出码 {code:?}；详见启动器日志");
    format!(
        "{}{}\t{}\t{technical}",
        crate::errors::LOADER_INSTALLER_FAILED_PREFIX,
        loader_display_name(loader),
        code.map(|value| value.to_string()).unwrap_or_default(),
    )
}

pub(crate) fn loader_installer_timeout(loader: &str, minutes: u32) -> String {
    let technical = format!("加载器安装器运行超过 {minutes} 分钟，已终止；详见启动器日志");
    format!(
        "{}{}\t{minutes}\t{technical}",
        crate::errors::LOADER_INSTALLER_TIMEOUT_PREFIX,
        loader_display_name(loader),
    )
}

pub(crate) fn loader_log_message(error: &str) -> String {
    let encoded = error.starts_with(crate::errors::LOADER_INSTALLER_FAILED_PREFIX)
        || error.starts_with(crate::errors::LOADER_INSTALLER_TIMEOUT_PREFIX)
        || error.starts_with(crate::errors::LOADER_VERSION_UNAVAILABLE_PREFIX);
    if encoded {
        crate::errors::expected(error).detail.unwrap_or_else(|| error.to_owned())
    } else {
        error.to_owned()
    }
}

/// The journal and task list keep the encoded error; the log keeps the
/// technical text it always had.
pub(crate) fn log_loader_error(app: &AppHandle, state: &LauncherState, error: &str) {
    let message = loader_log_message(error);
    crate::launcher_log::log(app, state, "error", message);
}

pub(crate) async fn run_installer(
    state: &LauncherState,
    app: &AppHandle,
    java: &Path,
    jar: &Path,
    stage: &Path,
    loader: &str,
) -> Result<(), String> {
    state.control.checkpoint().await?;
    let temp = crate::storage::runtime_temp_directory(stage)?;
    let proxy = crate::network::Settings::from_config(&state.snapshot()?.config).map_err(|error| error.code().to_owned())?;
    let mut command = installer_command(java, jar, stage, &temp, &proxy)?;
    let mut child = state.control.spawn_unless_cancelled(|| command.spawn()).await?
        .map_err(|e| format!("启动 {loader} 官方安装器失败：{e}"))?;
    let stdout = child.stdout.take().ok_or("无法读取安装器输出")?;
    let stderr = child.stderr.take().ok_or("无法读取安装器错误输出")?;
    let timeout = loader_installer_timeout(loader, 15);
    wait_for_installer(
        &state.control,
        async {
            let status = child.wait().await.map_err(|e| e.to_string())?;
            if status.success() {
                Ok(())
            } else {
                Err(loader_installer_failure(loader, status.code()))
            }
        },
        read_process_output(stdout, state, app, loader, "info"),
        read_process_output(stderr, state, app, loader, "warn"),
        Duration::from_secs(15 * 60),
        &timeout,
    ).await
}

#[derive(Default)]
pub(crate) struct PublishedLibraries(Vec<(PathBuf, Option<PathBuf>)>);

impl PublishedLibraries {
    fn rollback(&mut self) -> Result<(), String> {
        let mut failed = None;
        for (path, backup) in self.0.drain(..).rev() {
            let restored = crate::storage::retry_transient_io(|| match &backup {
                Some(backup) => fs::rename(backup, &path),
                None => fs::remove_file(&path),
            });
            if let Err(error) = restored {
                if backup.is_none() && error.kind() == std::io::ErrorKind::NotFound {
                    continue;
                }
                let mut message = format!("{}{error}", crate::errors::LOADER_ROLLBACK_FAILED_PREFIX);
                if let Some(backup) = backup {
                    message.push_str(crate::errors::LOADER_ROLLBACK_BACKUP_SEPARATOR);
                    message.push_str(&backup.to_string_lossy());
                }
                failed.get_or_insert(message);
            }
        }
        failed.map_or(Ok(()), Err)
    }
}

impl Drop for PublishedLibraries {
    fn drop(&mut self) {
        let _ = self.rollback();
    }
}

/// Only libraries under the new, launcher-owned stage can be committed. Saves,
/// options, profiles and unrelated files from the real game directory are untouched.
pub(crate) async fn commit_staged_libraries(
    state: &LauncherState,
    stage: &Path,
    root: &Path,
    profile: &Value,
    mut files: Vec<Download>,
    publisher_profiles: &[&Value],
) -> Result<String, String> {
    let source_root = safe_join(stage, "libraries")?;
    if !source_root.is_dir() {
        return Err("官方安装器未产出依赖库目录".into());
    }
    let destination_root = safe_join(root, "libraries")?;
    let mut queue = VecDeque::from([String::new()]);
    let mut total = 0u64;
    let mut staged = Vec::new();
    while let Some(relative) = queue.pop_front() {
        let directory = if relative.is_empty() {
            source_root.clone()
        } else {
            safe_join(&source_root, &relative)?
        };
        for entry in fs::read_dir(directory).map_err(|e| e.to_string())? {
            state.control.checkpoint().await?;
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            validate_id(&name)?;
            let relative = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let source = safe_join(&source_root, &relative)?;
            let metadata = fs::symlink_metadata(&source).map_err(|e| e.to_string())?;
            if metadata.is_dir() {
                queue.push_back(relative);
                continue;
            }
            if !metadata.is_file() {
                return Err("安装器产物包含非普通文件".into());
            }
            total = total
                .checked_add(metadata.len())
                .ok_or("安装器产物大小溢出")?;
            staged.push((source, metadata.len()));
            if total > 4 * 1024 * 1024 * 1024 || staged.len() > 50_000 {
                return Err("安装器产物超出大小或数量限制".into());
            }
        }
    }

    // The installer can also stage processor dependencies outside the launch
    // profile. Every declared digest is checked before anything is published.
    for publisher in publisher_profiles {
        for library in publisher["libraries"].as_array().into_iter().flatten() {
            state.control.checkpoint().await?;
            let artifact = &library["downloads"]["artifact"];
            let Some(sha1) = artifact["sha1"].as_str().filter(|hash| crate::sources::valid_sha1(hash))
                .or_else(|| library["sha1"].as_str().filter(|hash| crate::sources::valid_sha1(hash)))
            else {
                continue;
            };
            let path = installer_library_path(&source_root, library)?;
            if path.exists() {
                files.push(Download {
                    path,
                    sha1: sha1.to_ascii_lowercase(),
                    size: artifact["size"].as_u64().or_else(|| library["size"].as_u64()),
                    url: String::new(),
                });
            }
        }
    }

    // Generated files without library metadata must be published as staged.
    let declared: HashSet<PathBuf> = files.iter().map(|file| file.path.clone()).collect();
    for (path, size) in staged {
        if declared.contains(&path) {
            continue;
        }
        state.control.checkpoint().await?;
        let hashed = path.clone();
        let sha1 = tokio::task::spawn_blocking(move || sha1_file(&hashed)).await.map_err(|e| e.to_string())??;
        files.push(Download { path, sha1, size: Some(size), url: String::new() });
    }

    let mut checked = HashSet::new();
    let mut pending = Vec::new();
    for file in files {
        state.control.checkpoint().await?;
        let relative = file.path.strip_prefix(&source_root).map_err(|_| "加载器依赖路径越界")?
            .to_string_lossy().replace('\\', "/");
        let source = safe_join(&source_root, &relative)?;
        if !crate::verified_downloads::file_valid(&file).await? {
            return Err("SHA-1 或文件大小校验失败".into());
        }
        if !checked.insert(source.clone()) {
            continue;
        }
        let live = Download { path: safe_join(&destination_root, &relative)?, ..file };
        if !crate::verified_downloads::file_valid(&live).await? {
            pending.push((source, live));
        }
    }

    let mut published = PublishedLibraries::default();
    let result = async {
        for (source, live) in pending {
            state.control.checkpoint().await?;
            let destination = live.path;
            fs::create_dir_all(destination.parent().ok_or("依赖路径无效")?).map_err(|e| e.to_string())?;
            let temporary = destination.with_extension(format!("launcher-{}.tmp", uuid::Uuid::new_v4()));
            let path = temporary.clone();
            let part = tokio::task::spawn_blocking(move || {
                let part = crate::download_io::DownloadPart::create(path.clone())?;
                fs::copy(source, path)?;
                Ok::<_, std::io::Error>(part)
            }).await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
            state.control.checkpoint().await?;
            if !crate::verified_downloads::file_valid(&Download { path: temporary, ..live }).await? {
                return Err("SHA-1 或文件大小校验失败".into());
            }
            state.control.checkpoint().await?;
            let backup = if destination.is_file() {
                let backup = destination.with_extension(format!("launcher-{}.bak", uuid::Uuid::new_v4()));
                fs::rename(&destination, &backup).map_err(|e| e.to_string())?;
                Some(backup)
            } else {
                None
            };
            published.0.push((destination.clone(), backup));
            part.publish(&destination).map_err(|e| e.to_string())?;
            crate::test_points::at(root, "library");
        }
        state.control.checkpoint().await?;
        write_profile(state, root, profile)
    }.await;
    if result.is_err() {
        published.rollback()?;
    } else {
        for (_, backup) in published.0.drain(..) {
            if let Some(backup) = backup {
                let _ = crate::storage::retry_transient_io(|| fs::remove_file(&backup));
            }
        }
    }
    result
}

/// The checked artifacts to prefetch, plus how many declared a remote URL that
/// the allowlist rejects. Those are left to the installer, as before C8, but
/// the caller logs that they were skipped.
pub(crate) fn installer_seed_downloads(stage: &Path, profile: &Value) -> Result<(Vec<Download>, usize), String> {
    let libraries_root = safe_join(stage, "libraries")?;
    let Some(libraries) = profile["libraries"].as_array() else {
        return Ok((Vec::new(), 0));
    };
    let mut files = Vec::new();
    let mut untrusted = 0;
    for library in libraries {
        let artifact = &library["downloads"]["artifact"];
        let url = artifact["url"].as_str().filter(|url| !url.is_empty());
        if url.is_some_and(|url| crate::sources::trusted_url(url).is_err()) {
            untrusted += 1;
            continue;
        }
        if artifact["sha1"].as_str().is_some_and(crate::sources::valid_sha1)
            && artifact["path"].as_str().is_some()
            && url.is_some()
            && artifact["size"].as_u64().is_some()
        {
            files.push(crate::verified_downloads::download_from(artifact, &libraries_root, None)?);
        }
    }
    Ok((files, untrusted))
}

pub(crate) async fn preseed_installer_libraries(state: &LauncherState, stage: &Path, profile: &Value) -> Result<(), String> {
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    if source != "official" {
        // Check every explicit artifact path before downloading any of them.
        let (files, untrusted) = installer_seed_downloads(stage, profile)?;
        if untrusted > 0 {
            crate::metadata_fetch::record_loader_warning(&state.data_dir, &format!(
                "{untrusted} installer libraries declare a download address outside the allowlist; the installer fetches them itself"
            ));
        }
        for file in files {
            state.control.checkpoint().await?;
            crate::verified_downloads::ensure_loader_download(state, &file, &source, Some(&state.control)).await?;
        }
    }
    Ok(())
}

/// Writes the exact SHA-1-verified vanilla profile bytes into the installer
/// staging directory. The installer reads this file later, so it must never be
/// a second read of a path whose contents were only checked earlier.
pub(crate) async fn stage_verified_base_profile(
    state: &LauncherState,
    root: &Path,
    game_version: &str,
    base_json: &Path,
) -> Result<(), String> {
    fs::create_dir_all(base_json.parent().ok_or("暂存路径无效")?).map_err(|e| e.to_string())?;
    let base_bytes = crate::manifests::verified_profile_bytes(state, root, game_version).await?;
    fs::write(base_json, &base_bytes).map_err(|e| e.to_string())
}

/// What an installer in Forge's old layout holds (up to 1.12.2-14.23.5.2847):
/// one file with the whole version profile, and the loader's own jar beside it.
/// There is nothing to run, so the launcher reads it instead of starting it.
pub(crate) struct OldInstaller {
    pub(crate) profile: Value,
    /// The loader's jar in the installer, its Maven name, and its place under `libraries`.
    pub(crate) jar_entry: String,
    jar_name: String,
    pub(crate) jar_path: String,
}

pub(crate) const OLD_INSTALLER_INVALID: &str = "官方安装器的旧版安装信息无效";

pub(crate) fn old_installer_profile(installer: &Value, game_version: &str, version: &str) -> Result<OldInstaller, String> {
    let install = &installer["install"];
    if install["minecraft"].as_str() != Some(game_version) {
        return Err("官方安装器的 Minecraft 依赖与请求版本不一致".into());
    }
    let jar_name = format!("net.minecraftforge:forge:{game_version}-{version}");
    if install["path"].as_str() != Some(&jar_name) {
        return Err("官方安装器的加载器版本与请求版本不一致".into());
    }
    let jar_path = crate::game_libraries::maven_path(&jar_name)?;
    let jar_entry = install["filePath"].as_str().ok_or(OLD_INSTALLER_INVALID)?.to_owned();
    validate_id(&jar_entry)?;
    if !jar_entry.ends_with(".jar") {
        return Err(OLD_INSTALLER_INVALID.into());
    }

    let mut profile = installer["versionInfo"].clone();
    let fields = profile.as_object_mut().ok_or(OLD_INSTALLER_INVALID)?;
    fields.entry("inheritsFrom").or_insert_with(|| game_version.into());
    fields.insert("launcherMetadata".into(), json!({
        "loader":"forge","loaderVersion":version,"officialVanillaBase":game_version
    }));
    validate_profile(&profile, game_version)?;
    let id = profile["id"].as_str().ok_or(OLD_INSTALLER_INVALID)?;
    if install["target"] != profile["id"] || !id.strip_prefix(&format!("{game_version}-"))
        .is_some_and(|suffix| suffix.to_ascii_lowercase().starts_with("forge") && suffix.ends_with(version))
    {
        return Err("安装器生成了非预期版本 ID".into());
    }
    let libraries = profile["libraries"].as_array_mut().ok_or(OLD_INSTALLER_INVALID)?;
    if libraries.iter().any(|library| library.get("downloads").is_some()) {
        return Err(OLD_INSTALLER_INVALID.into());
    }
    libraries.retain(|library| library["clientreq"].as_bool() != Some(false));
    for library in libraries.iter_mut() {
        // The installer itself is checked against the publisher, so a checksum
        // it declares needs no .sha1 file, and some libraries have none. The
        // first one is the jar's, the second is for its packed copy.
        let Some(checksums) = library.get("checksums") else { continue };
        let checksums = checksums.as_array().ok_or(OLD_INSTALLER_INVALID)?;
        let Some(checksum) = checksums.first() else { continue };
        let checksum = checksum.as_str().filter(|hash| crate::sources::valid_sha1(hash))
            .ok_or(OLD_INSTALLER_INVALID)?.to_ascii_lowercase();
        if library["name"] == jar_name && library.get("sha1").is_some() {
            let declared = library["sha1"].as_str().ok_or(OLD_INSTALLER_INVALID)?;
            if !declared.eq_ignore_ascii_case(&checksum) {
                return Err(OLD_INSTALLER_INVALID.into());
            }
        }
        library["sha1"] = checksum.into();
    }
    // The inherited game profile supplies checksums for the native libraries.
    libraries.retain(|library| !crate::game_libraries::native_only(library));
    if libraries.iter().filter(|library| library["name"].as_str() == Some(&jar_name)).count() != 1 {
        return Err(OLD_INSTALLER_INVALID.into());
    }
    Ok(OldInstaller { profile, jar_entry, jar_name, jar_path })
}

/// Puts the loader's jar at its Maven path in the stage and returns the profile
/// with that file's checksum.
pub(crate) fn stage_old_installer(jar: &Path, stage: &Path, old: OldInstaller) -> Result<Value, String> {
    const LIMIT: u64 = 64 * 1024 * 1024;
    let OldInstaller { mut profile, jar_entry, jar_name, jar_path } = old;
    let libraries = safe_join(stage, "libraries")?;
    let path = safe_join(&libraries, &jar_path)?;
    let input = fs::File::open(jar).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(input).map_err(|e| e.to_string())?;
    let entry = archive.by_name(&jar_entry).map_err(|e| format!("安装器缺少 {jar_entry}：{e}"))?;
    fs::create_dir_all(path.parent().ok_or("依赖路径无效")?).map_err(|e| e.to_string())?;
    let mut output = fs::File::create_new(&path).map_err(|e| e.to_string())?;
    if std::io::copy(&mut entry.take(LIMIT + 1), &mut output).map_err(|e| e.to_string())? > LIMIT {
        return Err("安装器产物超出大小或数量限制".into());
    }
    drop(output);
    let artifact = generated_artifact(&path, &libraries)?;
    for library in profile["libraries"].as_array_mut().ok_or(OLD_INSTALLER_INVALID)? {
        if library["name"].as_str() == Some(&jar_name) {
            if let Some(declared) = library.get("sha1") {
                let hash = artifact["sha1"].as_str().ok_or(OLD_INSTALLER_INVALID)?;
                if !declared.as_str().is_some_and(|sha1| sha1.eq_ignore_ascii_case(hash)) {
                    return Err(OLD_INSTALLER_INVALID.into());
                }
            }
            set_library_artifact(library, artifact.clone())?;
        }
    }
    profile["launcherMetadata"]["installer"] = jar.file_name().unwrap_or_default().to_string_lossy().into();
    Ok(profile)
}

pub(crate) async fn finish_old_installer(
    state: &LauncherState,
    stage: &Path,
    root: &Path,
    mut profile: Value,
    progress: &LibraryProgress<'_>,
) -> Result<String, String> {
    let verified = prepare_loader_profiles(state, root, Some(stage), &mut profile, progress).await?;
    commit_staged_libraries(state, stage, root, &profile, verified, &[]).await
}

pub(crate) fn loader_stage(state: &LauncherState, loader: &str) -> Result<crate::staging::StagingDirectory, String> {
    crate::staging::StagingDirectory::create(safe_join(
        &state.data_dir,
        &format!("installers/staging/{loader}-{}", uuid::Uuid::new_v4()),
    )?)
}

pub(crate) fn is_old_forge_installer(loader: &str, installer: &Value) -> bool {
    loader == "forge" && installer.get("install").is_some()
}

pub(crate) async fn heavyweight_loader(
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    game_version: &str,
    version: &str,
    root: &Path,
    base: &Value,
) -> Result<String, String> {
    let jar = installer_jar(state, loader, game_version, version).await?;
    let installer = read_zip_json(&jar, "install_profile.json")?;
    if is_old_forge_installer(loader, &installer) {
        let old = old_installer_profile(&installer, game_version, version)?;
        check_declared_loader_destination(root, &old.profile)?;
        let stage = loader_stage(state, loader)?;
        let profile = stage_old_installer(&jar, stage.path(), old)?;
        state.control.checkpoint().await?;
        return finish_old_installer(state, stage.path(), root, profile, &library_progress(app, state)).await;
    }
    if installer["minecraft"].as_str() != Some(game_version) {
        return Err("官方安装器的 Minecraft 依赖与请求版本不一致".into());
    }
    let json_name = installer["json"].as_str().unwrap_or("version.json");
    let expected_profile = read_zip_json(&jar, json_name)?;
    validate_profile(&expected_profile, game_version)?;
    let expected_id = expected_profile["id"]
        .as_str()
        .ok_or("官方安装器缺少版本 ID")?;
    check_declared_loader_destination(root, &expected_profile)?;
    let stage = loader_stage(state, loader)?;
    let stage = stage.path();
    let base_json = safe_join(
        stage,
        &format!("versions/{game_version}/{game_version}.json"),
    )?;
    stage_verified_base_profile(state, root, game_version, &base_json).await?;
    fs::copy(
        crate::game_libraries::prepared_client_jar(base, root, game_version)?,
        safe_join(
            stage,
            &format!("versions/{game_version}/{game_version}.jar"),
        )?,
    )
    .map_err(|e| e.to_string())?;
    fs::write(stage.join("launcher_profiles.json"), b"{\"profiles\":{}}")
        .map_err(|e| e.to_string())?;
    let java =
        crate::java_runtimes::select_or_install_java(state, app, &state.snapshot()?.config, base, crate::java_runtimes::JavaUse::Installer).await?;
    crate::launcher_log::log(
        app,
        state,
        "info",
        format!(
            "在独立暂存目录运行 {loader} 官方安装器：{}",
            stage.display()
        ),
    );
    crate::launcher_log::progress(
        app,
        state,
        expected_id,
        "loader-installer",
        0,
        1,
        0,
        0,
        "运行官方安装器及其客户端后处理",
    );
    preseed_installer_libraries(state, stage, &installer).await?;
    run_installer(state, app, Path::new(&java.path), &jar, stage, loader).await?;
    let metadata = json!({
        "loader":loader,"loaderVersion":version,"officialVanillaBase":game_version,
        "installer":jar.file_name().unwrap_or_default().to_string_lossy()
    });
    finish_official_installer(state, stage, root, &installer, &expected_profile, metadata, &library_progress(app, state)).await
}

pub(crate) fn installer_library_path(libraries: &Path, library: &Value) -> Result<PathBuf, String> {
    let relative = match library["downloads"]["artifact"]["path"].as_str() {
        Some(path) => path.to_owned(),
        None => crate::game_libraries::maven_path(library["name"].as_str().ok_or("依赖库缺少名称")?)?,
    };
    safe_join(libraries, &relative)
}

pub(crate) fn library_has_download(library: &Value) -> bool {
    let artifact = &library["downloads"]["artifact"];
    if artifact["url"].as_str().is_some_and(|url| !url.is_empty()) {
        return true;
    }
    // Hashed artifacts use only their own URL. Legacy Maven entries default to Mojang.
    !artifact["sha1"].as_str().is_some_and(crate::sources::valid_sha1)
        && library["url"].as_str().is_none_or(|base| !base.is_empty())
}

pub(crate) fn processor_value<'a>(installer: &'a Value, value: &'a str) -> Option<&'a str> {
    match value.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        Some(key) => installer["data"][key]["client"].as_str(),
        None => Some(value),
    }
}

pub(crate) fn verify_installer_outputs(stage: &Path, installer: &Value, profile: &Value, expected: &Value) -> Result<(), String> {
    let libraries = safe_join(stage, "libraries")?;
    let incomplete = crate::errors::LOADER_INSTALLER_INCOMPLETE;
    let require = |path: &Path| {
        if fs::metadata(path).is_ok_and(|file| file.is_file() && file.len() > 0) {
            Ok(())
        } else {
            Err(incomplete.to_owned())
        }
    };
    // Preparation can fetch ordinary and native libraries independently.
    let embedded = (profile["libraries"] != expected["libraries"]).then_some(expected);
    for source in std::iter::once(profile).chain(embedded) {
        for library in source["libraries"].as_array().into_iter().flatten() {
            if !crate::merged_profile::rules_allow(library.get("rules")) {
                continue;
            }
            if !crate::game_libraries::native_only(library) {
                let path = installer_library_path(&libraries, library)?;
                if !library_has_download(library) {
                    require(&path)?;
                }
            }
            if let Some(native) = crate::game_libraries::native_classifier(library)? {
                if native["url"].as_str().is_none_or(str::is_empty) {
                    let path = native["path"].as_str().ok_or(incomplete)?;
                    require(&safe_join(&libraries, path)?)?;
                }
                crate::verified_downloads::download_from(native, &libraries, None)?;
            }
        }
    }

    for processor in installer["processors"].as_array().into_iter().flatten() {
        if processor["sides"].as_array().is_some_and(|sides| !sides.is_empty() && !sides.iter().any(|side| side == "client")) {
            continue;
        }
        // Processors without an outputs hash map still name destinations in their arguments.
        let declared = processor["outputs"].as_object().into_iter().flatten()
            .map(|(output, hash)| (output.as_str(), hash.as_str()));
        let arguments = processor["args"].as_array().into_iter().flat_map(|args| args.windows(2))
            .filter(|pair| matches!(pair[0].as_str(), Some("--output" | "--slim" | "--extra")))
            .filter_map(|pair| pair[1].as_str().map(|output| (output, None)));
        for (output, hash) in declared.chain(arguments) {
            let value = processor_value(installer, output).ok_or(incomplete)?;
            let value = value.replace("{SIDE}", "client").replace('\\', "/");
            let path = if let Some(name) = value.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                safe_join(&libraries, &crate::game_libraries::maven_path(name)?)?
            } else if let Some(relative) = value.strip_prefix("{LIBRARY_DIR}/") {
                safe_join(&libraries, relative)?
            } else {
                safe_join(stage, value.strip_prefix("{ROOT}/").unwrap_or(&value))?
            };
            require(&path)?;
            if let Some(hash) = hash.and_then(|value| processor_value(installer, value)) {
                let hash = hash.trim_matches(['\'', '"']);
                if crate::sources::valid_sha1(hash) && !sha1_file(&path).map_err(|_| incomplete)?.eq_ignore_ascii_case(hash) {
                    return Err(incomplete.into());
                }
            }
        }
    }
    Ok(())
}

pub(crate) async fn finish_official_installer(
    state: &LauncherState,
    stage: &Path,
    root: &Path,
    installer: &Value,
    expected_profile: &Value,
    metadata: Value,
    progress: &LibraryProgress<'_>,
) -> Result<String, String> {
    let expected_id = expected_profile["id"].as_str().ok_or("官方安装器缺少版本 ID")?;
    let game_version = expected_profile["inheritsFrom"].as_str().ok_or("加载器 profile 的原版依赖与所选版本不一致")?;
    let output = safe_join(
        stage,
        &format!("versions/{expected_id}/{expected_id}.json"),
    )?;
    let incomplete = crate::errors::LOADER_INSTALLER_INCOMPLETE;
    let mut profile = crate::sources::parse_json(&fs::read(output).map_err(|_| incomplete)?)
        .map_err(|_| incomplete)?;
    validate_profile(&profile, game_version).map_err(|_| incomplete)?;
    if profile["id"].as_str() != Some(expected_id) {
        return Err(incomplete.into());
    }
    verify_installer_outputs(stage, installer, &profile, expected_profile)?;
    profile["launcherMetadata"] = metadata;
    let verified = prepare_loader_profiles(state, root, Some(stage), &mut profile, progress).await?;
    commit_staged_libraries(state, stage, root, &profile, verified, &[installer, expected_profile]).await
}
