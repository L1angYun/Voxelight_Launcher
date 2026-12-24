//! What importing and updating a modpack can refuse.

pub(crate) const PLATFORM_UNREACHABLE: &str = "整合包平台连接失败，请检查网络";
pub(crate) const NOT_MRPACK: &str = "所选版本不是标准 .mrpack 文件";
/// Followed by the status and a hint.
pub(crate) const PLATFORM_REFUSED: &str = "整合包平台请求失败（HTTP ";
pub(crate) const PLATFORM_INTERRUPTED: &str = "整合包元数据传输失败";

/// A detail prefix: an install needs files the launcher may not download.
/// Followed by the list.
pub(crate) const MANUAL_DOWNLOAD: &str = "以下文件的作者不允许第三方应用下载，已停止，没有做任何改动。请在各自页面手动下载：";
/// A CurseForge file that is not a release (maps to `modpack.versionMismatch`).
pub(crate) const NOT_RELEASE: &str = "所选 CurseForge 整合包文件不是正式版";
/// A manifest entry CurseForge does not return (the file, or its project).
pub(crate) const MANIFEST_FILE_MISSING: &str = "CurseForge 清单引用的文件不存在";
pub(crate) const MANIFEST_PROJECT_MISSING: &str = "CurseForge 清单引用的项目不存在";

pub(crate) const MISSING_GAME_VERSION: &str = "modpack.missingGameVersion";
pub(crate) const CONFLICTING_LOADERS: &str = "modpack.conflictingLoaders";
pub(crate) const UNSUPPORTED_MMC_FORMAT: &str = "modpack.unsupportedMmcFormat";

pub(crate) const UNMANAGED: &str = "此实例不是由启动器在线安装的整合包，无法更新";
pub(crate) const PLAN_CHANGED: &str = "查看更新计划后实例文件发生了变化，请重新查看计划";
pub(crate) const NOT_NEWER: &str = "所选版本不比当前版本新，整合包更新不会降级";
pub(crate) const VERSION_MISMATCH: &str = "所选版本不属于这个整合包";
pub(crate) const DEPENDENCY_DRIFT: &str = "实例的 Minecraft 版本或加载器与整合包记录不一致，无法生成更新计划";
pub(crate) const CONFLICT_CHOICE_INVALID: &str = "冲突选择包含计划之外的文件";
pub(crate) const STAGE_MISMATCH: &str = "更新副本与计划不一致，原实例未改变";
pub(crate) const SHARED_ROOT: &str = "共享游戏根目录或启动器目录中的实例不能原地更新整合包";
pub(crate) const LOCK_INVALID: &str = "新版本的文件记录无法写成有效的锁文件，原实例未改变";
pub(crate) const MANUAL_DOWNLOAD_REQUIRED: &str = "更新需要的部分文件不允许启动器下载，请先手动放入，原实例未改变";
/// The new version's pack ZIP itself may not be downloaded by the launcher; a
/// hand-downloaded ZIP is no update, so the plan refuses instead of listing it.
pub(crate) const PACK_NOT_DOWNLOADABLE: &str = "CurseForge 不允许启动器下载这个整合包版本，无法在线更新到它，原实例未改变";
