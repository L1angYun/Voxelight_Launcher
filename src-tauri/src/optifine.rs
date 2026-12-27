//! Installing OptiFine from the file the player downloaded.

use crate::{
    errors::loaders::{OPTIFINE_CHANGED, OPTIFINE_FILENAME_INVALID, OPTIFINE_INVALID, OPTIFINE_NAME_INVALID, OPTIFINE_NOT_JAR, OPTIFINE_ONLINE_UNAVAILABLE, OPTIFINE_OPEN_FAILED, OPTIFINE_READ_FAILED, OPTIFINE_SIZE_INVALID, OPTIFINE_VERSION_MISMATCH_INFIX, OPTIFINE_VERSION_MISMATCH_PREFIX, OPTIFINE_VERSION_MISMATCH_SUFFIX},
    loader_installer::{commit_staged_libraries, read_process_output, wait_for_installer},
    loader_profiles::{LibraryProgress, applicable_library_count, generated_artifact, library_progress, prepare_profile, set_library_artifact, validate_profile},
    state::LauncherState,
    storage::{safe_join, validate_id},
};
use serde_json::{Value, json};
use std::{fs, io::Read, path::{Path, PathBuf}, process::Stdio, time::Duration};
use tauri::AppHandle;

pub(crate) fn optifine_version_mismatch(installer: &str, expected: &str) -> String {
    format!(
        "{OPTIFINE_VERSION_MISMATCH_PREFIX}{installer}{OPTIFINE_VERSION_MISMATCH_INFIX}{expected}{OPTIFINE_VERSION_MISMATCH_SUFFIX}"
    )
}

/// The refusal every online install path gives OptiFine, before anything is
/// fetched, written or started.
pub(crate) fn refuse_online_optifine(loader: &str) -> Result<(), String> {
    if loader.trim().eq_ignore_ascii_case("optifine") {
        Err(OPTIFINE_ONLINE_UNAVAILABLE.into())
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OptifineJarInfo {
    pub mc_version: String,
    pub edition: String,
    pub launchwrapper_entry: Option<String>,
    pub launchwrapper_version: Option<String>,
}

pub(crate) fn parse_optifine_filename(file_name: &str) -> Option<(String, String)> {
    let stem = file_name.strip_suffix(".jar").or_else(|| file_name.strip_suffix(".JAR"))?;
    let rest = stem
        .strip_prefix("preview_OptiFine_")
        .or_else(|| stem.strip_prefix("OptiFine_"))?;
    let (mc, edition) = rest.split_once('_')?;
    if mc.is_empty() || edition.is_empty() || validate_id(mc).is_err() || validate_id(edition).is_err() {
        return None;
    }
    Some((mc.to_owned(), edition.to_owned()))
}

pub(crate) fn parse_optifine_installer_jar(path: &Path) -> Result<OptifineJarInfo, String> {
    parse_optifine_installer_jar_named(path, None)
}

/// A staged copy of an installer is first written under a temporary name. The
/// caller passes the name the copy will have, so the Minecraft version and
/// edition come from that name, not from the temporary path.
pub(crate) fn parse_optifine_installer_jar_named(
    path: &Path,
    intended_name: Option<&str>,
) -> Result<OptifineJarInfo, String> {
    let meta = fs::metadata(path).map_err(|_| OPTIFINE_READ_FAILED)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > 256 * 1024 * 1024 {
        return Err(OPTIFINE_SIZE_INVALID.into());
    }
    let file_name = intended_name
        .or_else(|| path.file_name().and_then(|n| n.to_str()))
        .ok_or(OPTIFINE_NAME_INVALID)?;
    let mut zip = zip::ZipArchive::new(fs::File::open(path).map_err(|_| OPTIFINE_OPEN_FAILED)?)
        .map_err(|_| OPTIFINE_NOT_JAR)?;
    let has_patcher = zip.by_name("optifine/Patcher.class").is_ok();
    let has_tweaker = zip.by_name("optifine/OptiFineTweaker.class").is_ok();
    if !has_patcher || !has_tweaker {
        return Err(OPTIFINE_INVALID.into());
    }
    let mut launchwrapper_entry = None;
    let mut launchwrapper_version = None;
    for i in 0..zip.len() {
        let Ok(entry) = zip.by_index(i) else { continue };
        let Ok(name) = entry.name() else { continue };
        if let Some(rest) = name.strip_prefix("launchwrapper-of-").and_then(|s| s.strip_suffix(".jar")) {
            if !rest.is_empty() && validate_id(rest).is_ok() {
                launchwrapper_version = Some(rest.to_owned());
                launchwrapper_entry = Some(name.into_owned());
                break;
            }
        }
    }
    let (mc_version, edition) = parse_optifine_filename(file_name).ok_or(OPTIFINE_FILENAME_INVALID)?;
    Ok(OptifineJarInfo {
        mc_version,
        edition,
        launchwrapper_entry,
        launchwrapper_version,
    })
}

pub(crate) fn build_optifine_profile(
    base: &Value,
    mc_version: &str,
    edition: &str,
    launchwrapper_version: Option<&str>,
) -> Value {
    let id = format!("{mc_version}-OptiFine_{edition}");
    let version_type = base["type"].as_str().unwrap_or("release");
    let mut libraries = vec![json!({
        "name": format!("optifine:OptiFine:{mc_version}_{edition}")
    })];
    if let Some(lw) = launchwrapper_version {
        libraries.push(json!({
            "name": format!("optifine:launchwrapper-of:{lw}")
        }));
    } else {
        libraries.push(json!({
            "name": "net.minecraft:launchwrapper:1.12",
            "url": "https://libraries.minecraft.net/"
        }));
    }
    let (arguments_key, arguments) = if base.get("arguments").is_some() {
        ("arguments", json!({"game": ["--tweakClass", "optifine.OptiFineTweaker"]}))
    } else {
        let base_args = base["minecraftArguments"].as_str().unwrap_or("");
        ("minecraftArguments", json!(format!("{base_args} --tweakClass optifine.OptiFineTweaker").trim()))
    };
    json!({
        "id": id,
        "inheritsFrom": mc_version,
        "type": version_type,
        "mainClass": "net.minecraft.launchwrapper.Launch",
        "libraries": libraries,
        (arguments_key): arguments,
        "launcherMetadata": {
            "loader": "optifine",
            "loaderVersion": edition,
            "officialVanillaBase": mc_version
        }
    })
}

pub(crate) fn optifine_patcher_failure(code: Option<i32>) -> String {
    let technical = format!("OptiFine Patcher 失败，退出码 {code:?}");
    format!(
        "{}OptiFine\t{}\t{technical}",
        crate::errors::LOADER_INSTALLER_FAILED_PREFIX,
        code.map(|value| value.to_string()).unwrap_or_default(),
    )
}

pub(crate) fn optifine_patcher_timeout(minutes: u32) -> String {
    format!(
        "{}OptiFine\t{minutes}\tOptiFine Patcher 运行超时，已终止",
        crate::errors::LOADER_INSTALLER_TIMEOUT_PREFIX,
    )
}

pub(crate) fn attach_optifine_artifacts(
    profile: &mut Value,
    libraries: &Path,
    optifine_jar: &Path,
    launchwrapper_jar: Option<&Path>,
) -> Result<(), String> {
    let optifine = generated_artifact(optifine_jar, libraries)?;
    let launchwrapper = launchwrapper_jar
        .map(|path| generated_artifact(path, libraries))
        .transpose()?;
    let entries = profile.get_mut("libraries")
        .and_then(Value::as_array_mut)
        .ok_or("OptiFine 配置缺少依赖库数组")?;
    let mut patched = false;
    let mut wrapper = false;
    for library in entries {
        let name = library["name"].as_str().unwrap_or_default();
        if name.starts_with("optifine:OptiFine:") {
            set_library_artifact(library, optifine.clone())?;
            patched = true;
        } else if name.starts_with("optifine:launchwrapper-of:") {
            if let Some(artifact) = &launchwrapper {
                set_library_artifact(library, artifact.clone())?;
                wrapper = true;
            }
        }
    }
    if !patched {
        return Err("OptiFine 配置缺少补丁库".into());
    }
    if launchwrapper_jar.is_some() && !wrapper {
        return Err("OptiFine 配置缺少 launchwrapper 库".into());
    }
    Ok(())
}

/// Where the Patcher writes the patched client library inside a stage.
pub(crate) fn optifine_library_path(stage: &Path, info: &OptifineJarInfo) -> Result<PathBuf, String> {
    safe_join(
        stage,
        &format!(
            "libraries/optifine/OptiFine/{0}_{1}/OptiFine-{0}_{1}.jar",
            info.mc_version, info.edition
        ),
    )
}

/// Where the launchwrapper bundled in the installer is extracted inside a stage.
pub(crate) fn launchwrapper_library_path(stage: &Path, version: &str) -> Result<PathBuf, String> {
    safe_join(
        stage,
        &format!("libraries/optifine/launchwrapper-of/{version}/launchwrapper-of-{version}.jar"),
    )
}

/// Runs OptiFine's own Patcher and writes the profile. Only the local import
/// calls it: OptiFine is never downloaded (OPTIFINE_ONLINE_UNAVAILABLE).
pub(crate) async fn install_optifine_from_jar(
    state: &LauncherState,
    app: &AppHandle,
    jar_path: &Path,
    info: &OptifineJarInfo,
    root: &Path,
    base: &Value,
) -> Result<String, String> {
    let stage = crate::staging::StagingDirectory::create(safe_join(
        &state.data_dir,
        &format!("installers/staging/optifine-{}", uuid::Uuid::new_v4()),
    )?)?;
    let stage_path = stage.path();
    // The Patcher runs, and the launchwrapper comes from, the copy inspected
    // here: the picked file itself could change after it was checked.
    let (installer, staged) = stage_optifine_installer(
        &safe_join(stage_path, "installer")?,
        &format!("OptiFine_{}_{}.jar", info.mc_version, info.edition),
        jar_path,
    )?;
    if staged != *info {
        return Err(OPTIFINE_CHANGED.into());
    }
    let vanilla_jar = crate::game_libraries::prepared_client_jar(base, root, &info.mc_version)?;
    if !vanilla_jar.is_file() {
        return Err("缺少对应 Minecraft 版本的客户端 JAR".into());
    }
    let output_jar = optifine_library_path(stage_path, info)?;
    fs::create_dir_all(output_jar.parent().ok_or("OptiFine 暂存路径无效")?)
        .map_err(|e| e.to_string())?;

    if let (Some(entry_name), Some(lw_version)) =
        (&info.launchwrapper_entry, &info.launchwrapper_version)
    {
        let lw_dest = launchwrapper_library_path(stage_path, lw_version)?;
        fs::create_dir_all(lw_dest.parent().ok_or("launchwrapper 路径无效")?)
            .map_err(|e| e.to_string())?;
        let mut archive = zip::ZipArchive::new(fs::File::open(&installer).map_err(|e| e.to_string())?)
            .map_err(|_| "无法读取 OptiFine 安装器压缩包")?;
        let mut entry = archive
            .by_name(entry_name)
            .map_err(|_| "OptiFine 安装器缺少 launchwrapper")?;
        if entry.size() > 16 * 1024 * 1024 {
            return Err("OptiFine 内置 launchwrapper 文件过大".into());
        }
        let mut out = fs::File::create(&lw_dest).map_err(|e| e.to_string())?;
        std::io::copy(&mut (&mut entry).take(16 * 1024 * 1024 + 1), &mut out)
            .map_err(|e| e.to_string())?;
    }

    let java =
        crate::java_runtimes::select_or_install_java(state, app, &state.snapshot()?.config, base, crate::java_runtimes::JavaUse::Installer).await?;
    let temp = crate::storage::runtime_temp_directory(stage_path)?;
    let mut command = tokio::process::Command::new(crate::storage::to_process_path(Path::new(&java.path))?);
    crate::processes::restrict_java_environment(&mut command);
    command
        .kill_on_drop(true)
        .current_dir(crate::storage::to_process_path(stage_path)?)
        .arg(format!("-Djava.io.tmpdir={}", crate::storage::process_path_text(&temp)?))
        .arg("-cp")
        .arg(crate::storage::process_path_text(&installer)?)
        .arg("optifine.Patcher")
        .arg(crate::storage::process_path_text(&vanilla_jar)?)
        .arg(crate::storage::process_path_text(&installer)?)
        .arg(crate::storage::process_path_text(&output_jar)?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    command.creation_flags(0x08000000);

    crate::launcher_log::progress(
        app,
        state,
        &format!("{}-OptiFine_{}", info.mc_version, info.edition),
        "loader-installer",
        0,
        1,
        0,
        0,
        "生成 OptiFine 补丁客户端库",
    );
    let mut child = state.control.spawn_unless_cancelled(|| command.spawn()).await?
        .map_err(|e| format!("无法启动 OptiFine Patcher：{e}"))?;
    let stdout = child.stdout.take().ok_or("无法读取 OptiFine Patcher 输出")?;
    let stderr = child.stderr.take().ok_or("无法读取 OptiFine Patcher 错误输出")?;
    let timeout = optifine_patcher_timeout(5);
    wait_for_installer(
        &state.control,
        async {
            let status = child.wait().await.map_err(|e| e.to_string())?;
            if status.success() {
                Ok(())
            } else {
                Err(optifine_patcher_failure(status.code()))
            }
        },
        read_process_output(stdout, state, app, "optifine", "info"),
        read_process_output(stderr, state, app, "optifine", "warn"),
        Duration::from_secs(5 * 60),
        &timeout,
    ).await?;

    finish_optifine_install(state, stage_path, root, base, info, &library_progress(app, state)).await
}

/// Everything after the Patcher. The generated libraries are verified in the
/// stage, and they reach the game directory only once the whole profile is
/// ready: a failure here leaves `root` as it was.
pub(crate) async fn finish_optifine_install(
    state: &LauncherState,
    stage: &Path,
    root: &Path,
    base: &Value,
    info: &OptifineJarInfo,
    progress: &LibraryProgress<'_>,
) -> Result<String, String> {
    let output_jar = optifine_library_path(stage, info)?;
    if !output_jar.is_file() || fs::metadata(&output_jar).map_err(|e| e.to_string())?.len() == 0 {
        return Err("OptiFine Patcher 未产出有效的库文件".into());
    }
    let launchwrapper_jar = info
        .launchwrapper_version
        .as_deref()
        .map(|version| launchwrapper_library_path(stage, version))
        .transpose()?;
    let stage_libraries = safe_join(stage, "libraries")?;
    let mut profile = build_optifine_profile(
        base,
        &info.mc_version,
        &info.edition,
        info.launchwrapper_version.as_deref(),
    );
    attach_optifine_artifacts(
        &mut profile,
        &stage_libraries,
        &output_jar,
        launchwrapper_jar.as_deref(),
    )?;
    // Named instances keep their own copy of these checksums. Leave an
    // earlier patch or wrapper in place if this installer made different bytes.
    let live = safe_join(root, "libraries")?;
    for library in profile["libraries"].as_array_mut().into_iter().flatten() {
        let Some(artifact) = library.get_mut("downloads").and_then(|entry| entry.get_mut("artifact")) else { continue };
        let Some(relative) = artifact["path"].as_str() else { continue };
        let path = safe_join(&live, relative)?;
        if !path.try_exists().map_err(|e| e.to_string())? {
            continue;
        }
        let sha1 = artifact["sha1"].as_str().unwrap_or_default();
        if crate::verified_downloads::file_valid(&crate::verified_downloads::Download {
            path, url: String::new(), sha1: sha1.into(), size: artifact["size"].as_u64(),
        }).await? {
            continue;
        }
        let distinct = format!("{}-{sha1}.jar", relative.trim_end_matches(".jar"));
        fs::rename(safe_join(&stage_libraries, relative)?, safe_join(&stage_libraries, &distinct)?)
            .map_err(|e| e.to_string())?;
        artifact["path"] = json!(distinct);
    }
    validate_profile(&profile, &info.mc_version)?;
    let total = applicable_library_count(&profile);
    let verified = prepare_profile(state, &mut profile, &stage_libraries, None, 0, total, progress).await?;
    commit_staged_libraries(state, stage, root, &profile, verified, &[]).await
}

/// Copies an OptiFine installer into `directory` as `file_name` and inspects
/// the copy under that name, not its temporary one: the Minecraft version and
/// edition are read from the file name, and a name such as `.tmp-<uuid>`
/// would fail every parse. The temporary name keeps the `.jar` suffix too.
pub(crate) fn stage_optifine_installer(
    directory: &Path,
    file_name: &str,
    source: &Path,
) -> Result<(PathBuf, OptifineJarInfo), String> {
    let size = fs::metadata(source).map_err(|_| OPTIFINE_READ_FAILED)?.len();
    if size == 0 || size > 256 * 1024 * 1024 {
        return Err(OPTIFINE_SIZE_INVALID.into());
    }
    fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let target = safe_join(directory, file_name)?;
    let temporary = safe_join(
        directory,
        &format!(".{}.{file_name}", uuid::Uuid::new_v4()),
    )?;
    let result = (|| {
        fs::copy(source, &temporary).map_err(|_| OPTIFINE_READ_FAILED)?;
        let info = parse_optifine_installer_jar_named(&temporary, Some(file_name))?;
        if target.is_file() {
            fs::remove_file(&target).map_err(|e| e.to_string())?;
        }
        fs::rename(&temporary, &target).map_err(|e| e.to_string())?;
        Ok((target.clone(), info))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
