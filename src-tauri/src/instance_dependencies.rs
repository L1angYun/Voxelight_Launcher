//! The game version and loader an instance is built on.

use crate::{
    errors::modpacks::{CONFLICTING_LOADERS, MISSING_GAME_VERSION},
    models::Instance, state::LauncherState,
    storage::{checked_absolute, safe_join, validate_id},
};
use serde_json::Value;
use std::{collections::{BTreeMap, HashSet}, fs};

pub(crate) fn dependencies(
    values: &BTreeMap<String, String>,
) -> Result<(String, Option<(String, String)>), String> {
    let minecraft = values
        .get("minecraft")
        .ok_or(MISSING_GAME_VERSION)?
        .clone();
    validate_id(&minecraft)?;
    let mut loader = None;
    for (key, value) in values {
        if key == "minecraft" {
            continue;
        }
        let kind = match key.as_str() {
            "fabric-loader" => "fabric",
            "quilt-loader" => "quilt",
            "forge" => "forge",
            "neoforge" => "neoforge",
            _ => return Err(format!("整合包要求尚不支持的依赖 {key}")),
        };
        if loader.is_some() {
            return Err(CONFLICTING_LOADERS.into());
        }
        validate_id(value)?;
        loader = Some((kind.into(), value.clone()));
    }
    Ok((minecraft, loader))
}

pub(crate) fn export_dependencies(
    state: &LauncherState,
    instance: &Instance,
) -> Result<BTreeMap<String, String>, String> {
    instance_dependencies(state, instance)
        .map_err(|error| format!("{}{error}", crate::errors::EXPORT_DEPENDENCIES_PREFIX))
}

pub(crate) fn instance_dependencies(
    state: &LauncherState,
    instance: &Instance,
) -> Result<BTreeMap<String, String>, String> {
    let data = state.snapshot()?;
    let root = crate::manifests::metadata_root(&data, Some(instance))?;
    let mut current = instance.version_id.clone();
    let mut visited = HashSet::new();
    let mut loader = None;
    for _ in 0..16 {
        if !visited.insert(current.clone()) {
            return Err("版本继承关系循环".into());
        }
        let path = safe_join(&root, &format!("versions/{current}/{current}.json"))?;
        // Managed vanilla records can name the base directly. Older records may
        // have only a pack lock and no loader fields.
        if visited.len() == 1 && !instance.is_version_folder()
            && matches!(instance.loader.as_str(), "" | "vanilla") && instance.loader_version.is_empty()
            && matches!(path.try_exists(), Ok(false))
        {
            let directory = crate::instance_paths::game_directory(&data.config, &current, Some(instance))?;
            let local = checked_absolute(&directory.join(".launcher-pack.json"))?;
            if instance.loader == "vanilla" || !local.try_exists().map_err(|error| error.to_string())? {
                validate_id(&current)?;
                return Ok(BTreeMap::from([("minecraft".into(), current)]));
            }
            let value: Value = serde_json::from_slice(&fs::read(local).map_err(|e| e.to_string())?)
                .map_err(|_| "实例整合包元数据无效")?;
            let deps: BTreeMap<String, String> = serde_json::from_value(value["dependencies"].clone())
                .map_err(|_| "实例整合包依赖无效")?;
            if dependencies(&deps)?.0 == current {
                return Ok(deps);
            }
            return Err("实例版本与整合包依赖不一致".into());
        }
        let value: Value = serde_json::from_slice(
            &fs::read(path).map_err(|_| "缺少版本元数据，无法生成准确的整合包依赖")?,
        )
        .map_err(|_| "版本元数据无效")?;
        if !value.is_object() || value.get("inheritsFrom").is_some_and(|parent| !parent.is_string()) {
            return Err("版本元数据无效".into());
        }
        let value = crate::merged_profile::normalized(value);
        if loader.is_none() {
            loader = crate::version_context::profile_loader(&value);
        }
        match crate::merged_profile::parent(&value, &current) {
            Some(parent) => {
                validate_id(parent)?;
                current = parent.into();
            }
            None => {
                // A complete version has a name of its own; a pack needs the
                // Minecraft version inside it.
                let current = crate::merged_profile::contained_version(&value, &root, &current).unwrap_or(current);
                let mut deps = BTreeMap::from([("minecraft".into(), current.clone())]);
                let (kind, version) = loader.unwrap_or((&instance.loader, String::new()));
                // The pack formats have no key for OptiFine.
                if !matches!(kind, "" | "vanilla" | "optifine") {
                    let key = match kind {
                        "fabric" => "fabric-loader",
                        "quilt" => "quilt-loader",
                        _ => kind,
                    };
                    let mut version = version.as_str();
                    if version.is_empty() && instance.loader == kind {
                        version = &instance.loader_version;
                    }
                    if version.is_empty() {
                        return Err("缺少加载器版本，无法生成准确的整合包依赖".into());
                    }
                    if matches!(kind, "forge" | "neoforge") {
                        version = version.strip_prefix(&format!("{current}-")).unwrap_or(version);
                    }
                    deps.insert(key.to_owned(), version.to_owned());
                }
                dependencies(&deps)?;
                return Ok(deps);
            }
        }
    }
    Err("版本继承关系过深".into())
}
