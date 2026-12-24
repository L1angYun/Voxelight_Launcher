//! What copying, backing up and switching an instance can refuse.

pub(crate) const BASE_VERSION_UNKNOWN: &str = "无法确定此实例的基础 Minecraft 版本，请先确认对应版本配置文件存在";
pub(crate) const LOADER_BACKUP_FAILED_PREFIX: &str = "更换加载器前备份实例失败：";
/// Why an instance inventory or archive cannot be made. errors.rs gives each
/// a loader-switch code, so the user learns why the backup was refused.
pub(crate) const LINKS_REFUSED: &str = "拒绝通过符号链接或目录联接访问实例文件";
pub(crate) const TREE_SPECIAL_FILE: &str = "实例包含不支持的特殊文件";
pub(crate) const TREE_TOO_DEEP: &str = "实例目录层级超过 64，拒绝继续扫描";
pub(crate) const TREE_TOO_MANY_ENTRIES: &str = "实例文件和目录超过 200000 项，请先整理后重试";
pub(crate) const TREE_TOO_MANY_FILES: &str = "实例文件超过 100000 个，请先整理后重试";
pub(crate) const TREE_TOO_LARGE: &str = "实例超过 32 GiB，请使用系统备份工具处理";
pub(crate) const BACKUP_CHANGED: &str = "备份期间实例文件发生变化，请关闭游戏后重试";
pub(crate) const BACKUP_NO_SPACE_PREFIX: &str = "备份所在磁盘可用空间不足：";
pub(crate) const BACKUP_NO_SPACE_NEEDED: &str = "需要约 ";
pub(crate) const BACKUP_NO_SPACE_AVAILABLE: &str = " MB，可用 ";

/// The needed and available MB a free-space refusal names, for errors.rs.
pub(crate) fn backup_space_shortfall(reason: &str) -> Option<(u64, u64)> {
    let rest = reason
        .strip_prefix(BACKUP_NO_SPACE_PREFIX)?
        .strip_prefix(BACKUP_NO_SPACE_NEEDED)?;
    let (needed, available) = rest.split_once(BACKUP_NO_SPACE_AVAILABLE)?;
    Some((needed.parse().ok()?, available.strip_suffix(" MB")?.parse().ok()?))
}
