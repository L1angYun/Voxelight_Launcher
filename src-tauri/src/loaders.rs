//! Loader APIs are consumed from their publishers. No installer source is bundled.
use crate::{
    minecraft::{self, Download},
    path_grants::{PathGrants, PathUse},
    storage::{safe_join, validate_id, LauncherState},
};
use serde::Serialize;
use serde_json::{json, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashSet, VecDeque},
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tauri::{AppHandle, State};
use tokio::io::BufReader;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoaderVersion {
    pub id: String,
    pub stable: bool,
    pub recommended: bool,
    /// False for a build the launcher cannot install. The pickers list it as
    /// such, instead of letting its install fail at the end.
    pub supported: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoaderInstallResult {
    pub version_id: String,
    pub loader: String,
    pub loader_version: String,
    /// The backup taken before an OptiFine import switched an instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_id: Option<String>,
}

fn loader_name(loader: &str) -> Result<&str, String> {
    match loader {
        "fabric" | "quilt" | "forge" | "neoforge" | "optifine" => Ok(loader),
        _ => Err("不支持的加载器；请选择 Fabric、Quilt、Forge、NeoForge 或 OptiFine".into()),
    }
}

// Distinct details keep diagnostics useful while errors.rs gives each class a
// translatable code. The version-mismatch detail carries both versions for the
// renderer, so its format is part of that mapping.
pub(crate) const OPTIFINE_READ_FAILED: &str = "无法读取 OptiFine 安装器 JAR";
pub(crate) const OPTIFINE_SIZE_INVALID: &str = "OptiFine 安装器 JAR 大小无效或超过 256 MiB";
pub(crate) const OPTIFINE_NAME_INVALID: &str = "OptiFine 文件名无效";
pub(crate) const OPTIFINE_OPEN_FAILED: &str = "无法打开 OptiFine JAR";
pub(crate) const OPTIFINE_NOT_JAR: &str = "所选文件不是有效的 OptiFine JAR";
pub(crate) const OPTIFINE_INVALID: &str = "所选 JAR 不是有效的 OptiFine 安装器（缺少 Patcher/OptiFineTweaker）";
pub(crate) const OPTIFINE_FILENAME_INVALID: &str = "无法从文件名识别 OptiFine 对应的 Minecraft 版本（应类似 OptiFine_1.20.4_HD_U_I7.jar）";
pub(crate) const OPTIFINE_CHANGED: &str = "所选 OptiFine 安装器在检查后发生变化，请重新选择文件";
pub(crate) const OPTIFINE_VERSION_MISMATCH_PREFIX: &str = "所选 OptiFine 安装器适用于 Minecraft ";
pub(crate) const OPTIFINE_VERSION_MISMATCH_INFIX: &str = "，与目标版本 ";
pub(crate) const OPTIFINE_VERSION_MISMATCH_SUFFIX: &str = " 不匹配";

pub(crate) fn optifine_version_mismatch(installer: &str, expected: &str) -> String {
    format!(
        "{OPTIFINE_VERSION_MISMATCH_PREFIX}{installer}{OPTIFINE_VERSION_MISMATCH_INFIX}{expected}{OPTIFINE_VERSION_MISMATCH_SUFFIX}"
    )
}

/// OptiFine is published only on optifine.net, which offers no checksum, and
/// the one download source the launcher could use (BMCLAPI) has no hash from
/// OptiFine either. Its installer is code the launcher runs, so it is never
/// downloaded: the user imports the JAR they got from optifine.net instead.
pub(crate) const OPTIFINE_ONLINE_UNAVAILABLE: &str = "OptiFine 无法在线安装：其下载没有可校验的官方校验值。请从 optifine.net 下载安装器，再导入本地 JAR";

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

fn parse_optifine_filename(file_name: &str) -> Option<(String, String)> {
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
fn parse_optifine_installer_jar_named(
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

fn optifine_bmclapi_versions(bytes: &[u8]) -> Result<Vec<(String, String, LoaderVersion)>, String> {
    let value = minecraft::parse_json(bytes)?;
    let list = value.as_array().ok_or("OptiFine 版本列表格式无效")?;
    let mut out = Vec::new();
    for item in list {
        let Some(kind) = item["type"].as_str() else { continue };
        let Some(patch) = item["patch"].as_str() else { continue };
        let id = format!("{kind}_{patch}");
        if validate_id(kind).is_err() || validate_id(patch).is_err() || validate_id(&id).is_err() {
            continue;
        }
        let stable = !patch.to_ascii_lowercase().contains("pre");
        out.push((
            kind.to_owned(),
            patch.to_owned(),
            LoaderVersion {
                id,
                stable,
                recommended: false,
                supported: true,
            },
        ));
    }
    Ok(out)
}

pub(crate) fn version_numbers(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

/// OptiFine build ids carry their ordering in the build letter, not only in
/// the digits: `HD_U_G5` is newer than `HD_U_F9`, and `..._preN` is a preview
/// of the same build. Digits alone would rank `C7` above `G5`.
fn optifine_version_key(id: &str) -> Option<(u8, u64, bool, u32)> {
    let lower = id.to_ascii_lowercase();
    let (base, preview) = match lower.rsplit_once("_pre") {
        Some((base, digits)) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            (base, digits.parse::<u32>().ok()?)
        }
        _ => (lower.as_str(), 0),
    };
    let mut newest = None;
    for segment in base.split('_') {
        let Some(index) = segment.find(|c: char| c.is_ascii_digit()) else {
            continue;
        };
        let (letters, digits) = segment.split_at(index);
        if letters.is_empty()
            || !letters.bytes().all(|b| b.is_ascii_lowercase())
            || digits.is_empty()
            || !digits.bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        let Ok(number) = digits.parse::<u64>() else {
            continue;
        };
        let letter = letters.as_bytes()[letters.len() - 1] - b'a';
        newest = Some((letter, number));
    }
    let (letter, number) = newest?;
    let stable = preview == 0 && !id.to_ascii_lowercase().contains("_pre");
    Some((letter, number, stable, preview))
}

fn order_loader_versions(loader: &str, result: &mut Vec<LoaderVersion>) {
    result.sort_by(|a, b| {
        if loader == "optifine" {
            optifine_version_key(&b.id)
                .cmp(&optifine_version_key(&a.id))
                .then(a.id.cmp(&b.id))
        } else {
            version_numbers(&b.id)
                .cmp(&version_numbers(&a.id))
                .then(a.id.cmp(&b.id))
        }
    });
    if !result.iter().any(|version| version.recommended) {
        if let Some(version) = result.iter_mut().find(|version| version.stable && version.supported) {
            version.recommended = true;
        }
    }
}

pub(crate) const LOADER_BUILD_UNSUPPORTED: &str = "启动器无法安装此 Forge 版本，请选择其他版本";

/// Whether the launcher installs Forge for a game version. 1.7.10 is the
/// oldest one that was installed and started. Installers for 1.5.2 and 1.6.4
/// name the loader's jar differently, and 1.5.2 needs a changed game jar.
/// Versions before 1.5.2 have no installer.
fn forge_supported(game_version: &str) -> bool {
    version_numbers(game_version) >= vec![1, 7, 10]
}

/// Whether one Forge build for a game version can be installed and started.
/// Builds for 1.7.10 before 10.13.1.1217 stop at once on Java 8u20 and later
/// with a `ConcurrentModificationException`, because they sort the tweaker
/// list while the game walks through it. No older Java can be downloaded.
fn forge_build_supported(game_version: &str, build: &str) -> bool {
    forge_supported(game_version)
        && (game_version != "1.7.10" || version_numbers(build) >= vec![10, 13, 1, 1217])
}

/// Refuses a loader that cannot be installed for a game version. `requested`
/// is the build asked for, or empty or `latest` when the list decides. An
/// install that fetches the game first asks here, before its first download.
pub(crate) fn refuse_unsupported_build(loader: &str, game_version: &str, requested: &str) -> Result<(), String> {
    let requested = requested.trim();
    let supported = if requested.is_empty() || requested == "latest" {
        forge_supported(game_version)
    } else {
        forge_build_supported(game_version, requested)
    };
    if loader == "forge" && !supported {
        return Err(LOADER_BUILD_UNSUPPORTED.into());
    }
    Ok(())
}

/// Whether `id` is build `number`. Forge put its branch after the number of
/// many old builds (`10.13.4.1614-1.7.10`), while its promotions and modpacks
/// give the number alone.
pub(crate) fn is_forge_build(id: &str, number: &str) -> bool {
    id.strip_prefix(number).is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

fn pinned_build<'a>(loader: &str, choices: &'a [LoaderVersion], requested: &str) -> Option<&'a LoaderVersion> {
    choices.iter().find(|v| v.id == requested)
        .or_else(|| choices.iter().find(|v| loader == "forge" && is_forge_build(&v.id, requested)))
}

/// The build an install uses, settled before anything is downloaded.
fn choose_loader_version(
    loader: &str,
    game_version: &str,
    choices: &[LoaderVersion],
    requested: &str,
) -> Result<String, String> {
    let latest = requested.is_empty() || requested == "latest";
    let choice = if latest {
        choices.iter().find(|v| v.recommended && v.supported)
            .or_else(|| choices.iter().find(|v| v.supported))
            .or_else(|| choices.first())
            .ok_or("此游戏版本没有可安装的加载器版本")?
    } else {
        validate_id(requested)?;
        pinned_build(loader, choices, requested).ok_or_else(|| {
            loader_version_unavailable(
                loader,
                game_version,
                requested,
                "所选加载器版本不在对应游戏版本的官方列表中",
            )
        })?
    };
    if !choice.supported {
        return Err(LOADER_BUILD_UNSUPPORTED.into());
    }
    Ok(choice.id.clone())
}

fn mark_forge_versions(game_version: &str, promotions: Option<&Value>, versions: &mut [LoaderVersion]) {
    let recommended = promotions.and_then(|p| p["promos"][format!("{game_version}-recommended")].as_str());
    for version in versions {
        version.supported = forge_build_supported(game_version, &version.id);
        version.recommended = version.supported && recommended.is_some_and(|number| is_forge_build(&version.id, number));
    }
}

fn neo_prefix(game_version: &str) -> String {
    let value = game_version.strip_prefix("1.").unwrap_or(game_version);
    if value.contains('.') {
        format!("{value}.")
    } else {
        format!("{value}.0.")
    }
}

fn maven_versions(bytes: &[u8], prefix: &str, strip: bool) -> Result<Vec<LoaderVersion>, String> {
    let xml = std::str::from_utf8(bytes).map_err(|_| "Maven 元数据编码无效")?;
    let pattern = regex::Regex::new(r"<version>([^<]+)</version>").map_err(|e| e.to_string())?;
    let mut results = Vec::new();
    let mut parsed = false;
    for capture in pattern.captures_iter(xml) {
        parsed = true;
        let coordinate = capture[1].trim();
        if let Some(rest) = coordinate.strip_prefix(prefix) {
            let id = if strip { rest } else { coordinate };
            validate_id(id)?;
            results.push(LoaderVersion {id:id.into(),stable:!id.contains("beta") && !id.contains("alpha"),recommended:false, supported:true});
        }
    }
    if !parsed {
        return Err("Maven 元数据缺少版本列表".into());
    }
    Ok(results)
}

async fn loader_versions_fallback<F>(
    primary: impl std::future::Future<Output = Result<Vec<LoaderVersion>, String>>,
    fallback: impl FnOnce() -> F,
) -> Result<Vec<LoaderVersion>, String>
where F: std::future::Future<Output = Result<Vec<LoaderVersion>, String>>,
{
    let first = primary.await;
    if first.as_ref().is_ok_and(|versions| !versions.is_empty()) {
        return first;
    }
    match (first, fallback().await) {
        (_, Ok(versions)) => Ok(versions),
        (Ok(empty), Err(_)) => Ok(empty),
        (Err(first), Err(second)) => Err(format!("NeoForge 版本列表获取失败：{first}；{second}")),
    }
}

pub async fn loader_versions(
    state: &LauncherState,
    loader: &str,
    game_version: &str,
    pin: Option<&str>,
) -> Result<Vec<LoaderVersion>, String> {
    loader_name(loader)?;
    validate_id(game_version)?;
    let accept_mirror = |versions: &[LoaderVersion]| pin.is_none_or(|id| pinned_build(loader, versions, id).is_some());
    // A list request; the install path cancels it through controlled_loader_fetch.
    let source = crate::source_select::passive_download_source(state, &state.snapshot()?.config.download_source).await?;
    let mut result;
    match loader {
        "fabric" | "quilt" => {
            let base = if loader == "fabric" {
                "https://meta.fabricmc.net/v2"
            } else {
                "https://meta.quiltmc.org/v3"
            };
            result = minecraft::fetch_loader_versions(
                state,
                &format!("{base}/versions/loader/{game_version}"),
                16 * 1024 * 1024,
                &source,
                accept_mirror,
                |bytes| {
                    let metadata = minecraft::parse_json(bytes)?;
                    let mut versions = Vec::new();
                    for item in metadata.as_array().ok_or("加载器版本列表无效")? {
                        let Some(id) = item["loader"]["version"].as_str() else { continue; };
                        validate_id(id)?;
                        let stable = item["loader"]["stable"].as_bool().unwrap_or(!id.contains("beta") && !id.contains("alpha"));
                        versions.push(LoaderVersion {id:id.into(), stable, recommended:false, supported:true});
                    }
                    Ok(versions)
                },
            ).await?;
        }
        "forge" => {
            result = minecraft::fetch_loader_versions(
                state,
                "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
                16 * 1024 * 1024,
                &source,
                accept_mirror,
                |xml| maven_versions(xml, &format!("{game_version}-"), true),
            ).await?;
            let promotions = minecraft::fetch_bytes(
                state.client()?,
                "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
                2 * 1024 * 1024,
            )
            .await
            .ok()
            .and_then(|b| minecraft::parse_json(&b).ok());
            mark_forge_versions(game_version, promotions.as_ref(), &mut result);
        }
        "neoforge" => {
            if game_version == "1.20.1" {
                result = minecraft::fetch_loader_versions(
                    state,
                    "https://maven.neoforged.net/releases/net/neoforged/forge/maven-metadata.xml",
                    16 * 1024 * 1024,
                    &source,
                    accept_mirror,
                    |xml| maven_versions(xml, "1.20.1-", true),
                ).await?;
            } else {
                let official = || async {
                    let bytes = minecraft::fetch_bytes(
                        state.client()?,
                        "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge",
                        8 * 1024 * 1024,
                    ).await?;
                    let metadata = minecraft::parse_json(&bytes)?;
                    let prefix = neo_prefix(game_version);
                    let mut versions = Vec::new();
                    for id in metadata["versions"].as_array().ok_or("NeoForge Maven 版本列表无效")?
                        .iter().filter_map(Value::as_str).filter(|id| id.starts_with(&prefix))
                    {
                        validate_id(id)?;
                        versions.push(LoaderVersion { id: id.into(), stable: !id.contains("beta") && !id.contains("alpha"), recommended: false, supported: true });
                    }
                    Ok(versions)
                };
                let xml = || async {
                    minecraft::fetch_loader_versions(
                        state,
                        "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml",
                        16 * 1024 * 1024,
                        &source,
                        accept_mirror,
                        |xml| maven_versions(xml, &neo_prefix(game_version), false),
                    ).await
                };
                result = match source.as_str() {
                    "bmclapi" => loader_versions_fallback(xml(), official).await?,
                    "auto" => loader_versions_fallback(official(), xml).await?,
                    _ => official().await?,
                };
            }
        }
        "optifine" => {
            if source == "official" {
                result = Vec::new();
            } else {
                let url = format!("https://bmclapi2.bangbang93.com/optifine/{game_version}");
                let bytes = minecraft::fetch_bytes(state.client()?, &url, 4 * 1024 * 1024).await?;
                result = optifine_bmclapi_versions(&bytes)?
                    .into_iter()
                    .map(|(_, _, version)| version)
                    .collect();
            }
        }
        _ => unreachable!(),
    }
    let mut seen = HashSet::new();
    result.retain(|version| seen.insert(version.id.clone()));
    order_loader_versions(loader, &mut result);
    Ok(result)
}

#[tauri::command]
pub async fn list_loader_versions(
    state: State<'_, Arc<LauncherState>>,
    loader: String,
    game_version: String,
    request_id: Option<String>,
) -> Result<Vec<LoaderVersion>, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let mut versions = loader_versions(&state, &loader, &game_version, None).await?;
            versions.truncate(200);
            Ok(versions)
        })
        .await
}

fn set_library_artifact(library: &mut Value, artifact: Value) -> Result<(), String> {
    let downloads = library.as_object_mut().ok_or("依赖列表无效")?
        .entry("downloads").or_insert_with(|| json!({}));
    downloads.as_object_mut().ok_or("依赖列表无效")?.insert("artifact".into(), artifact);
    Ok(())
}

fn applicable_library_count(profile: &Value) -> usize {
    profile["libraries"].as_array().map_or(0, |libraries| {
        libraries.iter().filter(|library| minecraft::rules_allow(library.get("rules"))).count()
    })
}

/// Keep sidecar checksums in new profiles so offline launches can verify the libraries.
async fn prepare_profile(
    state: &LauncherState,
    profile: &mut Value,
    libraries: &Path,
    existing_libraries: Option<&Path>,
    mut done: usize,
    total: usize,
    progress: &LibraryProgress<'_>,
) -> Result<Vec<Download>, String> {
    let mut verified = Vec::new();
    let id = profile["id"]
        .as_str()
        .ok_or("加载器配置缺少 ID")?
        .to_owned();
    let values = profile.get_mut("libraries")
        .and_then(Value::as_array_mut)
        .ok_or("加载器配置缺少依赖库数组")?;
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    for library in values {
        state.control.checkpoint().await?;
        if !minecraft::rules_allow(library.get("rules")) {
            continue;
        }
        let artifact = minecraft::resolve_library_download(
            state, library, libraries, existing_libraries, "official", &minecraft::identity_url,
        ).await?;
        let native = minecraft::native_download(library, libraries)?.map(|file| (file, None));
        for (ordinary, download) in [(true, artifact), (false, native)] {
            let Some((download, sidecar)) = download else { continue };
            let relative = download.path.strip_prefix(libraries)
                .map_err(|_| "加载器依赖路径越界")?
                .to_string_lossy()
                .replace('\\', "/");
            // Only a retained profile can rely on extra libraries outside the stage.
            if let Some(cache) = existing_libraries.filter(|_| !download.path.exists()) {
                let cached = Download { path: safe_join(cache, &relative)?, ..download.clone() };
                if minecraft::file_valid(&cached).await? {
                    minecraft::cache_verified_library(sidecar.as_deref(), &download.sha1).await;
                    continue;
                }
            }
            minecraft::ensure_loader_download(state, &download, &source, Some(&state.control)).await?;
            if ordinary {
                minecraft::cache_verified_library(sidecar.as_deref(), &download.sha1).await;
                let size = fs::metadata(&download.path).map_err(|e| e.to_string())?.len();
                set_library_artifact(library, json!({
                    "path":relative,"url":download.url,"sha1":download.sha1,"size":size
                }))?;
            }
            verified.push(download);
        }
        done += 1;
        progress(&id, done, total);
    }
    Ok(verified)
}

type LibraryProgress<'a> = dyn Fn(&str, usize, usize) + Send + Sync + 'a;

/// Reports library verification as the install's progress in the window.
fn library_progress<'a>(
    app: &'a AppHandle,
    state: &'a LauncherState,
) -> impl Fn(&str, usize, usize) + Send + Sync + 'a {
    move |id, done, total| {
        minecraft::progress(
            app,
            state,
            id,
            "loader-libraries",
            done,
            total,
            0,
            0,
            format!("验证加载器依赖 {done}/{total}"),
        )
    }
}

fn compatible_loader_profile(existing: &Value, profile: &Value) -> bool {
    let Some(game) = profile["inheritsFrom"].as_str() else { return false };
    if existing["id"] != profile["id"] || existing["mainClass"] != profile["mainClass"]
        || validate_profile(existing, game).is_err()
    {
        return false;
    }

    let metadata = &profile["launcherMetadata"];
    let Some(version) = metadata["loaderVersion"].as_str() else { return false };
    let coordinate = match metadata["loader"].as_str() {
        Some("fabric") => format!("net.fabricmc:fabric-loader:{version}"),
        Some("quilt") => format!("org.quiltmc:quilt-loader:{version}"),
        Some("forge") => format!("net.minecraftforge:forge:{game}-{version}"),
        Some("neoforge") if game == "1.20.1" => format!("net.neoforged:forge:{game}-{version}"),
        Some("neoforge") => format!("net.neoforged:neoforge:{version}"),
        Some("optifine") => format!("optifine:OptiFine:{game}_{version}"),
        _ => return false,
    };
    let Some(libraries) = existing["libraries"].as_array() else { return false };
    if metadata["loader"] == "forge" {
        // Old Forge publishes neither the unclassified jar nor its .sha1 file.
        let embedded = profile["libraries"].as_array().and_then(|entries| entries.iter().find(|entry| {
            entry["name"] == coordinate && entry["downloads"]["artifact"]["url"] == ""
        }));
        if let Some(entry) = embedded {
            let Some(hash) = entry["downloads"]["artifact"]["sha1"].as_str() else { return false };
            return libraries.iter().any(|library| library["name"] == coordinate
                && library["downloads"]["artifact"]["size"] == entry["downloads"]["artifact"]["size"]
                && library["downloads"]["artifact"]["sha1"].as_str().is_some_and(|sha1| sha1.eq_ignore_ascii_case(hash)));
        }
    }
    libraries.iter().any(|library| {
        let Some(name) = library["name"].as_str() else { return false };
        let name = name.strip_suffix("@jar").unwrap_or(name);
        matches!(name.strip_prefix(coordinate.as_str()), Some("" | ":client" | ":universal"))
    })
}

fn existing_loader_profile(root: &Path, profile: &Value) -> Result<Option<Value>, String> {
    let id = profile["id"].as_str().ok_or("加载器版本 ID 缺失")?;
    Ok(loader_destination(root, id)?.filter(|existing| compatible_loader_profile(existing, profile)))
}

// The installer supplies the final id, so check again at publication.
fn loader_destination(root: &Path, id: &str) -> Result<Option<Value>, String> {
    validate_id(id)?;
    let path = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    if !path.is_file() {
        return Ok(None);
    }
    // Oversized or broken profiles must remain repairable by reinstalling.
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(LIMIT + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > LIMIT {
        return Ok(None);
    }
    let existing = minecraft::parse_json(&bytes).ok().map(crate::merged_profile::normalized);
    if existing.as_ref().is_some_and(crate::merged_profile::is_complete) {
        return Err(format!("{}{id}", crate::errors::PROFILE_CONFLICT_PREFIX));
    }
    Ok(existing)
}

pub(crate) fn check_loader_destination(root: &Path, loader: &str, game: &str, build: &str) -> Result<(), String> {
    let id = match loader {
        "fabric" | "quilt" => format!("{loader}-loader-{build}-{game}"),
        "optifine" => format!("{game}-OptiFine_{build}"),
        "neoforge" if game != "1.20.1" => format!("neoforge-{build}"),
        "forge" | "neoforge" => {
            if loader == "forge" && version_numbers(game) < vec![1, 13] {
                // Legacy Forge installers choose their exact version id. It is
                // checked once the installer declares it, and again at publication.
                return Ok(());
            }
            format!("{game}-forge-{build}")
        }
        _ => return Ok(()),
    };
    loader_destination(root, &id).map(|_| ())
}

fn check_declared_loader_destination(root: &Path, profile: &Value) -> Result<(), String> {
    let id = profile["id"].as_str().ok_or("加载器版本 ID 缺失")?;
    loader_destination(root, id).map(|_| ())
}

async fn prepare_loader_profiles(
    state: &LauncherState,
    root: &Path,
    stage: Option<&Path>,
    profile: &mut Value,
    progress: &LibraryProgress<'_>,
) -> Result<Vec<Download>, String> {
    let libraries = safe_join(stage.unwrap_or(root), "libraries")?;
    let existing = existing_loader_profile(root, profile)?;
    // Both profiles report to the same loader-libraries stage.
    let first = applicable_library_count(profile);
    let total = first + existing.as_ref().map_or(0, applicable_library_count);
    let mut verified = prepare_profile(state, profile, &libraries, None, 0, total, progress).await?;
    if let Some(mut existing) = existing {
        let live = safe_join(root, "libraries")?;
        verified.extend(prepare_profile(
            state, &mut existing, &libraries, stage.map(|_| live.as_path()), first, total, progress,
        ).await?);
    }
    Ok(verified)
}

/// Publish a loader profile at `versions/<id>/<id>.json`. A profile it
/// replaces (possibly another launcher's) is kept in the launcher's data
/// folder, never as a `.json.backup-*` beside the live profile.
fn write_profile(state: &LauncherState, root: &Path, profile: &Value) -> Result<String, String> {
    let id = profile["id"].as_str().ok_or("加载器版本 ID 缺失")?;
    validate_id(id)?;
    crate::instances::require_version_available(state, root, id)?;
    let destination = safe_join(root, &format!("versions/{id}/{id}.json"))?;
    fs::create_dir_all(destination.parent().ok_or("版本路径无效")?).map_err(|e| e.to_string())?;
    let mut repaired = None;
    if destination.is_file() {
        if let Some(mut existing) = existing_loader_profile(root, profile)? {
            if profile["launcherMetadata"]["loader"] != "optifine" {
                return Ok(id.into());
            }
            // Only generated entries must follow the files just published.
            let libraries = existing["libraries"].as_array_mut().ok_or("依赖列表无效")?;
            let mut changed = false;
            for generated in profile["libraries"].as_array().into_iter().flatten() {
                let artifact = &generated["downloads"]["artifact"];
                if artifact["url"] != "" {
                    continue;
                }
                let key = minecraft::library_key(generated);
                let mut found = false;
                for library in libraries.iter_mut().filter(|entry| minecraft::library_key(entry) == key) {
                    found = true;
                    if library["name"] != generated["name"] {
                        library["name"] = generated["name"].clone();
                        changed = true;
                    }
                    let saved = &mut library["downloads"]["artifact"];
                    for field in ["path", "sha1", "size", "url"] {
                        if saved[field] != artifact[field] {
                            saved[field] = artifact[field].clone();
                            changed = true;
                        }
                    }
                }
                if !found {
                    libraries.push(generated.clone());
                    changed = true;
                }
            }
            if !changed {
                return Ok(id.into());
            }
            repaired = Some(existing);
        }
        crate::commands::keep_profile_backup(
            &state.data_dir,
            id,
            &uuid::Uuid::new_v4().to_string(),
            &destination,
        )
        .map_err(|e| format!("备份现有加载器配置失败：{e}"))?;
    }
    let temporary = destination.with_extension(format!("json-{}.tmp", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(repaired.as_ref().unwrap_or(profile)).map_err(|e| e.to_string())?;
    if let Err(error) = fs::write(&temporary, bytes).and_then(|_| fs::rename(&temporary, destination)) {
        let _ = fs::remove_file(temporary);
        return Err(error.to_string());
    }
    Ok(id.into())
}

fn validate_profile(profile: &Value, game_version: &str) -> Result<(), String> {
    validate_id(profile["id"].as_str().ok_or("加载器 profile 缺少 ID")?)?;
    if profile["inheritsFrom"].as_str() != Some(game_version) {
        return Err("加载器 profile 的原版依赖与所选版本不一致".into());
    }
    let main_class = profile["mainClass"]
        .as_str()
        .ok_or("加载器 profile 缺少主类")?;
    if main_class.is_empty()
        || main_class
            .chars()
            .any(|c| !(c.is_ascii_alphanumeric() || "._$".contains(c)))
    {
        return Err("加载器主类格式无效".into());
    }
    let libraries = profile["libraries"].as_array().ok_or("加载器未提供依赖列表")?;
    for library in libraries {
        if !library.is_object()
            || library.get("name").is_some_and(|name| !name.is_string())
            || (library["name"].as_str().unwrap_or("").is_empty()
                && library["downloads"]["artifact"]["path"].as_str().unwrap_or("").is_empty())
            || library.get("natives").is_some_and(|value| !value.is_object())
        {
            return Err("依赖列表无效".into());
        }
        if let Some(downloads) = library.get("downloads") {
            let downloads = downloads.as_object().ok_or("依赖列表无效")?;
            if downloads.get("artifact").is_some_and(|artifact| !artifact.is_object())
                || downloads.get("classifiers").is_some_and(|entries| {
                    !entries.as_object().is_some_and(|entries| entries.values().all(Value::is_object))
                })
            {
                return Err("依赖列表无效".into());
            }
        }
    }
    Ok(())
}

async fn lightweight_loader(
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    game_version: &str,
    version: &str,
    root: &Path,
) -> Result<String, String> {
    let base = if loader == "fabric" {
        "https://meta.fabricmc.net/v2"
    } else {
        "https://meta.quiltmc.org/v3"
    };
    let url = format!("{base}/versions/loader/{game_version}/{version}/profile/json");
    let bytes = controlled_loader_fetch(&state.control, minecraft::fetch_bytes(state.client()?, &url, 8 * 1024 * 1024))
        .await
        .map_err(|error| unavailable_version(loader, game_version, version, error))?;
    let mut profile = minecraft::parse_json(&bytes)?;
    validate_profile(&profile, game_version)?;
    let class = profile["mainClass"].as_str().unwrap_or_default();
    let expected = if loader == "fabric" {
        "net.fabricmc."
    } else {
        "org.quiltmc."
    };
    if !class.starts_with(expected) {
        return Err("加载器官方 API 返回了非预期启动入口".into());
    }
    profile.as_object_mut().ok_or("加载器 profile 缺少 ID")?.insert("launcherMetadata".into(), json!({
        "source":url,"loader":loader,"loaderVersion":version,"officialVanillaBase":game_version
    }));
    prepare_loader_profiles(state, root, None, &mut profile, &library_progress(app, state)).await?;
    state.control.checkpoint().await?;
    write_profile(state, root, &profile)
}

fn read_zip_json(path: &Path, name: &str) -> Result<Value, String> {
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
    minecraft::parse_json(&bytes)
}

fn installer_cache_path(root: &Path, file: &str, digest: &str, source: &str) -> Result<PathBuf, String> {
    if !minecraft::valid_sha1(digest) {
        return Err("官方安装器校验值无效，请切换到官方源重试".into());
    }
    let lane = match source {
        "official" => "official",
        "auto" | "bmclapi" => "verified-mirror",
        _ => return Err("下载源无效".into()),
    };
    safe_join(root, &format!("installers/cache/{lane}/{digest}/{file}"))
}

async fn controlled_loader_fetch<T>(
    control: &crate::downloads::DownloadControl,
    request: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    control.checkpoint().await?;
    crate::download_io::cancellable(Some(control), request).await?
}

async fn installer_jar(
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
    let checksum = controlled_loader_fetch(&state.control, minecraft::fetch_official_installer_sha1(state.client()?, &url))
        .await
        .map_err(|error| unavailable_version(loader, game_version, version, error))?;
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    let download = Download {
        path: installer_cache_path(&state.data_dir, &file, &checksum, &source)?,
        url,
        sha1: checksum,
        size: None,
    };
    minecraft::ensure_loader_download(state, &download, &source, Some(&state.control)).await?;
    Ok(download.path)
}

async fn read_process_output<R: tokio::io::AsyncRead + Unpin>(
    reader: R,
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    level: &str,
) -> Result<(), String> {
    let mut lines = BufReader::new(reader);
    while let Some(line) = minecraft::next_process_line(&mut lines).await? {
        minecraft::log(app, state, level, format!("[{loader} installer] {line}"));
    }
    Ok(())
}

async fn wait_for_installer(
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

fn installer_command(java: &Path, jar: &Path, stage: &Path, temp: &Path, proxy: &crate::network::Settings) -> Result<tokio::process::Command, String> {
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

/// A loader version its publisher does not have for this game version, said as
/// such: it was withdrawn after the list was read, or a modpack asks for one
/// that never existed. Any other failure stays as it was.
fn unavailable_version(loader: &str, game_version: &str, version: &str, error: String) -> String {
    if !minecraft::missing_on_service(&error) {
        return error;
    }
    loader_version_unavailable(loader, game_version, version, &error)
}

fn loader_version_unavailable(loader: &str, game_version: &str, version: &str, technical: &str) -> String {
    format!(
        "{}{}\t{version}\t{game_version}\t{technical}",
        crate::errors::LOADER_VERSION_UNAVAILABLE_PREFIX,
        loader_display_name(loader),
    )
}

fn loader_display_name(loader: &str) -> &str {
    match loader {
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        "optifine" => "OptiFine",
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        _ => loader,
    }
}

fn loader_installer_failure(loader: &str, code: Option<i32>) -> String {
    let technical = format!("{loader} 安装器失败，退出码 {code:?}；详见启动器日志");
    format!(
        "{}{}\t{}\t{technical}",
        crate::errors::LOADER_INSTALLER_FAILED_PREFIX,
        loader_display_name(loader),
        code.map(|value| value.to_string()).unwrap_or_default(),
    )
}

fn loader_installer_timeout(loader: &str, minutes: u32) -> String {
    let technical = format!("加载器安装器运行超过 {minutes} 分钟，已终止；详见启动器日志");
    format!(
        "{}{}\t{minutes}\t{technical}",
        crate::errors::LOADER_INSTALLER_TIMEOUT_PREFIX,
        loader_display_name(loader),
    )
}

fn optifine_patcher_failure(code: Option<i32>) -> String {
    let technical = format!("OptiFine Patcher 失败，退出码 {code:?}");
    format!(
        "{}OptiFine\t{}\t{technical}",
        crate::errors::LOADER_INSTALLER_FAILED_PREFIX,
        code.map(|value| value.to_string()).unwrap_or_default(),
    )
}

fn optifine_patcher_timeout(minutes: u32) -> String {
    format!(
        "{}OptiFine\t{minutes}\tOptiFine Patcher 运行超时，已终止",
        crate::errors::LOADER_INSTALLER_TIMEOUT_PREFIX,
    )
}

fn loader_log_message(error: &str) -> String {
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
fn log_loader_error(app: &AppHandle, state: &LauncherState, error: &str) {
    let message = loader_log_message(error);
    minecraft::log(app, state, "error", message);
}

async fn run_installer(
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
struct PublishedLibraries(Vec<(PathBuf, Option<PathBuf>)>);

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
async fn commit_staged_libraries(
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
            let Some(sha1) = artifact["sha1"].as_str().filter(|hash| minecraft::valid_sha1(hash))
                .or_else(|| library["sha1"].as_str().filter(|hash| minecraft::valid_sha1(hash)))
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
        if !minecraft::file_valid(&file).await? {
            return Err("SHA-1 或文件大小校验失败".into());
        }
        if !checked.insert(source.clone()) {
            continue;
        }
        let live = Download { path: safe_join(&destination_root, &relative)?, ..file };
        if !minecraft::file_valid(&live).await? {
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
            if !minecraft::file_valid(&Download { path: temporary, ..live }).await? {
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
            crate::modpacks::pack_update::at(root, "library");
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
fn installer_seed_downloads(stage: &Path, profile: &Value) -> Result<(Vec<Download>, usize), String> {
    let libraries_root = safe_join(stage, "libraries")?;
    let Some(libraries) = profile["libraries"].as_array() else {
        return Ok((Vec::new(), 0));
    };
    let mut files = Vec::new();
    let mut untrusted = 0;
    for library in libraries {
        let artifact = &library["downloads"]["artifact"];
        let url = artifact["url"].as_str().filter(|url| !url.is_empty());
        if url.is_some_and(|url| crate::storage::trusted_url(url).is_err()) {
            untrusted += 1;
            continue;
        }
        if artifact["sha1"].as_str().is_some_and(minecraft::valid_sha1)
            && artifact["path"].as_str().is_some()
            && url.is_some()
            && artifact["size"].as_u64().is_some()
        {
            files.push(minecraft::download_from(artifact, &libraries_root, None)?);
        }
    }
    Ok((files, untrusted))
}

async fn preseed_installer_libraries(state: &LauncherState, stage: &Path, profile: &Value) -> Result<(), String> {
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    if source != "official" {
        // Check every explicit artifact path before downloading any of them.
        let (files, untrusted) = installer_seed_downloads(stage, profile)?;
        if untrusted > 0 {
            minecraft::record_loader_warning(&state.data_dir, &format!(
                "{untrusted} installer libraries declare a download address outside the allowlist; the installer fetches them itself"
            ));
        }
        for file in files {
            state.control.checkpoint().await?;
            minecraft::ensure_loader_download(state, &file, &source, Some(&state.control)).await?;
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
    let base_bytes = minecraft::verified_profile_bytes(state, root, game_version).await?;
    fs::write(base_json, &base_bytes).map_err(|e| e.to_string())
}

/// What an installer in Forge's old layout holds (up to 1.12.2-14.23.5.2847):
/// one file with the whole version profile, and the loader's own jar beside it.
/// There is nothing to run, so the launcher reads it instead of starting it.
struct OldInstaller {
    profile: Value,
    /// The loader's jar in the installer, its Maven name, and its place under `libraries`.
    jar_entry: String,
    jar_name: String,
    jar_path: String,
}

const OLD_INSTALLER_INVALID: &str = "官方安装器的旧版安装信息无效";

fn old_installer_profile(installer: &Value, game_version: &str, version: &str) -> Result<OldInstaller, String> {
    let install = &installer["install"];
    if install["minecraft"].as_str() != Some(game_version) {
        return Err("官方安装器的 Minecraft 依赖与请求版本不一致".into());
    }
    let jar_name = format!("net.minecraftforge:forge:{game_version}-{version}");
    if install["path"].as_str() != Some(&jar_name) {
        return Err("官方安装器的加载器版本与请求版本不一致".into());
    }
    let jar_path = minecraft::maven_path(&jar_name)?;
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
        let checksum = checksum.as_str().filter(|hash| minecraft::valid_sha1(hash))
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
    libraries.retain(|library| !minecraft::native_only(library));
    if libraries.iter().filter(|library| library["name"].as_str() == Some(&jar_name)).count() != 1 {
        return Err(OLD_INSTALLER_INVALID.into());
    }
    Ok(OldInstaller { profile, jar_entry, jar_name, jar_path })
}

/// Puts the loader's jar at its Maven path in the stage and returns the profile
/// with that file's checksum.
fn stage_old_installer(jar: &Path, stage: &Path, old: OldInstaller) -> Result<Value, String> {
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

async fn finish_old_installer(
    state: &LauncherState,
    stage: &Path,
    root: &Path,
    mut profile: Value,
    progress: &LibraryProgress<'_>,
) -> Result<String, String> {
    let verified = prepare_loader_profiles(state, root, Some(stage), &mut profile, progress).await?;
    commit_staged_libraries(state, stage, root, &profile, verified, &[]).await
}

fn loader_stage(state: &LauncherState, loader: &str) -> Result<crate::instances::StagingDirectory, String> {
    crate::instances::StagingDirectory::create(safe_join(
        &state.data_dir,
        &format!("installers/staging/{loader}-{}", uuid::Uuid::new_v4()),
    )?)
}

fn is_old_forge_installer(loader: &str, installer: &Value) -> bool {
    loader == "forge" && installer.get("install").is_some()
}

async fn heavyweight_loader(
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
        minecraft::prepared_client_jar(base, root, game_version)?,
        safe_join(
            stage,
            &format!("versions/{game_version}/{game_version}.jar"),
        )?,
    )
    .map_err(|e| e.to_string())?;
    fs::write(stage.join("launcher_profiles.json"), b"{\"profiles\":{}}")
        .map_err(|e| e.to_string())?;
    let java =
        minecraft::select_or_install_java(state, app, &state.snapshot()?.config, base, minecraft::JavaUse::Installer).await?;
    minecraft::log(
        app,
        state,
        "info",
        format!(
            "在独立暂存目录运行 {loader} 官方安装器：{}",
            stage.display()
        ),
    );
    minecraft::progress(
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

fn installer_library_path(libraries: &Path, library: &Value) -> Result<PathBuf, String> {
    let relative = match library["downloads"]["artifact"]["path"].as_str() {
        Some(path) => path.to_owned(),
        None => minecraft::maven_path(library["name"].as_str().ok_or("依赖库缺少名称")?)?,
    };
    safe_join(libraries, &relative)
}

fn library_has_download(library: &Value) -> bool {
    let artifact = &library["downloads"]["artifact"];
    if artifact["url"].as_str().is_some_and(|url| !url.is_empty()) {
        return true;
    }
    // Hashed artifacts use only their own URL. Legacy Maven entries default to Mojang.
    !artifact["sha1"].as_str().is_some_and(minecraft::valid_sha1)
        && library["url"].as_str().is_none_or(|base| !base.is_empty())
}

fn processor_value<'a>(installer: &'a Value, value: &'a str) -> Option<&'a str> {
    match value.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        Some(key) => installer["data"][key]["client"].as_str(),
        None => Some(value),
    }
}

fn verify_installer_outputs(stage: &Path, installer: &Value, profile: &Value, expected: &Value) -> Result<(), String> {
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
            if !minecraft::rules_allow(library.get("rules")) {
                continue;
            }
            if !minecraft::native_only(library) {
                let path = installer_library_path(&libraries, library)?;
                if !library_has_download(library) {
                    require(&path)?;
                }
            }
            if let Some(native) = minecraft::native_classifier(library)? {
                if native["url"].as_str().is_none_or(str::is_empty) {
                    let path = native["path"].as_str().ok_or(incomplete)?;
                    require(&safe_join(&libraries, path)?)?;
                }
                minecraft::download_from(native, &libraries, None)?;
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
                safe_join(&libraries, &minecraft::maven_path(name)?)?
            } else if let Some(relative) = value.strip_prefix("{LIBRARY_DIR}/") {
                safe_join(&libraries, relative)?
            } else {
                safe_join(stage, value.strip_prefix("{ROOT}/").unwrap_or(&value))?
            };
            require(&path)?;
            if let Some(hash) = hash.and_then(|value| processor_value(installer, value)) {
                let hash = hash.trim_matches(['\'', '"']);
                if minecraft::valid_sha1(hash) && !sha1_file(&path).map_err(|_| incomplete)?.eq_ignore_ascii_case(hash) {
                    return Err(incomplete.into());
                }
            }
        }
    }
    Ok(())
}

async fn finish_official_installer(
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
    let mut profile = minecraft::parse_json(&fs::read(output).map_err(|_| incomplete)?)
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

fn sha1_file(path: &Path) -> Result<String, String> {
    let mut input = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha1::new();
    let mut buffer = [0; 128 * 1024];
    loop {
        let n = input.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// A library produced by the loader installer itself. An empty URL is the
/// generated-file marker: prepare_profile verifies the existing SHA-1 and size
/// and must not try to fetch a sidecar or file for it.
fn generated_artifact(path: &Path, libraries: &Path) -> Result<Value, String> {
    let relative = path
        .strip_prefix(libraries)
        .map_err(|_| "加载器生成文件不在暂存依赖目录中")?
        .to_string_lossy()
        .replace('\\', "/");
    if relative.is_empty() {
        return Err("加载器生成文件路径无效".into());
    }
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size == 0 {
        return Err("加载器生成文件为空".into());
    }
    Ok(json!({
        "path": relative,
        "sha1": sha1_file(path)?,
        "size": size,
        "url": ""
    }))
}

fn attach_optifine_artifacts(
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
fn optifine_library_path(stage: &Path, info: &OptifineJarInfo) -> Result<PathBuf, String> {
    safe_join(
        stage,
        &format!(
            "libraries/optifine/OptiFine/{0}_{1}/OptiFine-{0}_{1}.jar",
            info.mc_version, info.edition
        ),
    )
}

/// Where the launchwrapper bundled in the installer is extracted inside a stage.
fn launchwrapper_library_path(stage: &Path, version: &str) -> Result<PathBuf, String> {
    safe_join(
        stage,
        &format!("libraries/optifine/launchwrapper-of/{version}/launchwrapper-of-{version}.jar"),
    )
}

/// Runs OptiFine's own Patcher and writes the profile. Only the local import
/// calls it: OptiFine is never downloaded (OPTIFINE_ONLINE_UNAVAILABLE).
async fn install_optifine_from_jar(
    state: &LauncherState,
    app: &AppHandle,
    jar_path: &Path,
    info: &OptifineJarInfo,
    root: &Path,
    base: &Value,
) -> Result<String, String> {
    let stage = crate::instances::StagingDirectory::create(safe_join(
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
    let vanilla_jar = minecraft::prepared_client_jar(base, root, &info.mc_version)?;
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
        minecraft::select_or_install_java(state, app, &state.snapshot()?.config, base, minecraft::JavaUse::Installer).await?;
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

    minecraft::progress(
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
async fn finish_optifine_install(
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
    validate_profile(&profile, &info.mc_version)?;
    let total = applicable_library_count(&profile);
    let verified = prepare_profile(state, &mut profile, &stage_libraries, None, 0, total, progress).await?;
    commit_staged_libraries(state, stage, root, &profile, verified, &[]).await
}

/// Copies an OptiFine installer into `directory` as `file_name` and inspects
/// the copy under that name, not its temporary one: the Minecraft version and
/// edition are read from the file name, and a name such as `.tmp-<uuid>`
/// would fail every parse. The temporary name keeps the `.jar` suffix too.
fn stage_optifine_installer(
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

/// The Minecraft version of an OptiFine import is the one its JAR names. An
/// existing instance must already be on that version, whatever the window
/// sent; a new version only has to match the version the user picked, if any.
fn check_optifine_target(
    state: &LauncherState,
    current: Option<&crate::models::Instance>,
    info: &OptifineJarInfo,
    expected_game_version: Option<&str>,
) -> Result<(), String> {
    let target = match current {
        Some(current) => crate::instances::resolve_instance_game_version(state, current)?,
        None => match expected_game_version.map(str::trim).filter(|value| !value.is_empty()) {
            Some(version) => version.to_owned(),
            None => info.mc_version.clone(),
        },
    };
    if target != info.mc_version {
        return Err(optifine_version_mismatch(&info.mc_version, &target));
    }
    // Importing into an instance switches its loader: refused before the task
    // starts when the instance's profile is shared, like any other switch.
    if let Some(current) = current {
        crate::commands::require_switchable_instance(state, current, &target)?;
    }
    let root = crate::processes::configured_game_root(Path::new(&state.snapshot()?.config.game_directory))?;
    check_loader_destination(&root, "optifine", &target, &info.edition)
}

/// `skip_backup` is the window's second, explicit choice after the backup
/// before switching an instance to OptiFine was refused.
#[tauri::command]
pub async fn install_optifine_installer(
    app: AppHandle,
    window: tauri::WebviewWindow,
    grants: State<'_, PathGrants>,
    state: State<'_, Arc<LauncherState>>,
    path: String,
    expected_game_version: Option<String>,
    instance_id: Option<String>,
    skip_backup: Option<bool>,
    request_id: Option<String>,
) -> crate::errors::AppResult<LoaderInstallResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let source = grants.consume(PathUse::OptifineInstaller, &path, &window)?;
            let _guard = state
                .operation
                .try_lock()
                .map_err(|_| crate::errors::expected("已有安装或启动准备任务运行"))?;
            let mut current_instance = None;
            if let Some(ref id) = instance_id {
                crate::instances::require_no_pending_restore(&state, id)?;
                let current = crate::instances::instance(&state.snapshot()?, id)
                    .map_err(crate::errors::expected)?;
                crate::resources::require_target_stopped(&state, &current.version_id, Some(id))?;
                current_instance = Some(current);
            }
            let root = minecraft::require_install_root_stopped(&state, &state.snapshot()?.config)
                .map_err(crate::errors::expected)?;
            let info = parse_optifine_installer_jar(&source).map_err(crate::errors::expected)?;
            check_optifine_target(
                &state,
                current_instance.as_ref(),
                &info,
                expected_game_version.as_deref(),
            )
            .map_err(crate::errors::expected)?;
            let task = state
                .control
                .begin_with_display(
                    "loader",
                    &info.mc_version,
                    &format!("安装 OptiFine {}", info.edition),
                    &format!("OptiFine {}", info.edition),
                )
                .map_err(crate::errors::expected)?;
            let result = async {
                let install = async {
                    let (_, base) = minecraft::install(&state, &app, &info.mc_version).await?;
                    install_optifine_from_jar(&state, &app, &source, &info, &root, &base).await
                };
                let Some(current) = current_instance.as_ref() else {
                    return install.await.map(|version_id| LoaderInstallResult {
                        version_id,
                        loader: "optifine".into(),
                        loader_version: info.edition.clone(),
                        backup_id: None,
                    });
                };
                // Switching an instance takes its backup before the install starts,
                // so a refused backup costs nothing.
                let change = crate::instances::run_loader_switch(
                    state.inner(),
                    current,
                    crate::instances::LoaderSwitchBackup::from_window(skip_backup),
                    "optifine",
                    &info.edition,
                    async { install.await.map(|id| (id, "optifine".to_owned(), info.edition.clone())) },
                )
                .await?;
                if let Some(backup_id) = &change.backup_id {
                    minecraft::log(
                        &app,
                        &state,
                        "info",
                        format!("已为实例 {} 创建加载器切换前备份 {backup_id}", change.instance.id),
                    );
                }
                Ok::<_, String>(LoaderInstallResult {
                    version_id: change.instance.version_id,
                    loader: "optifine".into(),
                    loader_version: info.edition.clone(),
                    backup_id: change.backup_id,
                })
            }
            .await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            if let Err(error) = &result {
                // A refused backup gives the choice back, so the window can offer to
                // switch without a backup without asking for the file again.
                if error.starts_with(crate::instances::LOADER_BACKUP_FAILED_PREFIX) {
                    grants.restore(PathUse::OptifineInstaller, source.clone(), &window);
                }
                log_loader_error(&app, &state, error);
            }
            result.map_err(crate::errors::expected)
        })
        .await
}

/// Callers already holding state.operation (e.g. modpack installation) use this.
pub async fn install_loader_inner(
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    game_version: &str,
    loader_version: &str,
) -> Result<LoaderInstallResult, String> {
    // Resource and pack installs also carry their own transfer futures on the task stack.
    Box::pin(install_loader_resolving(state, app, loader, game_version, loader_version, &|_| {})).await
}

/// `resolved` hears the exact loader version before anything is installed,
/// so a task that asked for "latest" can record what it chose (U0256).
async fn install_loader_resolving(
    state: &LauncherState,
    app: &AppHandle,
    loader: &str,
    game_version: &str,
    loader_version: &str,
    resolved: &(dyn Fn(&str) + Sync),
) -> Result<LoaderInstallResult, String> {
    let version = resolve_loader_install(state, loader, game_version, loader_version).await?;
    resolved(&version);
    state.control.checkpoint().await?;
    let root = minecraft::require_install_root_stopped(state, &state.snapshot()?.config)?;
    let (_, base) = minecraft::install(state, app, game_version).await?;
    let id = match loader {
        "fabric" | "quilt" => lightweight_loader(state, app, loader, game_version, &version, &root).await?,
        "forge" | "neoforge" => heavyweight_loader(state, app, loader, game_version, &version, &root, &base).await?,
        _ => return Err(OPTIFINE_ONLINE_UNAVAILABLE.into()),
    };
    minecraft::log(
        app,
        state,
        "info",
        format!("{loader} {version} 安装完成：{id}；依赖已下载并校验"),
    );
    minecraft::progress(
        app,
        state,
        &id,
        "complete",
        1,
        1,
        0,
        0,
        format!("{loader} 安装完成"),
    );
    Ok(LoaderInstallResult {
        version_id: id,
        loader: loader.into(),
        loader_version: version,
        backup_id: None,
    })
}

/// Settles which build a loader install uses, before anything is downloaded
/// or run. OptiFine is refused first: it is never installed online.
async fn resolve_loader_install(
    state: &LauncherState,
    loader: &str,
    game_version: &str,
    loader_version: &str,
) -> Result<String, String> {
    loader_name(loader)?;
    validate_id(game_version)?;
    refuse_online_optifine(loader)?;
    refuse_unsupported_build(loader, game_version, loader_version)?;
    // Older Forge installers can be unpacked without Java.
    if loader == "neoforge" || (loader == "forge" && version_numbers(game_version) >= vec![1, 13]) {
        crate::network::Settings::from_config(&state.snapshot()?.config)
            .and_then(|proxy| proxy.installer_args())
            .map_err(|error| error.code().to_owned())?;
    }
    let pin = (!matches!(loader_version, "" | "latest")).then_some(loader_version);
    let root = crate::processes::configured_game_root(Path::new(&state.snapshot()?.config.game_directory))?;
    if let Some(build) = pin {
        check_loader_destination(&root, loader, game_version, build)?;
    }
    // Cancellation must interrupt a stalled list request and stop any fallback.
    let choices = controlled_loader_fetch(&state.control, loader_versions(state, loader, game_version, pin)).await?;
    let build = choose_loader_version(loader, game_version, &choices, loader_version)?;
    if pin != Some(build.as_str()) {
        check_loader_destination(&root, loader, game_version, &build)?;
    }
    Ok(build)
}

#[tauri::command]
pub async fn install_loader(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    loader: String,
    game_version: String,
    loader_version: String,
    request_id: Option<String>,
) -> crate::errors::AppResult<LoaderInstallResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            refuse_online_optifine(&loader).map_err(crate::errors::expected)?;
            refuse_unsupported_build(&loader, &game_version, &loader_version).map_err(crate::errors::expected)?;
            let _guard = state
                .operation
                .try_lock()
                .map_err(|_| "已有安装或启动准备任务运行")?;
            let task = state.control.begin_recorded(
                "loader",
                &game_version,
                &format!("安装 {loader}"),
                None,
                loader_retry(&loader, &game_version, &loader_version),
            )?;
            let result = install_loader_recorded(&state, &app, &task, &loader, &game_version, &loader_version).await;
            state
                .control
                .finish(&task, result.as_ref().err().map(String::as_str));
            if let Err(error) = &result {
                log_loader_error(&app, &state, error);
            }
            result.map_err(crate::errors::expected)
        })
        .await
}

fn loader_retry(loader: &str, game_version: &str, loader_version: &str) -> crate::downloads::RetryRequest {
    crate::downloads::RetryRequest::Loader {
        loader: loader.into(),
        game_version: game_version.into(),
        loader_version: loader_version.into(),
    }
}

/// Installs a loader for task `task`, recording the version it resolved.
async fn install_loader_recorded(
    state: &LauncherState,
    app: &AppHandle,
    task: &str,
    loader: &str,
    game_version: &str,
    loader_version: &str,
) -> Result<LoaderInstallResult, String> {
    let record = |version: &str| state.control.set_retry(task, Some(loader_retry(loader, game_version, version)));
    install_loader_resolving(state, app, loader, game_version, loader_version, &record).await
}

/// A loader install retried from the Downloads page: queued behind the
/// operation lock, then the same install as the interactive one.
pub(crate) async fn run_queued_loader(
    app: AppHandle,
    state: Arc<LauncherState>,
    task: String,
    loader: String,
    game_version: String,
    loader_version: String,
) {
    let result = state
        .control
        .run_queued(&state.operation, &task, || {
            install_loader_recorded(&state, &app, &task, &loader, &game_version, &loader_version)
        })
        .await;
    if let Some(Err(error)) = result {
        log_loader_error(&app, &state, &error);
    }
}

pub(crate) async fn authlib_injector(state: &LauncherState) -> Result<PathBuf, String> {
    let api = "https://authlib-injector.yushi.moe/artifact/latest.json";
    let metadata = minecraft::parse_json(
        &controlled_loader_fetch(&state.control, minecraft::fetch_bytes(state.client()?, api, 1024 * 1024)).await?,
    )?;
    let version = metadata["version"]
        .as_str()
        .ok_or("authlib-injector 缺少版本")?;
    validate_id(version)?;
    let url = metadata["download_url"]
        .as_str()
        .ok_or("authlib-injector 缺少下载地址")?;
    let parsed = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    if parsed.scheme() != "https" || parsed.host_str() != Some("authlib-injector.yushi.moe") {
        return Err("authlib-injector 官方下载地址发生变化，已拒绝未知来源".into());
    }
    let expected = metadata["checksums"]["sha256"]
        .as_str()
        .ok_or("authlib-injector 缺少 SHA256")?;
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("authlib-injector SHA256 格式错误".into());
    }
    let destination = safe_join(
        &state.data_dir,
        &format!("authlib-injector/authlib-injector-{version}.jar"),
    )?;
    if let Ok(bytes) = tokio::fs::read(&destination).await {
        if format!("{:x}", Sha256::digest(&bytes)) == expected.to_ascii_lowercase() {
            return Ok(destination);
        }
    }
    state.control.checkpoint().await?;
    let source = crate::source_select::effective_download_source(state, &state.snapshot()?.config.download_source).await?;
    let expected = expected.to_ascii_lowercase();
    let (bytes, ()) = controlled_loader_fetch(&state.control, minecraft::fetch_loader_artifact_bytes(state, url, 16 * 1024 * 1024, &source, |bytes| {
        if format!("{:x}", Sha256::digest(bytes)) == expected {
            Ok(())
        } else {
            Err("authlib-injector SHA256 校验失败".into())
        }
    })).await?;
    state.control.checkpoint().await?;
    state.control.throttle(bytes.len()).await?;
    fs::create_dir_all(destination.parent().ok_or("injector路径无效")?)
        .map_err(|e| e.to_string())?;
    let temp = destination.with_extension(format!("jar-{}.tmp", uuid::Uuid::new_v4()));
    tokio::fs::write(&temp, bytes)
        .await
        .map_err(|e| e.to_string())?;
    tokio::fs::rename(temp, &destination)
        .await
        .map_err(|e| e.to_string())?;
    Ok(destination)
}

#[cfg(test)]
mod tests;
