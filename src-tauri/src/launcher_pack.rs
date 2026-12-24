//! Reading the modpacks that MultiMC, Prism and MCBBS launchers export.

use crate::{
    archives::{has_entry, open_zip_checked, zip_json},
    curseforge_pack::{CurseEntry, CurseManifest, CurseMinecraft, CurseResolved, manual_download_error, resolve_manifest},
    errors::modpacks::UNSUPPORTED_MMC_FORMAT, instance_dependencies::dependencies,
    modrinth_pack::extract_pack_overrides, pack_files::fetch_verified,
    staged_pack::{PackIndex, StagedPack, check_incoming_dependencies, fallback_pack_name, pack_display_name},
    state::LauncherState, storage::safe_join,
};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, io::Read, path::Path, sync::Arc};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MultiMcPack {
    #[serde(default)]
    pub(crate) format_version: u32,
    #[serde(default)]
    pub(crate) components: Vec<MultiMcComponent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MultiMcComponent {
    pub(crate) uid: String,
    #[serde(default)]
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) disabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct McbbsManifest {
    #[serde(default)]
    pub(crate) manifest_type: String,
    #[serde(default)]
    pub(crate) manifest_version: u32,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) addons: Vec<McbbsAddon>,
    #[serde(default)]
    pub(crate) files: Vec<McbbsFile>,
}

#[derive(Deserialize)]
pub(crate) struct McbbsAddon {
    pub(crate) id: String,
    pub(crate) version: String,
}

#[derive(Deserialize)]
pub(crate) struct McbbsFile {
    #[serde(rename = "projectID")]
    project_id: Option<u64>,
    #[serde(rename = "fileID")]
    file_id: Option<u64>,
    #[serde(default = "crate::curseforge_pack::default_true")]
    force: bool,
}

/// Locate `mmc-pack.json` at the ZIP root or inside a single top-level wrapper folder.
pub(crate) fn find_multimc_prefix(path: &Path) -> Result<Option<String>, String> {
    let mut zip = open_zip_checked(path)?;
    if zip.by_name("mmc-pack.json").is_ok() {
        return Ok(Some(String::new()));
    }
    let mut common_root: Option<String> = None;
    for n in 0..zip.len() {
        let entry = zip.by_index(n).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?;
        let directory = entry.is_dir() || name.ends_with('/');
        let trimmed = name.trim_end_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        // 7-Zip and Windows Explorer add an explicit `TechPack/` entry, and
        // macOS adds `__MACOSX/` metadata. A directory entry without a slash
        // is still the candidate wrapper root, not a reason to give up.
        let first = match trimmed.split_once('/') {
            Some((first, _)) => first,
            None if directory => trimmed,
            None if matches!(trimmed, ".DS_Store" | "Thumbs.db" | "desktop.ini") => continue,
            None => return Ok(None),
        };
        if first == "__MACOSX" {
            continue;
        }
        match &common_root {
            None => common_root = Some(first.to_owned()),
            Some(existing) if existing == first => {}
            Some(_) => return Ok(None),
        }
    }
    if let Some(root) = common_root {
        let candidate = format!("{root}/mmc-pack.json");
        if zip.by_name(&candidate).is_ok() {
            return Ok(Some(format!("{root}/")));
        }
    }
    Ok(None)
}

pub(crate) fn has_mcbbs_manifest(path: &Path) -> Result<Option<&'static str>, String> {
    if has_entry(path, "mcbbs.packmeta")? {
        return Ok(Some("mcbbs.packmeta"));
    }
    if has_entry(path, "manifest.json")? {
        if let Ok(value) = zip_json::<Value>(path, "manifest.json") {
            if value.get("addons").and_then(Value::as_array).is_some()
                && value.get("minecraft").is_none()
            {
                return Ok(Some("manifest.json"));
            }
        }
    }
    Ok(None)
}

pub(crate) fn multimc_instance_cfg_name(archive: &Path, prefix: &str) -> Option<String> {
    let mut zip = open_zip_checked(archive).ok()?;
    let mut file = zip.by_name(&format!("{prefix}instance.cfg")).ok()?;
    if file.size() > 64 * 1024 {
        return None;
    }
    let mut text = String::new();
    (&mut file).take(64 * 1024).read_to_string(&mut text).ok()?;
    text.lines().find_map(|line| {
        let trimmed = line.trim();
        let value = trimmed.strip_prefix("name=")?.trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

pub(crate) fn multimc_dependencies(pack: &MultiMcPack) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    if pack.format_version != 1 {
        return Err(UNSUPPORTED_MMC_FORMAT.into());
    }
    let mut deps = BTreeMap::new();
    let mut warnings = Vec::new();
    for component in &pack.components {
        if component.disabled || component.version.trim().is_empty() {
            continue;
        }
        let version = component.version.trim().to_owned();
        match component.uid.as_str() {
            "net.minecraft" => {
                deps.insert("minecraft".into(), version);
            }
            "net.fabricmc.fabric-loader" => {
                deps.insert("fabric-loader".into(), version);
            }
            "org.quiltmc.quilt-loader" => {
                deps.insert("quilt-loader".into(), version);
            }
            "net.minecraftforge" => {
                deps.insert("forge".into(), version);
            }
            "net.neoforged" => {
                deps.insert("neoforge".into(), version);
            }
            "net.fabricmc.intermediary"
            | "org.quiltmc.hashed"
            | "org.lwjgl"
            | "org.lwjgl3"
            | "net.minecraft.java" => {}
            other => {
                warnings.push(format!("已忽略未映射的 MultiMC 组件：{other}"));
            }
        }
    }
    dependencies(&deps)?;
    Ok((deps, warnings))
}

pub(crate) async fn multimc_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    prefix: &str,
) -> Result<StagedPack, String> {
    let pack: MultiMcPack = zip_json(archive, &format!("{prefix}mmc-pack.json"))?;
    let (deps, warnings) = multimc_dependencies(&pack)?;
    check_incoming_dependencies(&deps)?;
    let name = multimc_instance_cfg_name(archive, prefix)
        .unwrap_or_else(|| fallback_pack_name(archive, prefix));
    let name = pack_display_name(&name);
    let override_paths = extract_pack_overrides(
        state,
        archive,
        stage,
        vec![format!("{prefix}.minecraft/"), format!("{prefix}minecraft/")],
    )
    .await?;
    Ok(StagedPack {
        index: PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id: "multimc-import".into(),
            name,
            summary: None,
            files: Vec::new(),
            dependencies: deps,
        },
        downloaded: 0,
        skipped: 0,
        warnings,
        files: Vec::new(),
        override_paths,
    })
}

pub(crate) fn mcbbs_dependencies(manifest: &McbbsManifest) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    if !manifest.manifest_type.is_empty() && manifest.manifest_type != "minecraftModpack" {
        return Err("不支持此 MCBBS 整合包格式".into());
    }
    if manifest.manifest_version > 2 {
        return Err("不支持此 MCBBS 整合包清单版本".into());
    }
    let mut deps = BTreeMap::new();
    let mut warnings = Vec::new();
    for addon in &manifest.addons {
        let version = addon.version.trim().to_owned();
        if version.is_empty() {
            continue;
        }
        match addon.id.to_ascii_lowercase().as_str() {
            "game" => {
                deps.insert("minecraft".into(), version);
            }
            "fabric" => {
                deps.insert("fabric-loader".into(), version);
            }
            "quilt" => {
                deps.insert("quilt-loader".into(), version);
            }
            "forge" => {
                deps.insert("forge".into(), version);
            }
            "neoforge" => {
                deps.insert("neoforge".into(), version);
            }
            "optifine" => {
                warnings.push(format!("整合包声明了 OptiFine {version}，可在实例设置或加载器中单独安装"));
            }
            other => {
                warnings.push(format!("已忽略未映射的 MCBBS 组件：{other}"));
            }
        }
    }
    check_incoming_dependencies(&deps)?;
    Ok((deps, warnings))
}

pub(crate) async fn mcbbs_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    entry_name: &str,
    key: Option<String>,
    optional: bool,
) -> Result<StagedPack, String> {
    let manifest: McbbsManifest = zip_json(archive, entry_name)?;
    let (deps, mut warnings) = mcbbs_dependencies(&manifest)?;
    let name = if manifest.name.trim().is_empty() {
        pack_display_name(&fallback_pack_name(archive, ""))
    } else {
        pack_display_name(&manifest.name)
    };
    let cf_files: Vec<CurseEntry> = manifest
        .files
        .iter()
        .filter_map(|file| {
            Some(CurseEntry {
                project_id: file.project_id?,
                file_id: file.file_id?,
                required: file.force,
            })
        })
        .collect();
    let mut downloaded = 0usize;
    let mut skipped = 0usize;
    let mut files = Vec::new();
    if !cf_files.is_empty() {
        let session = crate::curseforge_packs::CfSession::new(state, key.as_deref())?;
        skipped = cf_files.iter().filter(|item| !item.required && !optional).count();
        let synthetic = CurseManifest {
            manifest_type: "minecraftModpack".into(),
            manifest_version: 1,
            name: manifest.name.clone(),
            minecraft: CurseMinecraft {
                version: deps.get("minecraft").cloned().unwrap_or_default(),
                mod_loaders: Vec::new(),
            },
            files: cf_files,
            overrides: "overrides".into(),
        };
        let (resolved, _) = resolve_manifest(state, &session, &synthetic, optional).await?;
        let restricted: Vec<&CurseResolved> = resolved.iter().filter(|f| f.download.is_none()).collect();
        if !restricted.is_empty() {
            return Err(manual_download_error(&restricted));
        }
        for resolved in resolved {
            state.control.checkpoint().await?;
            let url = resolved.download.ok_or("CurseForge 文件没有可用的下载地址")?;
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
        if skipped > 0 {
            warnings.push(format!("按选择跳过 {skipped} 个可选文件"));
        }
    }
    let override_paths = extract_pack_overrides(state, archive, stage, vec!["overrides/".into()]).await?;
    let version_id = if manifest.version.trim().is_empty() {
        "mcbbs-import".into()
    } else {
        manifest.version.trim().to_owned()
    };
    Ok(StagedPack {
        index: PackIndex {
            format_version: 1,
            game: "minecraft".into(),
            version_id,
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
