//! What importing from another launcher can refuse.

/// Coded failures. `errors.rs` turns each one into a translated message.
pub(crate) const SOURCE_NOT_FOUND: &str = "launcherSource.notFound";
pub(crate) const SOURCE_UNSUPPORTED: &str = "launcherSource.unsupported";
pub(crate) const SOURCE_INSIDE_DATA: &str = "launcherSource.insideData";
pub(crate) const SOURCE_OVERLAPS_GAME_FOLDER: &str = "launcherSource.overlapsGameFolder";
pub(crate) const SOURCE_REQUIRES_VERSION: &str = "launcherSource.requiresVersion";
pub(crate) const SOURCE_REQUIRES_LOADER_VERSION: &str = "launcherSource.requiresLoader";
pub(crate) const SOURCE_CHANGED: &str = "launcherSource.changed";
pub(crate) const SOURCE_LINKS: &str = "launcherSource.links";
pub(crate) const SOURCE_NOT_INSTANCE: &str = "launcherSource.notAnInstance";
pub(crate) const SOURCE_TOO_MANY: &str = "launcherSource.tooMany";
pub(crate) const SOURCE_NO_SPACE_PREFIX: &str = "launcherSource.noSpace:";
pub(crate) const SOURCE_TOO_LARGE_PREFIX: &str = "launcherSource.tooLarge:";
pub(crate) const SOURCE_INVALID_PROFILE_PREFIX: &str = "launcherSource.invalidProfile:";
pub(crate) const SOURCE_UNAVAILABLE_PREFIX: &str = "launcherSource.unavailable:";
pub(crate) const SOURCE_DISMISS_FAILED_PREFIX: &str = "launcherSource.dismissFailed:";
pub(crate) const SOURCE_KEPT_STAGE_PREFIX: &str = "无法提交导入的实例，完整暂存目录保留在";
pub(crate) const SOURCE_KEPT_FILES_PREFIX: &str = "实例文件已完整保留在";
pub(crate) const SOURCE_KEPT_SEPARATOR: &str = "：";
