//! The Java agent that signs third-party accounts in.

use crate::{
    loader_profiles::controlled_loader_fetch, state::LauncherState,
    storage::{safe_join, validate_id},
};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};

pub(crate) async fn authlib_injector(state: &LauncherState) -> Result<PathBuf, String> {
    let api = "https://authlib-injector.yushi.moe/artifact/latest.json";
    let metadata = crate::sources::parse_json(
        &controlled_loader_fetch(&state.control, crate::metadata_fetch::fetch_bytes(state.client()?, api, 1024 * 1024)).await?,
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
    let (bytes, ()) = controlled_loader_fetch(&state.control, crate::metadata_fetch::fetch_loader_artifact_bytes(state, url, 16 * 1024 * 1024, &source, |bytes| {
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
