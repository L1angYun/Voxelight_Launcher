//! A modpack whose files are ready but not published yet.

use crate::{instance_dependencies::dependencies, managed_pack::LockedPackFile};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, HashSet}, path::Path};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackIndex {
    pub(crate) format_version: u32,
    pub(crate) game: String,
    pub(crate) version_id: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) summary: Option<String>,
    pub(crate) files: Vec<PackFile>,
    pub(crate) dependencies: BTreeMap<String, String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackFile {
    pub(crate) path: String,
    pub(crate) hashes: BTreeMap<String, String>,
    pub(crate) downloads: Vec<String>,
    pub(crate) file_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) env: Option<BTreeMap<String, String>>,
}

// An installed pack's lock can still name an unsupported build.
pub(crate) fn check_incoming_dependencies(values: &BTreeMap<String, String>) -> Result<(), String> {
    let (game, loader) = dependencies(values)?;
    if let Some((kind, version)) = loader {
        crate::loader_versions::refuse_unsupported_build(&kind, &game, &version)?;
    }
    Ok(())
}

pub(crate) struct StagedPack {
    pub(crate) index: PackIndex,
    pub(crate) downloaded: usize,
    pub(crate) skipped: usize,
    pub(crate) warnings: Vec<String>,
    pub(crate) files: Vec<LockedPackFile>,
    pub(crate) override_paths: HashSet<String>,
}

pub(crate) fn pack_display_name(name: &str) -> String {
    let name = crate::instance_profiles::clean_display_name(name);
    if name.trim().is_empty() {
        "Imported Modpack".into()
    } else {
        name
    }
}

pub(crate) fn fallback_pack_name(archive: &Path, prefix: &str) -> String {
    let from_prefix = prefix.trim_end_matches('/');
    if !from_prefix.is_empty() {
        return from_prefix.to_owned();
    }
    archive
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Imported Modpack")
        .to_owned()
}
