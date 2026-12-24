//! Where a modpack is put together before it becomes an instance.

use crate::storage::safe_join;
use std::path::{Path, PathBuf};

/// Import staging lives beside `versions/`, not inside it: PCL and HMCL list
/// every folder in `versions/`, and a crash must not leave a fake instance
/// there. It stays on the same volume so publishing is a rename.
pub(crate) const PACK_STAGING_DIRECTORY: &str = ".voxelight-staging";

/// A disposable but exclusively owned staging directory for pack extraction.
pub(crate) fn pack_staging_directory(root: &Path) -> Result<crate::staging::StagingDirectory, String> {
    let parent = safe_join(root, PACK_STAGING_DIRECTORY)?;
    std::fs::create_dir_all(&parent)
        .map_err(|error| format!("无法创建整合包暂存目录：{error}"))?;
    crate::staging::StagingDirectory::create_locked(safe_join(
        &parent,
        &format!(".pack-staging-{}", uuid::Uuid::new_v4()),
    )?)
}

/// A complete stage that could not be published is renamed to this prefix
/// (or, if even that fails, marked with `KEPT_STAGE_MARKER`). The startup
/// sweep removes only `.pack-staging-*` and `.copy-*` without the marker, so
/// the folder an error message names is still there after a restart.
pub(crate) const KEPT_STAGE_PREFIX: &str = ".kept-";
pub(crate) const KEPT_STAGE_MARKER: &str = ".voxelight-kept";

/// Keep a finished stage the final rename could not publish, and return where
/// it now is.
pub(crate) fn keep_unpublished_stage(stage: &Path) -> PathBuf {
    let name = stage
        .file_name()
        .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
        .unwrap_or_default();
    if let Some(parent) = stage.parent().filter(|_| !name.is_empty()) {
        if let Ok(kept) = safe_join(parent, &format!("{KEPT_STAGE_PREFIX}{name}")) {
            if std::fs::rename(stage, &kept).is_ok() {
                return kept;
            }
        }
    }
    let _ = std::fs::write(stage.join(KEPT_STAGE_MARKER), b"");
    stage.to_owned()
}
