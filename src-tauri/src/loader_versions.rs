//! Which versions of a loader there are for a game version.

use crate::{
    errors::loaders::LOADER_BUILD_UNSUPPORTED, merged_profile::version_numbers, state::LauncherState,
    storage::validate_id,
};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;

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

pub(crate) fn loader_name(loader: &str) -> Result<&str, String> {
    match loader {
        "fabric" | "quilt" | "forge" | "neoforge" | "optifine" => Ok(loader),
        _ => Err("不支持的加载器；请选择 Fabric、Quilt、Forge、NeoForge 或 OptiFine".into()),
    }
}

pub(crate) fn optifine_bmclapi_versions(bytes: &[u8]) -> Result<Vec<(String, String, LoaderVersion)>, String> {
    let value = crate::sources::parse_json(bytes)?;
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

/// OptiFine build ids carry their ordering in the build letter, not only in
/// the digits: `HD_U_G5` is newer than `HD_U_F9`, and `..._preN` is a preview
/// of the same build. Digits alone would rank `C7` above `G5`.
pub(crate) fn optifine_version_key(id: &str) -> Option<(u8, u64, bool, u32)> {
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

pub(crate) fn order_loader_versions(loader: &str, result: &mut Vec<LoaderVersion>) {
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

/// Whether the launcher installs Forge for a game version. 1.7.10 is the
/// oldest one that was installed and started. Installers for 1.5.2 and 1.6.4
/// name the loader's jar differently, and 1.5.2 needs a changed game jar.
/// Versions before 1.5.2 have no installer.
pub(crate) fn forge_supported(game_version: &str) -> bool {
    version_numbers(game_version) >= vec![1, 7, 10]
}

/// Whether one Forge build for a game version can be installed and started.
/// Builds for 1.7.10 before 10.13.1.1217 stop at once on Java 8u20 and later
/// with a `ConcurrentModificationException`, because they sort the tweaker
/// list while the game walks through it. No older Java can be downloaded.
pub(crate) fn forge_build_supported(game_version: &str, build: &str) -> bool {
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

pub(crate) fn pinned_build<'a>(loader: &str, choices: &'a [LoaderVersion], requested: &str) -> Option<&'a LoaderVersion> {
    choices.iter().find(|v| v.id == requested)
        .or_else(|| choices.iter().find(|v| loader == "forge" && is_forge_build(&v.id, requested)))
}

/// The build an install uses, settled before anything is downloaded.
pub(crate) fn choose_loader_version(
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

pub(crate) fn mark_forge_versions(game_version: &str, promotions: Option<&Value>, versions: &mut [LoaderVersion]) {
    let recommended = promotions.and_then(|p| p["promos"][format!("{game_version}-recommended")].as_str());
    for version in versions {
        version.supported = forge_build_supported(game_version, &version.id);
        version.recommended = version.supported && recommended.is_some_and(|number| is_forge_build(&version.id, number));
    }
}

pub(crate) fn neo_prefix(game_version: &str) -> String {
    let value = game_version.strip_prefix("1.").unwrap_or(game_version);
    if value.contains('.') {
        format!("{value}.")
    } else {
        format!("{value}.0.")
    }
}

pub(crate) fn maven_versions(bytes: &[u8], prefix: &str, strip: bool) -> Result<Vec<LoaderVersion>, String> {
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

pub(crate) async fn loader_versions_fallback<F>(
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
            result = crate::metadata_fetch::fetch_loader_versions(
                state,
                &format!("{base}/versions/loader/{game_version}"),
                16 * 1024 * 1024,
                &source,
                accept_mirror,
                |bytes| {
                    let metadata = crate::sources::parse_json(bytes)?;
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
            result = crate::metadata_fetch::fetch_loader_versions(
                state,
                "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml",
                16 * 1024 * 1024,
                &source,
                accept_mirror,
                |xml| maven_versions(xml, &format!("{game_version}-"), true),
            ).await?;
            let promotions = crate::metadata_fetch::fetch_bytes(
                state.client()?,
                "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json",
                2 * 1024 * 1024,
            )
            .await
            .ok()
            .and_then(|b| crate::sources::parse_json(&b).ok());
            mark_forge_versions(game_version, promotions.as_ref(), &mut result);
        }
        "neoforge" => {
            if game_version == "1.20.1" {
                result = crate::metadata_fetch::fetch_loader_versions(
                    state,
                    "https://maven.neoforged.net/releases/net/neoforged/forge/maven-metadata.xml",
                    16 * 1024 * 1024,
                    &source,
                    accept_mirror,
                    |xml| maven_versions(xml, "1.20.1-", true),
                ).await?;
            } else {
                let official = || async {
                    let bytes = crate::metadata_fetch::fetch_bytes(
                        state.client()?,
                        "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge",
                        8 * 1024 * 1024,
                    ).await?;
                    let metadata = crate::sources::parse_json(&bytes)?;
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
                    crate::metadata_fetch::fetch_loader_versions(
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
                let bytes = crate::metadata_fetch::fetch_bytes(state.client()?, &url, 4 * 1024 * 1024).await?;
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

/// A loader version its publisher does not have for this game version, said as
/// such: it was withdrawn after the list was read, or a modpack asks for one
/// that never existed. Any other failure stays as it was.
pub(crate) fn unavailable_version(loader: &str, game_version: &str, version: &str, error: String) -> String {
    if !crate::metadata_fetch::missing_on_service(&error) {
        return error;
    }
    loader_version_unavailable(loader, game_version, version, &error)
}

pub(crate) fn loader_version_unavailable(loader: &str, game_version: &str, version: &str, technical: &str) -> String {
    format!(
        "{}{}\t{version}\t{game_version}\t{technical}",
        crate::errors::LOADER_VERSION_UNAVAILABLE_PREFIX,
        loader_display_name(loader),
    )
}

pub(crate) fn loader_display_name(loader: &str) -> &str {
    match loader {
        "forge" => "Forge",
        "neoforge" => "NeoForge",
        "optifine" => "OptiFine",
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        _ => loader,
    }
}
