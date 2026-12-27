//! Starting a game: its arguments, natives and class path, then the process.

use crate::{
    game_libraries::{classpath_artifact, maven_path, native_classifier, native_download, prepared_client_jar},
    instance_paths::{game_directory, target_instance},
    java_runtimes::{java_constraint, name_java_pin_source, select_or_install_java_constrained, validate_java_heap},
    jvm_arguments::custom_jvm_arguments,
    launcher_log::{graphics_backend_line, log, log_optional, progress_optional},
    merged_profile::rules_allow,
    minecraft::{InstallCompletion, install_with_config, report_install_complete},
    models::{Config, Instance, JavaRuntime, LaunchResult, Persisted},
    quick_play::launch_issue_is_repairable,
    sources::{identity_url, parse_json, valid_sha1},
    state::LauncherState,
    storage::{process_path_text, safe_join, to_process_path, validate_id},
    verified_downloads::{DownloadPolicy, download_from, ensure_download_with_policy, part_store_for},
};
use serde_json::Value;
use sha1::Sha1;
use sha2::Digest;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Stdio, sync::Arc, time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::io::BufReader;

pub(crate) fn java_path_variables(game_dir: &Path, assets: &Path, game_assets: &Path, natives: &Path, libraries: &Path) -> Result<Vec<(String, String)>, String> {
    [
        ("game_directory", game_dir),
        ("assets_root", assets),
        ("game_assets", game_assets),
        ("natives_directory", natives),
        ("library_directory", libraries),
    ].into_iter().map(|(key, path)| Ok((key.into(), process_path_text(path)?))).collect()
}

pub(crate) fn javaagent_argument(injector: &Path, server: &str) -> Result<String, String> {
    Ok(format!("-javaagent:{}={server}", process_path_text(injector)?))
}

#[cfg(all(test, windows))]
#[test]
fn r4_generated_javaagent_game_dir_and_natives_are_not_verbatim() {
    let game = Path::new(r"\\?\D:\Instance Space\game");
    let libs = Path::new(r"\\?\UNC\server\share\libraries");
    let fields: HashMap<_, _> = java_path_variables(
        game, &game.join("assets"), &game.join("legacy-assets"), &game.join("natives"), libs,
    ).unwrap().into_iter().collect();
    let args = read_arguments(&serde_json::json!(["--gameDir", "${game_directory}", "-Djava.library.path=${natives_directory}"]), &fields).unwrap();
    assert_eq!(args, ["--gameDir", r"D:\Instance Space\game", r"-Djava.library.path=D:\Instance Space\game\natives"]);
    assert_eq!(fields["library_directory"], r"\\server\share\libraries");
    assert!(fields.values().all(|path| !path.contains(r"\\?\")));
    assert_eq!(
        javaagent_argument(Path::new(r"\\?\D:\Launcher Profile\injector.jar"), "https://auth.invalid").unwrap(),
        r"-javaagent:D:\Launcher Profile\injector.jar=https://auth.invalid",
    );
}

/// Native libraries that no start used for this long are removed.
pub(crate) const UNUSED_NATIVES: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Unpacks the native libraries where the last start with the same libraries left them.
///
/// `lwjgl.dll` in LWJGL 3.1.6 through 3.3.4 can crash when a thread ends while Windows
/// still loads the file, and a virus scanner makes that time long for a file it has not
/// seen before. With a new folder for every start, about 4 in 100 starts of a test pack
/// crashed on such a PC; with the same folder, under 1 in 100 did. The threads that ended
/// there were a mod's (log readers of a helper process). A folder that cannot be used, or
/// a file that another game holds and that differs, gives this start a folder of its own.
pub(crate) fn prepare_natives(
    metadata: &Value,
    root: &Path,
    scratch: &crate::process_output::LaunchScratch,
) -> Result<PathBuf, String> {
    let kept = native_set(metadata, root).and_then(|(set, mut known)| {
        let folder = scratch.beside(&format!("natives-{set}"))?;
        known.extend(extract_natives(metadata, root, &folder)?);
        // Another game of this folder may hold any file in it.
        if scratch.alone() {
            tidy_natives(&folder, &known);
        }
        let _ = crate::staging::set_directory_time(&folder, std::time::SystemTime::now());
        Ok(folder)
    });
    match kept {
        Ok(folder) => Ok(folder),
        Err(error) => {
            eprintln!("[voxelight/natives] the kept libraries cannot be used: {error}");
            let natives = scratch.natives()?;
            extract_natives(metadata, root, &natives)?;
            Ok(natives)
        }
    }
}

/// What tells one set of native libraries from another, and the names of the files that
/// the game unpacks itself from libraries such as `lwjgl-3.3.1-natives-windows.jar`.
pub(crate) fn native_set(metadata: &Value, root: &Path) -> Result<(uuid::Uuid, HashSet<String>), String> {
    let libraries = safe_join(root, "libraries")?;
    let mut hash = sha2::Sha256::new();
    let mut known = HashSet::new();
    for library in metadata["libraries"].as_array().ok_or("依赖列表无效")? {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        let name = library["name"].as_str().unwrap_or_default();
        if let Some(entry) = native_classifier(library)? {
            hash.update(format!("{name}\0{}\0", entry["sha1"].as_str().unwrap_or_default()));
            continue;
        }
        let artifact = &library["downloads"]["artifact"];
        let Some(path) = artifact["path"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| maven_path(name).ok())
            .filter(|path| path.contains("natives-windows") || name.contains(":natives-windows"))
        else {
            continue;
        };
        hash.update(format!("{name}\0{}\0", artifact["sha1"].as_str().unwrap_or_default()));
        let archive = safe_join(&libraries, &path)
            .ok()
            .and_then(|path| fs::File::open(path).ok())
            .and_then(|file| zip::ZipArchive::new(file).ok());
        for entry in archive.iter().flat_map(|archive| archive.file_names()).flatten() {
            if let Some(file) = entry.rsplit('/').next().filter(|file| !file.is_empty()) {
                known.insert(file.to_lowercase());
            }
        }
    }
    let digest = hash.finalize();
    let set = uuid::Uuid::from_slice(&digest[..16]).map_err(|error| error.to_string())?;
    Ok((set, known))
}

/// Removes what earlier games left in the kept folder, and the libraries that no start
/// used for a month.
pub(crate) fn tidy_natives(folder: &Path, known: &HashSet<String>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if known.contains(&entry.file_name().to_string_lossy().to_lowercase()) {
            continue;
        }
        let path = entry.path();
        let _ = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&path),
            _ => fs::remove_file(&path),
        };
    }
    let Some(scratch) = folder.parent() else {
        return;
    };
    for entry in fs::read_dir(scratch).into_iter().flatten().flatten() {
        let path = entry.path();
        let named = entry
            .file_name()
            .to_str()
            .is_some_and(|name| crate::staging::stage_token(name, "natives-").is_some());
        let unused = fs::symlink_metadata(&path).is_ok_and(|metadata| {
            metadata.is_dir()
                && metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.elapsed().ok())
                    .is_some_and(|age| age > UNUSED_NATIVES)
        });
        if named && unused && path != folder {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

/// Unpacks the native libraries into `natives` and returns the names it holds them under.
/// A file that is already there with the same content is left as it is.
pub(crate) fn extract_natives(metadata: &Value, root: &Path, natives: &Path) -> Result<HashSet<String>, String> {
    use std::io::Read;
    let native_libraries = metadata["libraries"].as_array().ok_or("依赖列表无效")?;
    fs::create_dir_all(natives).map_err(|e| e.to_string())?;
    let libraries = safe_join(root, "libraries")?;
    let mut expanded = 0u64;
    let mut names = HashSet::new();
    for library in native_libraries {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        let Some(file) = native_download(library, &libraries)? else {
            continue;
        };
        let input = fs::File::open(file.path).map_err(|e| e.to_string())?;
        let mut archive =
            zip::ZipArchive::new(input).map_err(|e| format!("原生依赖 ZIP 无效：{e}"))?;
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.into_owned();
            if entry.is_dir() || name.starts_with("META-INF/") {
                continue;
            }
            if library["extract"]["exclude"]
                .as_array()
                .is_some_and(|excludes| {
                    excludes
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|prefix| name.starts_with(prefix))
                })
            {
                continue;
            }
            // A native jar cannot create links, overwrite anything outside this fresh directory,
            // or expand to an unreasonable size.
            if entry
                .unix_mode()
                .is_some_and(|mode| mode & 0o170000 == 0o120000)
            {
                return Err("原生依赖包含不允许的符号链接".into());
            }
            expanded = expanded
                .checked_add(entry.size())
                .ok_or("ZIP 解压大小溢出")?;
            if expanded > 512 * 1024 * 1024 || entry.size() > 128 * 1024 * 1024 {
                return Err("原生依赖解压超出大小限制".into());
            }
            let path = safe_join(natives, &name)?;
            let size = entry.size();
            let mut bytes = Vec::new();
            (&mut entry)
                .take(size + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 != size {
                return Err("原生依赖的大小与记录不符".into());
            }
            if let Some(first) = name.split('/').next() {
                names.insert(first.to_lowercase());
            }
            // Writing a file again makes it new to a virus scanner: see prepare_natives.
            let same = fs::metadata(&path).is_ok_and(|metadata| metadata.len() == size)
                && fs::read(&path).is_ok_and(|current| current == bytes);
            if same {
                continue;
            }
            fs::create_dir_all(path.parent().ok_or("解压路径无效")?).map_err(|e| e.to_string())?;
            // A game that runs from the same folder never sees half a file.
            let part = safe_join(natives, &format!("{}.part", uuid::Uuid::new_v4()))?;
            let written = fs::write(&part, &bytes)
                .and_then(|()| crate::storage::retry_transient_io(|| fs::rename(&part, &path)));
            if let Err(error) = written {
                let _ = fs::remove_file(&part);
                return Err(error.to_string());
            }
        }
    }
    Ok(names)
}

pub(crate) fn expand(text: &str, variables: &HashMap<String, String>) -> Result<String, String> {
    let unsupported = || format!("此版本的启动参数包含尚未支持的变量：{text}");
    let mut result = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((prefix, placeholder)) = rest.split_once("${") {
        let (key, tail) = placeholder.split_once('}').ok_or_else(unsupported)?;
        result.push_str(prefix);
        result.push_str(variables.get(key).ok_or_else(unsupported)?);
        rest = tail;
    }
    result.push_str(rest);
    Ok(result)
}

pub(crate) fn read_arguments(
    values: &Value,
    variables: &HashMap<String, String>,
) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for argument in values.as_array().ok_or("启动参数列表无效")? {
        if let Some(text) = argument.as_str() {
            result.push(expand(text, variables)?);
        } else if rules_allow(argument.get("rules")) {
            match &argument["value"] {
                Value::String(text) => result.push(expand(text, variables)?),
                Value::Array(values) => {
                    for text in values {
                        result.push(expand(text.as_str().ok_or("启动参数类型无效")?, variables)?);
                    }
                }
                _ => return Err("条件启动参数无效".into()),
            }
        }
    }
    Ok(result)
}

pub(crate) fn build_classpath(metadata: &Value, root: &Path, id: &str) -> Result<String, String> {
    let libraries = safe_join(root, "libraries")?;
    let mut paths = Vec::new();
    for library in metadata["libraries"].as_array().ok_or("依赖列表无效")? {
        if !rules_allow(library.get("rules")) {
            continue;
        }
        if let Some(path) = classpath_artifact(library, &libraries)? {
            if !path.is_file() {
                return Err(format!("依赖库缺失：{}", path.display()));
            }
            // Older profiles list a JAR again for its natives.
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths.push(prepared_client_jar(metadata, root, id)?);
    let entries = paths.iter().map(|p| process_path_text(p)).collect::<Result<Vec<_>, _>>()?;
    if let Some(path) = entries.iter().find(|path| path.contains(';')) {
        return Err(format!("{}{path}", crate::errors::CLASSPATH_SEPARATOR_PREFIX));
    }
    Ok(entries.join(";"))
}

pub(crate) fn materialize_legacy_assets(
    metadata: &Value,
    root: &Path,
    game_dir: &Path,
) -> Result<PathBuf, String> {
    fn digest(path: &Path, limit: u64) -> Result<String, String> {
        use std::io::Read;
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut hash = Sha1::new();
        std::io::copy(&mut file.take(limit), &mut hash).map_err(|e| e.to_string())?;
        Ok(format!("{:x}", hash.finalize()))
    }

    let Some(id) = metadata["assetIndex"]["id"].as_str() else {
        return safe_join(root, "assets");
    };
    validate_id(id)?;
    let index = parse_json(
        &fs::read(safe_join(root, &format!("assets/indexes/{id}.json"))?)
            .map_err(|e| e.to_string())?,
    )?;
    let virtual_assets = index["virtual"].as_bool().unwrap_or(false);
    let map_resources = index["map_to_resources"].as_bool().unwrap_or(false);
    let directory = safe_join(root, &format!("assets/virtual/{id}"))?;
    if virtual_assets || map_resources {
        for (name, object) in index["objects"].as_object().ok_or("资源索引无效")? {
            let hash = object["hash"]
                .as_str()
                .filter(|s| valid_sha1(s))
                .ok_or("资源哈希无效")?
                .to_ascii_lowercase();
            let source = safe_join(root, &format!("assets/objects/{}/{hash}", &hash[..2]))?;
            let size = match object["size"].as_u64() {
                Some(size) => size,
                None => fs::metadata(&source).map_err(|e| e.to_string())?.len(),
            };
            for (enabled, resource) in [(virtual_assets, false), (map_resources, true)] {
                if !enabled {
                    continue;
                }
                let target = if resource {
                    safe_join(&safe_join(game_dir, "resources")?, name)?
                } else {
                    safe_join(&directory, name)?
                };
                let exists = target.try_exists().map_err(|e| e.to_string())?;
                if exists {
                    let len = fs::metadata(&target).map_err(|e| e.to_string())?.len();
                    if resource && len >= size {
                        continue;
                    }
                    if len == size && digest(&target, u64::MAX)? == hash {
                        continue;
                    }
                }
                let parent = target.parent().ok_or("资源路径无效")?;
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                let temp = parent.join(format!(".launcher-{}.part", uuid::Uuid::new_v4()));
                let part = crate::download_io::DownloadPart::create(temp.clone()).map_err(|e| e.to_string())?;
                let copied = fs::copy(&source, &temp).map_err(|e| e.to_string())?;
                if copied != size || digest(&temp, u64::MAX)? != hash {
                    return Err("SHA-1 或文件大小校验失败".into());
                }
                if resource && exists {
                    // An interrupted copy is a strict prefix. Other resources belong to the user.
                    let len = fs::metadata(&target).map_err(|e| e.to_string())?.len();
                    if len >= size || digest(&target, u64::MAX)? != digest(&temp, len)? {
                        continue;
                    }
                }
                if exists { part.publish(&target) } else { part.publish_new(&target) }
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(if virtual_assets {
        directory
    } else {
        safe_join(root, "assets")?
    })
}

pub(crate) async fn with_launch_preparation<T, F>(
    state: &LauncherState,
    task_id: &str,
    id: &str,
    instance_id: Option<&str>,
    prepare: impl FnOnce(Persisted) -> F,
) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    validate_id(id)?;
    state.control.claim_launch(task_id, id, instance_id)?;
    let _guard = state
        .control
        .wait_for_turn(&state.operation, task_id)
        .await?;
    if !state.control.activate(task_id) {
        return Err(crate::downloads::CANCELLED.into());
    }

    let result = async {
        let snapshot = state.snapshot()?;
        let instance = target_instance(&snapshot, id, instance_id)?;
        if let Some(row) = instance {
            let folder = if row.game_folder.is_empty() { &snapshot.config.game_directory } else { &row.game_folder };
            if crate::instance_records::game_folder_missing(folder) {
                return Err(format!("{}{}", crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX, crate::errors::GAME_FOLDER_DRIVE_MISSING));
            }
        }
        let instance_id = instance.map(|row| row.id.as_str());
        if let Some(reason) = instance
            .and_then(|value| value.issue.as_deref())
            .filter(|reason| !launch_issue_is_repairable(reason))
        {
            return Err(format!(
                "{}{reason}",
                crate::errors::INSTANCE_LAUNCH_BLOCKED_PREFIX
            ));
        }
        let directory = game_directory(&snapshot.config, id, instance)?;
        state.games.require_directory_stopped(&directory, instance_id, true)?;
        // A launch writes the launch time and changes the files that an
        // unfinished restore or pack update still has to check.
        if let Some(id) = instance_id {
            crate::instance_guards::require_no_pending_restore(state, id)?;
        } else {
            crate::instance_guards::require_version_available(state, Path::new(&snapshot.config.game_directory), id)?;
        }
        crate::resource_transactions::require_launch_ready(&directory)?;

        state.control.checkpoint().await?;
        prepare(snapshot).await
    }
    .await;
    if state.control.finish(task_id, result.as_ref().err().map(String::as_str)) {
        return Err(crate::downloads::CANCELLED.into());
    }
    result
}

pub async fn launch(
    state: Arc<LauncherState>,
    app: AppHandle,
    task_id: String,
    id: String,
    instance_id: Option<String>,
    account_id: Option<String>,
    server_address: Option<String>,
    world_folder: Option<String>,
    world_snapshot: Option<String>,
    graphics_retry: bool,
) -> Result<LaunchResult, String> {
    let shared = state.clone();
    let target = id.clone();
    let requested_instance = instance_id.clone();
    let requested_task = task_id.clone();
    with_launch_preparation(
        &state,
        &requested_task,
        &target,
        requested_instance.as_deref(),
        move |snapshot| {
            launch_prepared(
                shared,
                app,
                task_id,
                id,
                instance_id,
                account_id,
                server_address,
                world_folder,
                world_snapshot,
                graphics_retry,
                snapshot,
            )
        },
    )
    .await
}

/// Stop the launch wait immediately. The check can cancel validation itself
/// while finishing any token rotation already in progress.
pub(crate) async fn cancellable_account_check<T: Send + 'static, F>(
    control: &crate::downloads::DownloadControl,
    check: impl FnOnce(crate::downloads::TaskCancellation) -> F,
) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>> + Send + 'static,
{
    let check = tauri::async_runtime::spawn(check(control.task_cancellation()));
    let result = control.during_cancellable_io(check).await?;
    control.checkpoint().await?;
    result.map_err(|error| error.to_string())?
}

/// The game's proxy flags: the instance's game proxy mode wins over the global
/// one. Built from the saved settings only; credentials are never passed to Java.
pub(crate) fn launch_proxy_args(config: &Config, instance: Option<&Instance>, custom: &[String]) -> Result<Vec<String>, String> {
    let game_proxy_mode = instance
        .and_then(|value| value.game_proxy_mode.as_deref())
        .unwrap_or(&config.game_proxy_mode);
    crate::network::Settings::from_config(config)
        .and_then(|settings| settings.game_args(game_proxy_mode, custom))
        .map_err(|error| error.code().to_owned())
}

/// The launcher-controlled JVM options that come before the version's own
/// arguments: heap, encoding, managed proxy flags, the user's custom options
/// (never heap, main class, classpath or response files) and the temp folder.
pub(crate) fn launcher_jvm_options(
    memory: Vec<String>,
    managed_proxy_args: Vec<String>,
    custom: &[String],
    java_temp: impl FnOnce() -> Result<String, String>,
) -> Result<Vec<String>, String> {
    let mut arguments = memory;
    arguments.push("-Dfile.encoding=UTF-8".into());
    arguments.extend(managed_proxy_args);
    for argument in custom {
        if crate::memory::is_memory_argument(argument) {
            continue;
        }
        arguments.push(argument.clone());
    }
    if !custom
        .iter()
        .any(|argument| argument.starts_with("-Djava.io.tmpdir="))
    {
        arguments.push(format!("-Djava.io.tmpdir={}", java_temp()?));
    }
    Ok(arguments)
}

pub(crate) fn legacy_session(access_token: &str, player_uuid: &str) -> String {
    format!("token:{access_token}:{}", player_uuid.replace('-', ""))
}

pub(crate) fn metadata_jvm_arguments(
    metadata: &Value,
    variables: &HashMap<String, String>,
    natives: &Path,
    classpath: &str,
) -> Result<Vec<String>, String> {
    if let Some(values) = metadata["arguments"].get("jvm") {
        // Only these substitutions may be persisted in the Java response file.
        let mut jvm = HashMap::new();
        for key in [
            "auth_player_name", "auth_uuid", "user_type", "version_name", "version_type",
            "assets_index_name", "launcher_name", "launcher_version", "classpath_separator",
            "classpath", "game_directory", "assets_root", "game_assets", "natives_directory",
            "library_directory",
        ] {
            if let Some(value) = variables.get(key) {
                jvm.insert(key.to_owned(), value.clone());
            }
        }
        let mut arguments = read_arguments(values, &jvm)?;
        arguments.retain(|arg| !crate::memory::is_memory_argument(arg));
        Ok(arguments)
    } else {
        Ok(vec![
            format!("-Djava.library.path={}", process_path_text(natives)?),
            "-cp".into(),
            classpath.to_owned(),
        ])
    }
}

pub(crate) async fn logging_argument(
    state: &LauncherState,
    root: &Path,
    logging_source: Option<&str>,
    metadata: &Value,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<Option<String>, String> {
    // Log4j config is part of official metadata and must be verified before passing to Java.
    if let Some(file) = metadata["logging"]["client"].get("file") {
        let file_id = file["id"].as_str().ok_or("日志配置缺少文件名")?;
        validate_id(file_id)?;
        let download = download_from(file, root, Some(&format!("assets/log_configs/{file_id}")))?;
        let source = logging_source.ok_or("日志配置缺少下载源")?;
        ensure_download_with_policy(
            state.client(),
            state.mirror_client().map(Some),
            &download,
            source,
            DownloadPolicy::Foreground(&state.control),
            resolver,
            Some(&state.data_dir),
            false,
            part_store_for(state, &download).as_ref(),
        )
        .await?;
        let template = metadata["logging"]["client"]["argument"]
            .as_str()
            .ok_or("日志配置参数缺失")?;
        let paths = HashMap::from([("path".into(), process_path_text(&download.path)?)]);
        return expand(template, &paths).map(Some);
    }
    Ok(None)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn append_version_launch_arguments(
    config: &Config,
    logging: Option<String>,
    metadata: &Value,
    variables: &HashMap<String, String>,
    natives: &Path,
    classpath: &str,
    authlib: Option<(&Path, &str)>,
    target: Option<&crate::quick_play::Target>,
    arguments: &mut Vec<String>,
) -> Result<usize, String> {
    arguments.extend(metadata_jvm_arguments(
        metadata, variables, natives, classpath,
    )?);
    arguments.extend(logging);
    if let Some((injector, server)) = authlib {
        arguments.push(javaagent_argument(injector, server)?);
        arguments.push("-Dauthlibinjector.side=client".into());
    }
    let jvm_argument_count = arguments.len();
    arguments.push(metadata["mainClass"].as_str().ok_or("启动主类缺失")?.into());
    if let Some(legacy) = metadata["_launcherLegacyGameArguments"].as_str() {
        for argument in shell_words::split(legacy).map_err(|e| e.to_string())? {
            arguments.push(expand(&argument, variables)?);
        }
    } else if let Some(values) = metadata["arguments"].get("game") {
        arguments.extend(read_arguments(values, variables)?);
    } else {
        let legacy = metadata["minecraftArguments"]
            .as_str()
            .ok_or("版本不含游戏启动参数")?;
        for argument in shell_words::split(legacy).map_err(|e| e.to_string())? {
            arguments.push(expand(&argument, variables)?);
        }
    }
    // Clients that expose the version type in the debug overlay may also
    // show it on the title screen. Preserve the actual version and loader.
    let game = &mut arguments[jvm_argument_count + 1..];
    if let Some(index) = game.iter().position(|arg| arg == "--versionType") {
        if let Some(label) = game.get_mut(index + 1) {
            if label == "release" || label.is_empty() {
                *label = "Voxelight".into();
            } else if !label.starts_with('-') && !label.contains("Voxelight") {
                label.push_str(" / Voxelight");
            }
        }
    }
    arguments.extend([
        "--width".into(),
        config.screen_width.clamp(320, 16384).to_string(),
        "--height".into(),
        config.screen_height.clamp(240, 16384).to_string(),
    ]);
    if let Some(target) = target {
        target.append(arguments, jvm_argument_count + 1, metadata, variables)?;
    }
    Ok(jvm_argument_count)
}

/// Java's response file text for the JVM options (one quoted option per line).
pub(crate) fn jvm_response_file(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|arg| format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\"")))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) async fn prepare_launch_install_and_java<'a>(
    state: &LauncherState,
    app: Option<&AppHandle>,
    id: &str,
    config: &Config,
    instance: Option<&'a crate::models::Instance>,
    resolver: &(dyn Fn(&str) -> String + Sync),
) -> Result<(Value, JavaRuntime, Option<&'a str>, InstallCompletion), String> {
    let (_, metadata, completion) =
        install_with_config(state, app, id, config, false, resolver).await?;
    let loader = instance
        .map(|instance| instance.loader.as_str())
        .filter(|loader| matches!(*loader, "forge" | "neoforge" | "fabric" | "quilt"))
        .or_else(|| crate::version_context::detect_loader(&metadata));
    let instance_pin = instance.is_some_and(|row| {
        row.java_path
            .as_deref()
            .is_some_and(|path| !path.trim().is_empty())
    });
    let constraint = java_constraint(&metadata, loader);
    // A pinned or locally installed runtime never emits a java-runtime download.
    progress_optional(app, state, id, "java-check", 0, 0, 0, 0, "检查 Java 版本和路径");
    let java = select_or_install_java_constrained(state, app, config, &metadata, constraint, resolver, false)
        .await
        .map_err(|error| name_java_pin_source(error, instance_pin))?;
    Ok((metadata, java, loader, completion))
}

// Keep slow storage work before final validation, while the task is cancellable.
pub(crate) fn checked_reservation<T>(
    state: &LauncherState,
    game_id: &str,
    start: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    #[cfg(windows)]
    {
        let root = safe_join(&state.data_dir, "running-games")?;
        let pending = crate::processes::spawn_reservation::reserve(&root, game_id)
            .map_err(|error| format!("{}{error}", crate::errors::GAME_RECORD_FAILED_PREFIX))?;
        crate::test_points::at(&root, "game-reserved");
        start().inspect_err(|_| crate::processes::spawn_reservation::clear(&pending))
    }
    #[cfg(not(windows))]
    {
        let _ = (state, game_id);
        start()
    }
}

pub(crate) async fn launch_prepared(
    state: Arc<LauncherState>,
    app: AppHandle,
    task_id: String,
    id: String,
    instance_id: Option<String>,
    account_id: Option<String>,
    server_address: Option<String>,
    world_folder: Option<String>,
    world_snapshot: Option<String>,
    graphics_retry: bool,
    snapshot: Persisted,
) -> Result<LaunchResult, String> {
    let account = snapshot
        .accounts
        .iter()
        .find(|account| {
            account_id
                .as_ref()
                .map(|id| id == &account.id)
                .unwrap_or(account.is_selected)
        })
        .ok_or("请先添加并选择一个账号")?
        .clone();
    let instance = target_instance(&snapshot, &id, instance_id.as_deref())?;
    let mut config = snapshot.config.clone();
    if let Some(instance) = instance {
        // The heap comes from memory::launch_heap, not config.max_memory_mb.
        if let Some(java) = instance.java_path.as_ref() {
            config.java_path = java.clone();
        }
        if let Some(jvm) = instance.jvm_arguments.as_ref() {
            config.jvm_arguments = jvm.clone();
        }
        if let Some(width) = instance.screen_width {
            config.screen_width = width;
        }
        if let Some(height) = instance.screen_height {
            config.screen_height = height;
        }
    }
    // A version-folder instance reads versions, libraries and assets from its
    // own game folder, not from whichever folder happens to be active.
    if let Some(folder) = instance
        .map(|instance| instance.game_folder.as_str())
        .filter(|folder| !folder.trim().is_empty())
    {
        config.game_directory = folder.to_owned();
        config.normalize_game_folders();
    }
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let custom = custom_jvm_arguments(&config.jvm_arguments)?;
    let managed_proxy_args = launch_proxy_args(&config, instance, &custom)?;
    let game_dir = game_directory(&config, &id, instance)?;
    let target = crate::quick_play::resolve(
        &state, &snapshot, &id, instance, &game_dir, server_address, world_folder, world_snapshot,
    )?;
    let (metadata, java, loader, completion) =
        prepare_launch_install_and_java(&state, Some(&app), &id, &config, instance, &identity_url)
            .await?;
    if let Some(target) = &target {
        target.verify_client(&metadata, &root, &id)?;
    }
    progress_optional(Some(&app), &state, &id, "natives", 0, 0, 0, 0, "准备原生库和游戏运行环境");
    fs::create_dir_all(&game_dir).map_err(|e| e.to_string())?;
    let mut launch_scratch = crate::process_output::LaunchScratch::create(&game_dir)?;
    let natives = prepare_natives(&metadata, &root, &launch_scratch)?;
    let game_assets = materialize_legacy_assets(&metadata, &root, &game_dir)?;
    let classpath = build_classpath(&metadata, &root, &id)?;
    let assets = safe_join(&root, "assets")?;
    let libraries = safe_join(&root, "libraries")?;
    let logging_source = if metadata["logging"]["client"].get("file").is_some() {
        Some(crate::source_select::effective_download_source(&state, &config.download_source).await?)
    } else {
        None
    };
    let logging = logging_argument(&state, &root, logging_source.as_deref(), &metadata, &identity_url).await?;
    let authlib_injector_path = if account.account_type == "authlib" {
        Some(crate::authlib_injector::authlib_injector(&state).await?)
    } else {
        None
    };
    // Refresh after dependency downloads, immediately before constructing game arguments.
    let (credentials, refresh_guard) = if account.account_type != "offline" {
        progress_optional(Some(&app), &state, &id, "account-check", 0, 0, 0, 0, "检查游戏账号登录状态");
        let auth = app
            .try_state::<Arc<crate::auth::AuthService>>()
            .ok_or("认证服务未初始化")?;
        let (auth, saved, refreshed, id) = (auth.inner().clone(), state.clone(), app.clone(), account.id.clone());
        let (credentials, guard) = cancellable_account_check(&state.control, |cancel| async move {
            let save = crate::auth::SaveRefresh(&saved, Some(&refreshed));
            auth.game_credentials_until_cancelled(&id, save, cancel).await
        }).await?;
        (Some(credentials), Some(guard))
    } else {
        (None, None)
    };
    // Home switches to Starting on complete. A failed account refresh must
    // still belong to preparation, even when every game file was cached.
    report_install_complete(Some(&app), &state, &id, &completion);
    let username = credentials
        .as_ref()
        .map(|c| c.username.as_str())
        .unwrap_or(&account.username);
    let player_uuid = credentials
        .as_ref()
        .map(|c| c.uuid.as_str())
        .unwrap_or(&account.uuid);
    let access_token = credentials
        .as_ref()
        .map(|c| c.access_token.as_str())
        .unwrap_or("0");
    let client_id = credentials
        .as_ref()
        .and_then(|c| c.client_id.as_deref())
        .unwrap_or("");
    let xuid = credentials
        .as_ref()
        .and_then(|c| c.xuid.as_deref())
        .unwrap_or("");
    crate::redaction::register_launch_credentials(access_token, player_uuid);
    let session = legacy_session(access_token, player_uuid);
    let variables: HashMap<String, String> = [
        ("auth_player_name", username),
        ("auth_uuid", player_uuid),
        ("auth_access_token", access_token),
        ("auth_session", session.as_str()),
        (
            "user_type",
            if credentials.is_some() {
                "mojang"
            } else {
                "legacy"
            },
        ),
        ("version_name", id.as_str()),
        (
            "version_type",
            metadata["type"].as_str().unwrap_or("release"),
        ),
        (
            "assets_index_name",
            metadata["assetIndex"]["id"].as_str().unwrap_or("legacy"),
        ),
        ("user_properties", "{}"),
        ("clientid", client_id),
        ("auth_xuid", xuid),
        ("launcher_name", "VoxelightLauncher"),
        ("launcher_version", env!("CARGO_PKG_VERSION")),
        ("classpath_separator", ";"),
        ("classpath", classpath.as_str()),
    ]
    .into_iter()
    .map(|(k, v)| (k.into(), v.into()))
    .chain(java_path_variables(&game_dir, &assets, &game_assets, &natives, &libraries)?)
    .collect();
    let auto = crate::memory::effective_mode(&snapshot.config, instance) == "auto";
    let heap = crate::memory::launch_heap(
        &snapshot.config,
        instance,
        loader,
        if auto { crate::version_context::count_enabled_mods(&game_dir.join("mods")) } else { Ok(0) },
        crate::memory::system_memory,
        java.is_64bit,
    );
    for (level, message) in &heap.logs {
        log(&app, &state, level, message);
    }
    let max_memory_mb = heap.max_mb;
    validate_java_heap(&java, max_memory_mb)?;
    let (memory, clamped_minimum) = crate::memory::memory_arguments(
        max_memory_mb, crate::memory::effective_min(&snapshot.config, instance),
    );
    if clamped_minimum {
        log(&app, &state, "warn", "初始游戏内存已降到本次启动的最大内存");
    }
    if custom.iter().any(|arg| crate::memory::is_memory_argument(arg)) {
        log(&app, &state, "warn", "已忽略旧自定义 JVM 参数中的内存选项，请在内存设置中调整");
    }
    let mut arguments = launcher_jvm_options(memory, managed_proxy_args, &custom, || {
        process_path_text(&launch_scratch.java_temp()?)
    })?;
    let authlib = authlib_injector_path.as_deref().zip(
        credentials
            .as_ref()
            .and_then(|c| c.authlib_server.as_deref()),
    );
    let jvm_argument_count = append_version_launch_arguments(
        &config,
        logging,
        &metadata,
        &variables,
        &natives,
        &classpath,
        authlib,
        target.as_ref(),
        &mut arguments,
    )?;
    let mut command = tokio::process::Command::new(to_process_path(Path::new(&java.path))?);
    crate::processes::restrict_java_environment(&mut command);
    // Use the direct command line when Java cannot read a path in the ANSI code page.
    let argument_file = if java.major >= 9 {
        launch_scratch.write_args(&jvm_response_file(&arguments[..jvm_argument_count]))?
    } else {
        None
    };
    if let Some(argument_file) = argument_file {
        command.arg(format!("@{}", process_path_text(&argument_file)?));
    } else {
        command.args(&arguments[..jvm_argument_count]);
    }
    command
        .current_dir(to_process_path(&game_dir)?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    let lwjgl = crate::lwjgl::Launch {
        enabled: config.use_patched_lwjgl,
        windows_x64: crate::lwjgl::windows_x64(),
        java: &java,
        instance,
        global_jvm: &snapshot.config.jvm_arguments,
        environment_override: crate::lwjgl::environment_override(|name| std::env::var_os(name)),
        metadata: &metadata,
        libraries: &libraries,
        classpath: &classpath,
        natives: &natives,
    };
    let game_id = uuid::Uuid::new_v4().to_string();
    let (mut child, choice, skipped, files, started, launch_time, starting) = state.control.start_game_checked(&task_id, |claim| {
        let mut choice = lwjgl.prepare(
            &arguments[..jvm_argument_count],
            crate::patched_lwjgl::BUILDS,
            &state,
            &command,
            &arguments[jvm_argument_count..],
        );
        let mut skipped = lwjgl.race_warning(&arguments[..jvm_argument_count], &choice);
        let start = || checked_reservation(&state, &game_id, || {
            let files = crate::launch_files::LaunchFiles::capture(&game_dir, std::time::SystemTime::now());
            if let Ok(patch) = &choice {
                if !patch.still_valid(&state) {
                    // The original providers passed verification before the patch changed.
                    let reason = "patch changed during launch preparation";
                    skipped = Some(crate::lwjgl::skipped_message(reason));
                    choice = Err(reason.into());
                }
            }
            if graphics_retry && app.get_webview_window("main").is_none() {
                return Err(crate::downloads::CANCELLED.into());
            }
            if let Some(target) = &target {
                target.recheck()?;
            }
            let starting = Arc::new(state.admit_file_write()?);
            claim()?;
            crate::lwjgl::append_game(
                &mut command,
                &arguments[jvm_argument_count..],
                choice.as_ref().ok().map(|patch| patch.path.as_str()),
            );
            let launch_time = chrono::Utc::now();
            let started = std::time::Instant::now();
            let child = command.spawn().map_err(|e| format!("启动 Java 失败：{e}"))?;
            Ok((child, choice, skipped, files, started, launch_time, starting))
        });
        match &credentials {
            Some(credentials) => app
                .try_state::<Arc<crate::auth::AuthService>>()
                .ok_or("认证服务未初始化")?
                .start_signed_in(&account.id, credentials, start),
            None => start(),
        }
    }).await?;
    drop(refresh_guard);
    launch_scratch.started();
    let load_race_risk = skipped.is_some();
    let patch = choice.ok().map(Arc::new);
    // Start draining before the first profile write or other disk work.
    let graphics_started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let java_output = Arc::new(crate::java_output::JavaOutput::default());
    let window = app.clone();
    let (output, writer) = state.games.output.start_with_ack(&game_id, state.data_dir.join("logs"), move |batch| {
        use tauri::Emitter;
        window.emit("launcher://log", batch).map_err(|e| e.to_string())
    });
    let (running, closed) = tokio::sync::watch::channel(None);
    let code_page = crate::process_output::ansi_code_page();
    let mut readers = Vec::new();
    let mut read_pipe = |pipe: Box<dyn tokio::io::AsyncRead + Unpin + Send>, level: &'static str| {
        let sensitive = access_token.to_owned();
        let graphics_started = graphics_started.clone();
        let patch = patch.clone();
        let java_output = java_output.clone();
        let output = output.clone();
        let closed = closed.clone();
        let probe = output.probe();
        readers.push(tauri::async_runtime::spawn(async move {
            let mut stream = crate::java_output::Stream::default();
            let mut lines = BufReader::new(game_pipe(pipe, closed, Duration::from_secs(2), Some(probe)));
            loop {
                let line = match crate::lwjgl::next_game_line(&mut lines, patch.as_deref(), code_page).await {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(error) => {
                        output.incomplete();
                        output.push("warn", &format!("Could not read game output: {error}"));
                        break;
                    }
                };
                if graphics_backend_line(&line) {
                    graphics_started.store(true, std::sync::atomic::Ordering::Release);
                }
                let line = if sensitive.len() > 8 {
                    line.replace(&sensitive, "[已隐藏]")
                } else {
                    line
                };
                java_output.push(&mut stream, &line);
                output.push(level, &line);
            }
        }));
    };
    if let Some(stdout) = child.stdout.take() {
        read_pipe(Box::new(stdout), "game");
    }
    if let Some(stderr) = child.stderr.take() {
        read_pipe(Box::new(stderr), "warn");
    }
    let previous_log = files.latest.clone();
    let registered = {
        let (app, state, game_id) = (app.clone(), state.clone(), game_id.clone());
        let (id, instance, game_dir) = (id.clone(), instance.cloned(), game_dir.clone());
        let admission = starting.clone();
        let patch_info = patch.as_ref().map(|value| value.info.clone());
        let java_version = java.version.clone();
        register_off_thread(async move {
            let Some(pid) = child.id() else {
                if child.wait().await.is_ok() {
                    #[cfg(windows)]
                    crate::processes::spawn_reservation::clear(
                        &state.data_dir.join("running-games").join(format!("{game_id}.pending")),
                    );
                    launch_scratch.finished();
                }
                return Err("Java 进程未提供 PID".into());
            };
            let (game, child) = crate::processes::record_game(
                Some(&app), &state, &admission, &game_id, child, pid, &id, instance.as_ref(), &game_dir, &root,
                patch_info, files, launch_time,
            ).await.inspect_err(|_| launch_scratch.finished())?;
            // Let the game take the foreground while the launcher is in front, and
            // raise its first visible window once if it still opened behind.
            crate::game_window::allow_game_foreground(pid);
            crate::game_window::watch_game_window(pid);
            if let Ok(snapshot) = state.snapshot() {
                let known: Vec<String> = snapshot.instances.into_iter().map(|row| row.id).collect();
                crate::java_output::clear(&state.data_dir, instance.as_ref().map(|row| row.id.as_str()), &known);
            }
            if let Some(message) = skipped {
                log_optional(Some(&app), &state, Some(&game_id), "info", message);
            }
            if graphics_retry {
                log_optional(Some(&app), &state, Some(&game_id), "info", "graphicsLibraryRace: 游戏加载图形库时退出，已自动重新启动一次");
            }
            #[cfg(windows)]
            if let Err(error) = launch_scratch.record_owner(&child, pid) {
                // The spawned Java remains usable. A run without a valid marker
                // is deliberately never reclaimed by the startup sweep.
                eprintln!("[voxelight/scratch] unable to record Java ownership: {error}");
            }
            log_optional(
                Some(&app),
                &state,
                Some(&game_id),
                "info",
                format!(
                    "已启动 {id}，Java {}，PID {pid}，游戏目录 {}",
                    java_version,
                    game_dir.display()
                ),
            );
            let output_owner = game.instance_id.clone().map(|id| (id, game.started_at.clone()));
            let (process, owner) = crate::game_process::GameProcess::new(child);
            crate::processes::register(&app, &state, game, owner);
            Ok((output_owner, process, pid, launch_scratch))
        }).await.and_then(|result| result)
    };
    let (output_owner, mut process, pid, mut launch_scratch) = match registered {
        Ok(registered) => registered,
        Err(error) => {
            output.discard();
            drain_game_output(running, readers, output, writer).await;
            return Err(error);
        }
    };
    if load_race_risk {
        process.graphics_watch = Some((started, graphics_started.clone()));
    }
    let watcher = output.probe();
    process.observe_close(watcher.clone());
    drop(starting);
    let app_for_exit = app.clone();
    let state_for_exit = state.clone();
    let id_for_exit = game_id.clone();
    let directory_for_exit = game_dir.clone();
    tauri::async_runtime::spawn(async move {
        let exit = process.wait().await;
        let exited_at = std::time::Instant::now();
        let finalizing = output.exiting();
        drop(watcher);
        let mark = state_for_exit.games.record_exit(id_for_exit.clone(), exited_at);
        let elapsed = exited_at.saturating_duration_since(started);
        let mut status = drain_game_output(running, readers, output, writer).await;
        if let Err(error) = mark.await {
            eprintln!("[voxelight/game] could not record exit time: {error}");
        }
        // Final writes for one game must not occupy a pipe reader's runtime
        // thread for another game. Keep the close guard through publication.
        tauri::async_runtime::spawn_blocking(move || {
            let _guard = finalizing;
            launch_scratch.finished();
            drop(launch_scratch);
            // Before the exit is announced: the crash check reads it at once.
            if let Some((instance, started)) = output_owner.filter(|_| !exit.success() && !exit.requested_stop) {
                if let Err(error) = java_output.save(&state_for_exit.data_dir, &instance, &started) {
                    status.truncated = true;
                    log_optional(Some(&app_for_exit), &state_for_exit, Some(&id_for_exit), "warn", format!("无法保存 Java 输出：{error}"));
                }
            }
            let graphics_started = graphics_started.load(std::sync::atomic::Ordering::Acquire);
            let hint = exit.graphics_load_hint(load_race_risk, graphics_started, elapsed)
                .filter(|_| !crate::processes::logged_graphics_start(&directory_for_exit, previous_log.as_ref()));
            let notice = patch.and_then(|patch| {
                patch.failure_notice(&state_for_exit, exit.success(), exit.requested_stop, graphics_started)
            });
            crate::processes::finish_game(
                &app_for_exit, &state_for_exit, &id_for_exit, pid, exit, hint, notice, Some(status),
            );
        });
    });
    Ok(LaunchResult {
        game_id,
        pid,
        version_id: id,
        game_directory: game_dir.to_string_lossy().into_owned(),
    })
}

/// Poll through buffered output before acknowledging a close. The time limit
/// starts at observed Java exit, even if a helper writes continuously. A forced
/// close is an error: an unfinished record may contain half a credential.
fn game_pipe<R: tokio::io::AsyncRead + Unpin>(
    reader: R, mut closed: tokio::sync::watch::Receiver<Option<tokio::time::Instant>>,
    grace: Duration, probe: Option<Arc<crate::game_output::Probe>>,
) -> impl tokio::io::AsyncRead + Unpin {
    use std::{future::Future, pin::Pin, task::{Context, Poll}};
    use tokio::io::{AsyncRead, ReadBuf};
    struct Pipe<R> {
        reader: R,
        deadline: Pin<Box<dyn Future<Output = ()> + Send>>,
        probe: Option<Arc<crate::game_output::Probe>>,
    }
    impl<R: AsyncRead + Unpin> AsyncRead for Pipe<R> {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
            if self.deadline.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Err(std::io::Error::new(std::io::ErrorKind::TimedOut,
                    "Game output pipe remained open after exit. Output may be incomplete.")));
            }
            let generation = self.probe.as_ref().map(|p| p.register(cx));
            let result = Pin::new(&mut self.reader).poll_read(cx, buf);
            if result.is_pending() {
                if let (Some(probe), Some(generation)) = (&self.probe, generation) {
                    probe.idle(generation);
                }
            }
            result
        }
    }
    let deadline = Box::pin(async move {
        let _ = closed.changed().await;
        let at = (*closed.borrow()).unwrap_or_else(tokio::time::Instant::now);
        tokio::time::sleep_until(at + grace).await;
    });
    Pipe { reader, deadline, probe }
}

// Registration does synchronous file work and may also await aborting a child
// on error. Keep the runtime's only async worker free to read both pipes.
async fn register_off_thread<T: Send + 'static>(
    work: impl std::future::Future<Output = T> + Send + 'static,
) -> Result<T, String> {
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || runtime.block_on(work)).await.map_err(|e| e.to_string())
}

async fn drain_game_output(
    running: tokio::sync::watch::Sender<Option<tokio::time::Instant>>,
    readers: Vec<tauri::async_runtime::JoinHandle<()>>,
    output: Arc<crate::game_output::GameOutput>,
    writer: tauri::async_runtime::JoinHandle<crate::game_output::OutputStatus>,
) -> crate::game_output::OutputStatus {
    running.send_replace(Some(tokio::time::Instant::now()));
    for reader in readers {
        if let Err(error) = reader.await {
            output.incomplete();
            output.push("warn", &format!("Game output reader stopped: {error}"));
        }
    }
    drop(output);
    writer.await.unwrap_or_else(|error| {
        eprintln!("[voxelight/game] output writer stopped: {error}");
        crate::game_output::OutputStatus { truncated: true, page_failed: true, ..Default::default() }
    })
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn aurora_exit_during_a_stalled_checkpoint_keeps_the_only_pipe_worker_free() {
        let games = Arc::new(crate::running_games::GameRegistry::default());
        games.fixture_running_directory(std::path::Path::new(r"D:\Aurora\Game"), None);
        let (locked, ready) = std::sync::mpsc::channel();
        let (sent, wait) = std::sync::mpsc::channel();
        let registry = games.clone();
        let checkpoint = std::thread::spawn(move || {
            let _guard = registry.games.lock().unwrap();
            locked.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).is_ok()
        });
        ready.recv().unwrap();
        let at = std::time::Instant::now();
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let (mut source, mut pipe) = tokio::io::duplex(32);
            let producer = tokio::spawn(async move {
                source.write_all(&vec![b'x'; 128 * 1024]).await.unwrap();
                let _ = sent.send(());
            });
            let reader = tokio::spawn(async move { tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await.unwrap() });
            games.record_exit("fixture-canonical-game".into(), at).await.unwrap();
            producer.await.unwrap();
            assert_eq!(reader.await.unwrap(), 128 * 1024);
        });
        assert!(checkpoint.join().unwrap(), "exit stalled the pipe reader");
        assert_eq!(games.games.lock().unwrap()["fixture-canonical-game"].exited_at, Some(at));
    }

    #[test]
    fn aurora_a_stalled_registration_allows_a_full_pipe_to_drain_on_one_worker() {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
            let (mut source, mut pipe) = tokio::io::duplex(32);
            let (sent, wait) = std::sync::mpsc::channel();
            let producer = tokio::spawn(async move {
                source.write_all(&vec![b'x'; 128 * 1024]).await.unwrap();
                let _ = sent.send(());
            });
            let reader = tokio::spawn(async move { tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await.unwrap() });
            let drained = register_off_thread(async move { wait.recv_timeout(Duration::from_secs(3)).is_ok() }).await.unwrap();
            producer.await.unwrap();
            assert_eq!(reader.await.unwrap(), 128 * 1024);
            assert!(drained, "registration blocked the pipe reader");
        });
    }

    #[test]
    fn aurora_reports_a_delayed_helper_instead_of_accepting_partial_credentials() {
        tauri::async_runtime::block_on(async {
            let (mut helper, pipe) = tokio::io::duplex(1024);
            helper.write_all(b"Aurora unfinished").await.unwrap();
            let (done, closed) = tokio::sync::watch::channel(None);
            let mut reader = BufReader::new(game_pipe(pipe, closed, Duration::from_millis(25), None));
            drop(done);
            assert!(crate::lwjgl::next_game_line(&mut reader, None, 65001).await.is_err());
            drop(helper);
        });
    }

    #[test]
    fn aurora_an_always_ready_helper_still_reaches_its_deadline() {
        use tokio::io::AsyncReadExt;
        tauri::async_runtime::block_on(async {
            let (done, closed) = tokio::sync::watch::channel(None);
            let mut pipe = game_pipe(tokio::io::repeat(0), closed, Duration::from_millis(10), None);
            drop(done);
            let mut bytes = [0; 16];
            let _ = pipe.read(&mut bytes).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert!(pipe.read(&mut bytes).await.is_err());
        });
    }

    #[test]
    fn aurora_drains_the_unterminated_tail_on_real_eof() {
        tauri::async_runtime::block_on(async {
            let (mut helper, pipe) = tokio::io::duplex(1024);
            helper.write_all(b"Aurora first\r\nAurora final").await.unwrap();
            let (done, closed) = tokio::sync::watch::channel(None);
            let mut reader = BufReader::new(game_pipe(pipe, closed, Duration::from_millis(25), None));
            drop(helper);
            drop(done);
            let read = async {
                let mut lines = Vec::new();
                while let Some(line) = crate::lwjgl::next_game_line(&mut reader, None, 65001).await.unwrap() {
                    lines.push(line);
                }
                lines
            };
            let lines = tokio::time::timeout(Duration::from_secs(3), read).await.unwrap();
            assert_eq!(lines, ["Aurora first", "Aurora final"]);
        });
    }

    #[test]
    fn aurora_close_polls_a_live_pipe_before_choosing_its_target() {
        tauri::async_runtime::block_on(async {
            let dir = crate::staging::StagingDirectory::create(
                std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
            ).unwrap();
            let logs = crate::game_output::GameLogs::default();
            let (sent, pages) = std::sync::mpsc::channel();
            let (input, writer) = logs.start("Aurora", dir.path().into(), move |batch| {
                sent.send(batch.to_vec()).unwrap();
                Ok(())
            });
            let (mut child, stdout) = tokio::io::duplex(64);
            child.write_all(b"Aurora waiting\n").await.unwrap();
            let (running, closed) = tokio::sync::watch::channel(None);
            let mut pipe = BufReader::new(game_pipe(stdout, closed, Duration::from_secs(2), Some(input.probe())));
            let (done, finished) = std::sync::mpsc::channel();
            let close = std::thread::spawn(move || done.send(logs.flush()).unwrap());
            assert!(finished.recv_timeout(Duration::from_millis(50)).is_err());
            let read = input.clone();
            let reader = tauri::async_runtime::spawn(async move {
                while let Some(line) = crate::lwjgl::next_game_line(&mut pipe, None, 65001).await.unwrap() {
                    read.push("game", &line);
                }
            });
            assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
            assert_eq!(pages.try_recv().unwrap()[0].message, "Aurora waiting");
            close.join().unwrap();
            drop(child);
            drain_game_output(running, vec![reader], input, writer).await;
        });
    }

    #[test]
    fn aurora_closing_before_the_watcher_runs_drains_an_exited_child() {
        tauri::async_runtime::block_on(async {
            let dir = crate::staging::StagingDirectory::create(
                std::env::temp_dir().join(format!("Aurora-{}", uuid::Uuid::new_v4())),
            ).unwrap();
            let logs = crate::game_output::GameLogs::default();
            let (sent, pages) = std::sync::mpsc::channel();
            let (input, writer) = logs.start("Aurora", dir.path().into(), move |batch| {
                sent.send(batch.to_vec()).unwrap();
                Ok(())
            });
            let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
            command.args(["--list", "aurora_closing_before_the_watcher_runs"]).stdout(Stdio::piped());
            #[cfg(windows)]
            command.creation_flags(0x08000000);
            let mut child = command.spawn().unwrap();
            let stdout = child.stdout.take().unwrap();
            // The OS child has already exited. Its unread bytes are still in
            // the pipe when the close coordinator asks for a drain.
            child.wait().await.unwrap();
            let (mut process, _owner) = crate::game_process::GameProcess::new(child);
            let watcher = input.probe();
            process.observe_close(watcher.clone());
            let (running, closed) = tokio::sync::watch::channel(None);
            let mut pipe = BufReader::new(game_pipe(stdout, closed, Duration::from_secs(2), Some(input.probe())));
            let (done, finished) = std::sync::mpsc::channel();
            let close = std::thread::spawn(move || done.send(logs.flush()).unwrap());
            assert!(finished.recv_timeout(Duration::from_millis(50)).is_err());
            process.wait().await;
            let guard = input.exiting();
            drop(watcher);
            while let Some(line) = crate::lwjgl::next_game_line(&mut pipe, None, 65001).await.unwrap() {
                input.push("game", &line);
            }
            drop(pipe);
            let status = drain_game_output(running, Vec::new(), input, writer).await;
            assert!(!status.page_failed);
            assert!(pages.into_iter().flatten().any(|line| line.message.contains("aurora_closing_before_the_watcher_runs")));
            assert!(std::fs::read_to_string(dir.path().join("launcher-current.log")).unwrap()
                .contains("aurora_closing_before_the_watcher_runs"));
            drop(guard);
            assert!(finished.recv_timeout(Duration::from_secs(5)).unwrap());
            close.join().unwrap();
        });
    }
}
