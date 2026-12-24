//! Reading a CurseForge modpack.

use crate::{
    archives::{archive_relative, zip_json},
    curseforge_packs::cf_platform,
    errors::modpacks::{MANIFEST_FILE_MISSING, MANIFEST_PROJECT_MISSING, MANUAL_DOWNLOAD, NOT_RELEASE},
    managed_pack::MAX_ARCHIVE_BYTES, modrinth_pack::extract_pack_overrides,
    pack_files::{MAX_PACK_BYTES, fetch_verified},
    staged_pack::{PackIndex, StagedPack, check_incoming_dependencies, pack_display_name},
    state::LauncherState,
    storage::{safe_join, validate_id},
};
use serde::Deserialize;
use std::{collections::{BTreeMap, HashSet}, path::Path, sync::Arc};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CurseManifest {
    pub(crate) manifest_type: String,
    pub(crate) manifest_version: u32,
    pub(crate) name: String,
    pub(crate) minecraft: CurseMinecraft,
    pub(crate) files: Vec<CurseEntry>,
    #[serde(default)]
    pub(crate) overrides: String,
}

impl CurseManifest {
    pub(crate) fn override_prefix(&self) -> Result<&str, String> {
        let prefix = self.overrides.trim_end_matches('/');
        if !self.overrides.is_empty() {
            archive_relative(prefix)?;
        }
        Ok(prefix)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CurseMinecraft {
    pub(crate) version: String,
    pub(crate) mod_loaders: Vec<CurseLoader>,
}
#[derive(Deserialize)]
pub(crate) struct CurseLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}
#[derive(Deserialize)]
pub(crate) struct CurseEntry {
    #[serde(rename = "projectID")]
    pub(crate) project_id: u64,
    #[serde(rename = "fileID")]
    pub(crate) file_id: u64,
    #[serde(default = "default_true")]
    pub(crate) required: bool,
}
pub(crate) fn default_true() -> bool {
    true
}

/// A manifest entry resolved through the API.
pub(crate) struct CurseResolved {
    pub(crate) project_id: u64,
    pub(crate) file_id: u64,
    /// `<mods|resourcepacks|shaderpacks>/<fileName>` by the project's class
    /// (6, 12, 6552; others refused).
    pub(crate) path: String,
    /// Lowercase 40-hex SHA-1.
    pub(crate) sha1: String,
    pub(crate) size: u64,
    /// None: the launcher may not download it (project not distributable, or
    /// no CDN url).
    pub(crate) download: Option<String>,
    name: String,
    pub(crate) page: String,
}

pub(crate) fn curse_folder(class_id: Option<u64>) -> Result<&'static str, String> {
    match class_id {
        Some(6) => Ok("mods"),
        Some(12) => Ok("resourcepacks"),
        Some(6552) => Ok("shaderpacks"),
        _ => Err("CurseForge 清单包含不支持的文件类别".into()),
    }
}

/// The dependencies of a CurseForge manifest (the loader mapping `curse_into`
/// always used).
pub(crate) fn curse_dependencies(minecraft: &CurseMinecraft) -> Result<BTreeMap<String, String>, String> {
    let mut deps = BTreeMap::from([("minecraft".into(), minecraft.version.clone())]);
    let loaders = &minecraft.mod_loaders;
    if loaders.len() > 1 {
        return Err("CurseForge 整合包包含多个加载器，请手动选择并转换格式".into());
    }
    if let Some(loader) = loaders.first() {
        let _is_primary = loader.primary;
        let (kind, version) = loader
            .id
            .split_once('-')
            .ok_or("CurseForge 加载器标识无效")?;
        let key = match kind {
            "fabric" => "fabric-loader",
            "quilt" => "quilt-loader",
            "forge" => "forge",
            "neoforge" => "neoforge",
            _ => return Err(format!("不支持此 CurseForge 加载器 {kind}")),
        };
        deps.insert(key.into(), version.into());
    }
    check_incoming_dependencies(&deps)?;
    Ok(deps)
}

/// Resolves every manifest entry with ONE `manifest_files` call (all entries,
/// so optional ones are known too). Returns the selected entries (required,
/// plus optional ones when `optional`), in manifest order, and the lowercase
/// paths of optional entries left out (only those that resolved).
pub(crate) async fn resolve_manifest(
    state: &LauncherState,
    session: &crate::curseforge_packs::CfSession,
    manifest: &CurseManifest,
    optional: bool,
) -> Result<(Vec<CurseResolved>, HashSet<String>), String> {
    if manifest.files.len() > 20_000 {
        return Err("CurseForge 整合包文件数量超过限制".into());
    }
    let ids: Vec<u64> = manifest.files.iter().map(|item| item.file_id).collect();
    let (files, projects) = crate::curseforge_packs::manifest_files(state, session, &ids).await.map_err(cf_platform)?;
    let mut selected = Vec::new();
    let mut excluded = HashSet::new();
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for item in &manifest.files {
        let file = files.get(&item.file_id);
        if !item.required && !optional {
            if let Some(file) = file {
                if file.id == item.file_id && file.project_id == item.project_id {
                    if let Some(project) = projects.get(&file.project_id) {
                        if let Ok(folder) = curse_folder(project.class_id) {
                            if validate_id(&file.file_name).is_ok() {
                                excluded.insert(format!("{folder}/{}", file.file_name).to_lowercase());
                            }
                        }
                    }
                }
            }
            continue;
        }
        let file = file.ok_or(MANIFEST_FILE_MISSING)?;
        if file.id != item.file_id || file.project_id != item.project_id || !file.available {
            return Err("CurseForge 文件身份或可用状态校验失败".into());
        }
        if !file.game_versions.is_empty() && !file.game_versions.contains(&manifest.minecraft.version) {
            return Err(format!(
                "CurseForge 文件 {} 与 Minecraft 版本不兼容",
                file.file_name
            ));
        }
        let project = projects
            .get(&file.project_id)
            .ok_or(MANIFEST_PROJECT_MISSING)?;
        let folder = curse_folder(project.class_id)?;
        validate_id(&file.file_name)?;
        let path = format!("{folder}/{}", file.file_name);
        if !seen.insert(path.to_lowercase()) {
            return Err("CurseForge 清单文件名冲突".into());
        }
        let sha1 = file.sha1.clone().ok_or("CurseForge 文件没有 SHA-1，无法校验")?;
        if file.size == 0 || file.size > MAX_ARCHIVE_BYTES {
            return Err("单个整合包文件大小无效或超过 2 GiB".into());
        }
        total = total.checked_add(file.size).ok_or("整合包大小溢出")?;
        if total > MAX_PACK_BYTES {
            return Err("整合包总大小超过 8 GiB".into());
        }
        selected.push(CurseResolved {
            project_id: item.project_id,
            file_id: item.file_id,
            path,
            sha1,
            size: file.size,
            download: file.url.clone().filter(|_| project.distributable),
            name: project.name.clone(),
            page: project.page.clone(),
        });
    }
    Ok((selected, excluded))
}

/// `MANUAL_DOWNLOAD` followed by "「name」 → path（page）" entries joined with "；".
pub(crate) fn manual_download_error(files: &[&CurseResolved]) -> String {
    format!(
        "{MANUAL_DOWNLOAD}{}",
        files
            .iter()
            .map(|file| format!("「{}」 → {}（{}）", file.name, file.path, file.page))
            .collect::<Vec<_>>()
            .join("；")
    )
}

pub(crate) async fn curse_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    key: Option<String>,
    optional: bool,
) -> Result<StagedPack, String> {
    let manifest: CurseManifest = zip_json(archive, "manifest.json")?;
    if manifest.manifest_type != "minecraftModpack" || manifest.manifest_version != 1 {
        return Err("不支持此 CurseForge 清单格式".into());
    }
    let prefix = manifest.override_prefix()?;
    if !prefix.is_empty() {
        safe_join(stage, prefix)?;
    }
    let name = pack_display_name(&manifest.name);
    let deps = curse_dependencies(&manifest.minecraft)?;
    let session = crate::curseforge_packs::CfSession::new(state, key.as_deref())?;
    let skipped = manifest
        .files
        .iter()
        .filter(|item| !item.required && !optional)
        .count();
    let (resolved, _optional_paths) = resolve_manifest(state, &session, &manifest, optional).await?;
    let restricted: Vec<&CurseResolved> = resolved
        .iter()
        .filter(|file| file.download.is_none())
        .collect();
    // Nothing is downloaded when any selected file may not be.
    if !restricted.is_empty() {
        return Err(manual_download_error(&restricted));
    }
    let mut downloaded = 0;
    let mut files = Vec::new();
    for resolved in resolved {
        state.control.checkpoint().await?;
        let url = resolved
            .download
            .ok_or("CurseForge 文件没有可用的下载地址")?;
        let target = safe_join(stage, &resolved.path)?;
        let expected = BTreeMap::from([("sha1".into(), resolved.sha1.clone())]);
        let materialized = fetch_verified(state, &[url], &target, resolved.size, &expected).await?;
        if materialized.downloaded {
            downloaded += 1;
        }
        let mut entry = materialized.lock_entry(resolved.path);
        entry.project_id = Some(resolved.project_id);
        entry.file_id = Some(resolved.file_id);
        files.push(entry);
    }
    let override_paths = if prefix.is_empty() {
        HashSet::new()
    } else {
        extract_pack_overrides(state, archive, stage, vec![format!("{prefix}/")]).await?
    };
    let warnings = if skipped > 0 {
        vec![format!("按选择跳过 {skipped} 个可选文件")]
    } else {
        Vec::new()
    };
    Ok(StagedPack {
        index: PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id: "curseforge-import".into(),
            name,
            summary: None,
            files: Vec::new(),
            dependencies: deps,
        },
        downloaded,
        skipped,
        warnings,
        files,
        override_paths,
    })
}

/// The project and release file a CurseForge modpack install uses, and the URL
/// of its pack ZIP.
pub(crate) async fn curseforge_pack_file(
    state: &LauncherState,
    session: &crate::curseforge_packs::CfSession,
    project_id: u64,
    file_id: u64,
) -> Result<(crate::curseforge_packs::PackProject, crate::curseforge_packs::PackFile, String), String> {
    let project = crate::curseforge_api::in_task(state, crate::curseforge_packs::pack_project(session, project_id)).await.map_err(cf_platform)?;
    if project.class_id != Some(4471) {
        return Err("所选项目不是整合包".into());
    }
    let file = crate::curseforge_api::in_task(state, crate::curseforge_packs::pack_file(session, project_id, file_id))
        .await
        .map_err(cf_platform)?;
    if !file.release {
        return Err(NOT_RELEASE.into());
    }
    if !file.file_name.to_ascii_lowercase().ends_with(".zip") {
        return Err("所选 CurseForge 整合包文件不是 .zip 文件".into());
    }
    let sha1 = file
        .sha1
        .clone()
        .ok_or("CurseForge 文件没有 SHA-1，无法校验")?;
    if file.size == 0 || file.size > MAX_ARCHIVE_BYTES {
        return Err("单个整合包文件大小无效或超过 2 GiB".into());
    }
    if file.label.len() > 256 {
        return Err("整合包版本名称过长".into());
    }
    let pack = CurseResolved {
        project_id,
        file_id,
        path: file.file_name.clone(),
        sha1,
        size: file.size,
        download: file.url.clone().filter(|_| project.distributable),
        name: project.name.clone(),
        page: project.page.clone(),
    };
    let Some(url) = pack.download.clone() else {
        return Err(manual_download_error(&[&pack]));
    };
    Ok((project, file, url))
}
