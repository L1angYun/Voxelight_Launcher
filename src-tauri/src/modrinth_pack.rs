//! Reading a Modrinth modpack.

use crate::{
    archives::{archive_relative, extract_zip_tracking, zip_json},
    managed_pack::{MAX_ARCHIVE_BYTES, valid_hash},
    pack_files::{MAX_PACK_BYTES, fetch_verified},
    staged_pack::{PackFile, PackIndex, StagedPack, check_incoming_dependencies, pack_display_name},
    state::LauncherState, storage::safe_join,
};
use std::{collections::HashSet, path::Path, sync::Arc};

/// The files of `index` this client installs, checked: the format and game,
/// the dependencies, at most 20 000 files, safe paths without duplicates, a
/// valid client environment, sha1 and sha512 on every installed file and at
/// most 8 GiB in all. The second value counts optional files left out.
pub(crate) fn pack_selection(index: &PackIndex, optional: bool) -> Result<(Vec<&PackFile>, usize), String> {
    if index.format_version != 1 || index.game != "minecraft" {
        return Err("不支持此 Modrinth 整合包格式或游戏".into());
    }
    check_incoming_dependencies(&index.dependencies)?;
    if index.files.len() > 20_000 {
        return Err("整合包文件数量超过限制".into());
    }
    let mut total = 0u64;
    let mut paths = HashSet::new();
    let mut skipped = 0;
    let mut selected = Vec::new();
    for file in &index.files {
        archive_relative(&file.path)?;
        if !paths.insert(file.path.to_lowercase()) {
            return Err("整合包清单包含重复目标路径".into());
        }
        let client_env = file
            .env
            .as_ref()
            .and_then(|env| env.get("client"))
            .map(String::as_str)
            .unwrap_or("required");
        match client_env {
            "unsupported" => continue,
            "optional" if !optional => {
                skipped += 1;
                continue;
            }
            "required" | "optional" => {}
            _ => return Err("整合包客户端环境声明无效".into()),
        }
        for (name, length) in [("sha1", 40), ("sha512", 128)] {
            if file
                .hashes
                .get(name)
                .is_none_or(|hash| !valid_hash(hash, length))
            {
                return Err(format!("文件 {} 缺少有效 {name} 校验", file.path));
            }
        }
        // As the download would: refused here, so a plan never records a
        // file no lock can hold.
        if file.file_size == 0 || file.file_size > MAX_ARCHIVE_BYTES {
            return Err("单个整合包文件大小无效或超过 2 GiB".into());
        }
        total = total.checked_add(file.file_size).ok_or("整合包大小溢出")?;
        if total > MAX_PACK_BYTES {
            return Err("整合包下载总大小超过 8 GiB".into());
        }
        selected.push(file);
    }
    Ok((selected, skipped))
}

pub(crate) async fn mrpack_into(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    optional: bool,
) -> Result<StagedPack, String> {
    let mut index: PackIndex = zip_json(archive, "modrinth.index.json")?;
    index.name = pack_display_name(&index.name);
    let (selected, skipped) = pack_selection(&index, optional)?;
    let mut downloaded = 0;
    let mut files = Vec::new();
    for file in selected {
        state.control.checkpoint().await?;
        let target = safe_join(stage, &file.path)?;
        let materialized = fetch_verified(
            state,
            &file.downloads,
            &target,
            file.file_size,
            &file.hashes,
        )
        .await?;
        if materialized.downloaded {
            downloaded += 1;
        }
        files.push(materialized.lock_entry(file.path.clone()));
    }
    let override_paths = extract_pack_overrides(state, archive, stage,
        vec!["overrides/".into(), "client-overrides/".into()]).await?;
    let mut warnings = Vec::new();
    if skipped > 0 {
        warnings.push(format!("按选择跳过 {skipped} 个可选客户端文件"));
    }
    Ok(StagedPack { index, downloaded, skipped, warnings, files, override_paths })
}

pub(crate) async fn extract_pack_overrides(
    state: &Arc<LauncherState>,
    archive: &Path,
    stage: &Path,
    prefixes: Vec<String>,
) -> Result<HashSet<String>, String> {
    let state = state.clone();
    let archive = archive.to_owned();
    let stage = stage.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut paths = HashSet::new();
        for prefix in prefixes {
            extract_zip_tracking(&archive, &stage, &prefix, &[], Some(&state), Some(&mut paths))?;
        }
        Ok(paths)
    }).await.map_err(|error| error.to_string())?
}
