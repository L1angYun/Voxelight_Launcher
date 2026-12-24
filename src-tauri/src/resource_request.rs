//! One file the user asked for: from which service, and where it goes.

use crate::{
    errors::{AppResult, resources::no_compatible_version},
    storage::validate_id,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ResourceRequest {
    pub source: ResourceSource,
    pub project_id: String,
    pub resource_type: String,
    pub target: ResourceTarget,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ResourceSource {
    Modrinth,
    Curseforge,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(tag = "mode", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub(crate) enum ResourceTarget {
    Existing {
        version_id: String,
        instance_id: Option<String>,
        file_id: Option<u64>,
        #[serde(default)]
        resource_version_id: Option<String>,
    },
    Create {
        game_version: String,
        loader: String,
        loader_version: Option<String>,
        name: String,
        #[serde(default)]
        file_id: Option<u64>,
        #[serde(default)]
        resource_version_id: Option<String>,
    },
}

pub(crate) fn project_id(value: &str) -> Result<u64, String> {
    if value.is_empty() || value.len() > 10 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("CurseForge 项目标识须为正整数".into());
    }
    let id = value
        .parse::<u32>()
        .map_err(|_| "CurseForge 项目标识超出范围")?;
    if id == 0 {
        return Err("CurseForge 项目标识须大于零".into());
    }
    Ok(u64::from(id))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ResourceKind {
    Mod,
    ResourcePack,
    Shader,
}

impl ResourceKind {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "mod" => Ok(Self::Mod),
            "resourcepack" => Ok(Self::ResourcePack),
            "shader" => Ok(Self::Shader),
            "modpack" => Err("整合包需要解析清单、依赖及覆盖文件，当前不能直接安装。请使用专门的整合包导入流程。".into()),
            _ => Err("不支持的资源类型".into()),
        }
    }

    pub(crate) fn folder(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::Shader => "shaderpacks",
        }
    }

    pub(crate) fn project_type(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::ResourcePack => "resourcepack",
            Self::Shader => "shader",
        }
    }

    pub(crate) fn extension(self) -> &'static str {
        if self == Self::Mod {
            ".jar"
        } else {
            ".zip"
        }
    }

    pub(crate) fn accepts(self, name: &str) -> bool {
        name.to_ascii_lowercase().ends_with(self.extension())
    }
}

pub(crate) fn identifier(value: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 128
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err("Modrinth 项目标识无效".into());
    }
    Ok(())
}

pub(crate) fn validate_resource_request(request: &ResourceRequest) -> AppResult<()> {
    let kind = ResourceKind::parse(&request.resource_type)?;
    match request.source {
        ResourceSource::Modrinth => identifier(&request.project_id)?,
        ResourceSource::Curseforge => { crate::resource_request::project_id(&request.project_id)?; }
    }
    match &request.target {
        ResourceTarget::Existing { version_id, instance_id, file_id, resource_version_id } => {
            validate_id(version_id)?;
            if let Some(instance_id) = instance_id { validate_id(instance_id)?; }
            if let Some(pinned) = resource_version_id {
                if request.source != ResourceSource::Modrinth || file_id.is_some() {
                    return Err("资源文件标识无效".into());
                }
                identifier(pinned)?;
            }
            if let Some(file) = file_id {
                if request.source != ResourceSource::Curseforge || !(1..=u64::from(u32::MAX)).contains(file) {
                    return Err("资源文件标识无效".into());
                }
            }
        }
        ResourceTarget::Create { game_version, loader, loader_version, name, resource_version_id, file_id } => {
            match request.source {
                ResourceSource::Modrinth if file_id.is_none() => {
                    if let Some(id) = resource_version_id { identifier(id)?; }
                }
                ResourceSource::Curseforge if resource_version_id.is_none() && file_id.is_some_and(|id| (1..=u64::from(u32::MAX)).contains(&id)) => {}
                _ => return Err("资源文件标识无效".into()),
            }
            validate_id(game_version)?;
            validate_id(loader)?;
            if !["fabric", "quilt", "forge", "neoforge"].contains(&loader.as_str())
                && !(loader == "vanilla" && kind != ResourceKind::Mod)
            {
                return Err(no_compatible_version(game_version, Some(loader)));
            }
            if let Some(version) = loader_version.as_deref().filter(|version| !version.is_empty()) {
                validate_id(version)?;
            }
            crate::storage::validate_version_folder_name(name)?;
        }
    }
    Ok(())
}

pub(crate) fn resource_file_name(name: &str) -> (&str, bool) {
    if name.to_ascii_lowercase().ends_with(".disabled") {
        (&name[..name.len() - ".disabled".len()], false)
    } else {
        (name, true)
    }
}
