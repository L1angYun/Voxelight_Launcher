//! Which Minecraft and which loader a version folder has, and where its content lies.

use crate::{
    errors::{AppError, AppResult, expected},
    models::Persisted, resource_request::ResourceKind, state::LauncherState,
    storage::{linked, safe_join, validate_id},
};
use serde_json::Value;
use std::{collections::HashSet, fs, path::{Path, PathBuf}};

/// Uses the same version/instance selection as JVM launching.
pub(crate) fn resource_directory(
    data: &Persisted,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
) -> Result<PathBuf, String> {
    safe_join(&resource_game(data, version_id, instance_id)?, kind.folder())
}

pub(crate) fn resource_game(
    data: &Persisted, version_id: &str, instance_id: Option<&str>,
) -> Result<PathBuf, String> {
    validate_id(version_id)?;
    // A request that names only a version still means the instance of that
    // version, exactly like launch. Otherwise a shared instance would receive
    // files in the version folder (or the reverse) depending on a global flag.
    let instance = crate::instance_paths::target_instance(data, version_id, instance_id)?;
    if let Some(instance) = instance {
        if instance.version_id != version_id {
            return Err("所选实例和 Minecraft 版本不一致，请重新选择".into());
        }
    }
    let game_directory = crate::instance_paths::game_directory(&data.config, version_id, instance)?;
    reject_links(&game_directory)?;
    Ok(game_directory)
}

/// Reject reparse points as well as ordinary links, including a linked game root.
pub(crate) fn reject_links(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("游戏目录必须为绝对路径".into());
    }
    for component in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(component) {
            if linked(&metadata) {
                return Err("资源目录包含符号链接或目录联接，拒绝访问外部目标".into());
            }
        }
    }
    Ok(())
}

/// The version folder the inheritance of `selected` ends in, and its loader.
/// That folder can be a complete version under another name: use
/// `minecraft_context` where the Minecraft version itself matters.
pub(crate) fn version_context(
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    inheritance(root, selected, false, None).map(|version| (version.folder, version.loader))
}

pub(crate) fn version_context_for(
    state: &LauncherState,
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    let sources = VersionSources::from_state(state);
    inheritance(root, selected, false, Some(&sources)).map(|version| (version.folder, version.loader))
}

/// The Minecraft version `selected` runs, and its loader.
#[cfg(test)]
pub(crate) fn minecraft_context(
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    minecraft_context_in(root, selected, None)
}

pub(crate) fn minecraft_context_in(
    root: &Path,
    selected: &str,
    sources: Option<&VersionSources>,
) -> Result<(String, Option<String>), String> {
    inheritance(root, selected, true, sources)
        .map(|version| (version.minecraft.unwrap_or(version.folder), version.loader))
}

pub(crate) fn minecraft_context_for(
    state: &LauncherState,
    root: &Path,
    selected: &str,
) -> Result<(String, Option<String>), String> {
    let sources = VersionSources::from_state(state);
    minecraft_context_in(root, selected, Some(&sources))
}

/// The loader `selected` runs and its build. A child of a complete version has
/// both from there. "vanilla" and an empty build when there is none.
#[cfg(test)]
pub(crate) fn loader_context(root: &Path, selected: &str) -> (String, String) {
    installed_version_in(root, selected, None)
        .map(|(_, loader, build)| (loader, build))
        .unwrap_or_else(|_| ("vanilla".into(), String::new()))
}

pub(crate) fn loader_context_for(state: &LauncherState, root: &Path, selected: &str) -> (String, String) {
    let sources = VersionSources::from_state(state);
    installed_version_in(root, selected, Some(&sources))
        .map(|(_, loader, build)| (loader, build))
        .unwrap_or_else(|_| ("vanilla".into(), String::new()))
}

/// Resolve Minecraft, loader and build from the same inheritance chain.
pub(crate) fn installed_version(root: &Path, selected: &str) -> Result<(String, String, String), String> {
    installed_version_in(root, selected, None)
}

pub(crate) fn installed_version_for(
    state: &LauncherState,
    root: &Path,
    selected: &str,
) -> Result<(String, String, String), String> {
    let sources = VersionSources::from_state(state);
    installed_version_in(root, selected, Some(&sources))
}

pub(crate) fn installed_version_in(
    root: &Path,
    selected: &str,
    sources: Option<&VersionSources>,
) -> Result<(String, String, String), String> {
    let version = inheritance(root, selected, true, sources)?;
    let minecraft = version.minecraft.unwrap_or(version.folder);
    let build = version.build.unwrap_or_default();
    let build = build.strip_prefix(&format!("{minecraft}-")).unwrap_or(&build).to_owned();
    Ok((minecraft, version.loader.unwrap_or_else(|| "vanilla".into()), build))
}

#[derive(Clone)]
pub(crate) struct VersionSources {
    manifests: Vec<Value>,
    data_dir: PathBuf,
}

impl VersionSources {
    pub(crate) fn from_state(state: &LauncherState) -> Self {
        let source = state
            .snapshot()
            .map(|data| data.config.download_source)
            .unwrap_or_else(|_| "official".into());
        Self {
            manifests: crate::manifests::read_cached_manifests_sync(&state.data_dir, &source),
            data_dir: state.data_dir.clone(),
        }
    }

    pub(crate) fn from_data(data: &Persisted, data_dir: &Path) -> Self {
        Self {
            manifests: crate::manifests::read_cached_manifests_sync(data_dir, &data.config.download_source),
            data_dir: data_dir.to_path_buf(),
        }
    }

    fn official_metadata(&self, root: &Path, id: &str) -> Option<Value> {
        crate::manifests::sync_official_profile(root, id, &self.manifests, Some(&self.data_dir))
    }
}

pub(crate) struct Inheritance {
    /// The version folder the chain ends in.
    folder: String,
    /// The Minecraft version inside it, when it is a complete version.
    minecraft: Option<String>,
    loader: Option<String>,
    build: Option<String>,
}

pub(crate) fn inheritance(
    root: &Path,
    selected: &str,
    minecraft: bool,
    sources: Option<&VersionSources>,
) -> Result<Inheritance, String> {
    let mut current = selected.to_owned();
    let mut visited = HashSet::new();
    let mut loader = None;
    let mut build = None;
    for _ in 0..16 {
        validate_id(&current)?;
        if !visited.insert(current.clone()) {
            return Err("Minecraft 版本继承关系存在循环".into());
        }
        let path = safe_join(root, &format!("versions/{current}/{current}.json"))?;
        let metadata =
            fs::metadata(&path).map_err(|_| "请先安装目标 Minecraft 版本，再安装资源")?;
        if metadata.len() > MAX_METADATA_BYTES as u64 {
            return Err("Minecraft 版本元数据过大".into());
        }
        if sources.is_some_and(|sources| sources.official_metadata(root, &current).is_some()) {
            let minecraft = minecraft.then(|| current.clone());
            return Ok(Inheritance { folder: current, minecraft, loader, build });
        }
        let bytes = fs::read(&path).map_err(|_| "无法读取 Minecraft 版本信息")?;
        #[cfg(test)]
        crate::storage::note_profile_read(&path);
        let json: Value = serde_json::from_slice(&bytes)
            .map(crate::merged_profile::normalized)
            .map_err(|_| "Minecraft 版本 JSON 无效")?;
        apply_profile_loader(&json, &mut loader, &mut build);
        match crate::merged_profile::parent(&json, &current) {
            Some(parent) => current = parent.to_owned(),
            None => {
                let minecraft = minecraft
                    .then(|| crate::merged_profile::contained_version(&json, root, &current))
                    .flatten();
                return Ok(Inheritance { folder: current, minecraft, loader, build });
            }
        }
    }
    Err("Minecraft 版本继承层级过深".into())
}

pub(crate) fn apply_profile_loader(
    profile: &Value,
    loader: &mut Option<String>,
    build: &mut Option<String>,
) {
    // A child can name its loader and leave the build to the parent.
    if build.as_deref().is_none_or(str::is_empty) {
        if let Some((kind, version)) = profile_loader(profile) {
            if loader.as_deref().is_none_or(|loader| loader == kind) {
                *loader = Some(kind.to_owned());
                *build = Some(version);
            }
        }
    }
}

pub(crate) fn profile_loader(profile: &Value) -> Option<(&'static str, String)> {
    // A merged profile can list several builds, but only one reaches the classpath.
    let mut kind = detect_loader(profile)?;
    let mut selected;
    let profile = if crate::merged_profile::is_complete(profile) {
        selected = crate::merged_profile::with_newest_libraries(profile.clone());
        if let Some(libraries) = selected["libraries"].as_array_mut() {
            let count = libraries.len();
            libraries.retain(|library| crate::merged_profile::rules_allow(library.get("rules")));
            if libraries.len() != count {
                kind = detect_loader(&selected)?;
            }
        }
        &selected
    } else {
        profile
    };
    Some((kind, loader_version(profile, kind).unwrap_or_default().to_owned()))
}

pub(crate) fn detect_loader(json: &Value) -> Option<&'static str> {
    match json["launcherMetadata"]["loader"].as_str() {
        Some("fabric") => return Some("fabric"),
        Some("quilt") => return Some("quilt"),
        Some("forge") => return Some("forge"),
        Some("neoforge") => return Some("neoforge"),
        Some("optifine") => return Some("optifine"),
        _ => {}
    }
    let names = json
        .get("libraries")
        .and_then(Value::as_array)
        .map(|libraries| {
            libraries
                .iter()
                .filter_map(|v| v.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ")
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    let main = json
        .get("mainClass")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if names.contains("net.neoforged:")
        || names.contains("net.neoforged.fancymodloader:")
        || main.contains("neoforged")
    {
        Some("neoforge")
    } else if names.contains("org.quiltmc:quilt-loader:") || main.contains("quiltmc.loader") {
        Some("quilt")
    } else if names.contains("net.fabricmc:fabric-loader:") || main.contains("fabricmc.loader") {
        Some("fabric")
    } else if names.contains("net.minecraftforge:") || main.contains("minecraftforge") {
        Some("forge")
    } else if names.contains("optifine:optifine:") {
        Some("optifine")
    } else {
        None
    }
}

/// The version of `loader` a profile names: in the launcher's own metadata,
/// in its libraries, or in the arguments Forge and NeoForge start with.
pub(crate) fn loader_version<'a>(profile: &'a Value, loader: &str) -> Option<&'a str> {
    // The library is what starts. Only Fabric and Quilt name it exactly like the build.
    let exact = matches!(loader, "fabric" | "quilt");
    let recorded = profile["launcherMetadata"]["loaderVersion"].as_str();
    let library = || {
        profile["libraries"].as_array()?.iter().find_map(|library| {
            let name = library["name"].as_str()?;
            let version = match loader {
                "fabric" => name.strip_prefix("net.fabricmc:fabric-loader:"),
                "quilt" => name.strip_prefix("org.quiltmc:quilt-loader:"),
                "neoforge" => name
                    .strip_prefix("net.neoforged:neoforge:")
                    .or_else(|| name.strip_prefix("net.neoforged:forge:")),
                "forge" => name.strip_prefix("net.minecraftforge:forge:"),
                "optifine" => name.strip_prefix("optifine:OptiFine:")?.split_once('_').map(|(_, edition)| edition),
                _ => None,
            }?;
            version.split([':', '@']).next()
        })
    };
    let argument = || {
        let key = match loader {
            "forge" => "--fml.forgeVersion",
            "neoforge" => "--fml.neoForgeVersion",
            _ => return None,
        };
        let arguments = profile["arguments"]["game"].as_array()?;
        let name = arguments.iter().position(|value| value == key)?;
        arguments.get(name + 1)?.as_str()
    };
    exact
        .then(library)
        .flatten()
        .or(recorded)
        .filter(|version| !version.is_empty())
        .or_else(library)
        .or_else(argument)
        .filter(|version| !version.is_empty())
}

/// Count enabled JARs without following links, hashing, or reading their contents.
pub(crate) fn count_enabled_mods(directory: &Path) -> Result<usize, String> {
    let metadata = match fs::symlink_metadata(directory) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(_) => return Err("无法读取本地模组目录".into()),
    };
    if !metadata.is_dir() || linked(&metadata) {
        return Err("本地模组目录必须是非链接目录".into());
    }
    let mut count = 0;
    for entry in fs::read_dir(directory).map_err(|_| "无法读取本地模组目录")? {
        let entry = entry.map_err(|_| "无法读取本地模组文件")?;
        let metadata = fs::symlink_metadata(entry.path()).map_err(|_| "无法读取模组文件信息")?;
        if metadata.is_file() && !linked(&metadata)
            && ResourceKind::Mod.accepts(&entry.file_name().to_string_lossy())
        {
            count += 1;
        }
    }
    Ok(count)
}

#[cfg(test)]
pub(crate) fn context_for_version(root: &Path, version_id: &str) -> AppResult<(String, Option<String>)> {
    minecraft_context(root, version_id).map_err(|error| context_for_version_error(version_id, error))
}

pub(crate) fn context_for_version_for(
    state: &LauncherState,
    root: &Path,
    version_id: &str,
) -> AppResult<(String, Option<String>)> {
    minecraft_context_for(state, root, version_id)
        .map_err(|error| context_for_version_error(version_id, error))
}

pub(crate) fn context_for_version_error(version_id: &str, error: String) -> AppError {
    if error == "请先安装目标 Minecraft 版本，再安装资源" {
        AppError::new("resource.versionMissing")
            .with_param("versionId", version_id)
            .with_detail(error)
    } else {
        expected(error)
    }
}

pub(crate) const MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;
