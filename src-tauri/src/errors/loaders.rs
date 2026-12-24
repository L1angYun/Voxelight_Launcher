//! What installing a loader or OptiFine can refuse.

// Distinct details keep diagnostics useful while errors.rs gives each class a
// translatable code. The version-mismatch detail carries both versions for the
// renderer, so its format is part of that mapping.
pub(crate) const OPTIFINE_READ_FAILED: &str = "无法读取 OptiFine 安装器 JAR";
pub(crate) const OPTIFINE_SIZE_INVALID: &str = "OptiFine 安装器 JAR 大小无效或超过 256 MiB";
pub(crate) const OPTIFINE_NAME_INVALID: &str = "OptiFine 文件名无效";
pub(crate) const OPTIFINE_OPEN_FAILED: &str = "无法打开 OptiFine JAR";
pub(crate) const OPTIFINE_NOT_JAR: &str = "所选文件不是有效的 OptiFine JAR";
pub(crate) const OPTIFINE_INVALID: &str = "所选 JAR 不是有效的 OptiFine 安装器（缺少 Patcher/OptiFineTweaker）";
pub(crate) const OPTIFINE_FILENAME_INVALID: &str = "无法从文件名识别 OptiFine 对应的 Minecraft 版本（应类似 OptiFine_1.20.4_HD_U_I7.jar）";
pub(crate) const OPTIFINE_CHANGED: &str = "所选 OptiFine 安装器在检查后发生变化，请重新选择文件";
pub(crate) const OPTIFINE_VERSION_MISMATCH_PREFIX: &str = "所选 OptiFine 安装器适用于 Minecraft ";
pub(crate) const OPTIFINE_VERSION_MISMATCH_INFIX: &str = "，与目标版本 ";
pub(crate) const OPTIFINE_VERSION_MISMATCH_SUFFIX: &str = " 不匹配";

/// OptiFine is published only on optifine.net, which offers no checksum, and
/// the one download source the launcher could use (BMCLAPI) has no hash from
/// OptiFine either. Its installer is code the launcher runs, so it is never
/// downloaded: the user imports the JAR they got from optifine.net instead.
pub(crate) const OPTIFINE_ONLINE_UNAVAILABLE: &str = "OptiFine 无法在线安装：其下载没有可校验的官方校验值。请从 optifine.net 下载安装器，再导入本地 JAR";

pub(crate) const LOADER_BUILD_UNSUPPORTED: &str = "启动器无法安装此 Forge 版本，请选择其他版本";
