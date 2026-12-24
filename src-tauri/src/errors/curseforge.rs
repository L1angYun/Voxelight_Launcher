//! What CurseForge requests can report.

/// The answer to a 404: a project or file CurseForge no longer has.
pub(crate) const NOT_FOUND: &str = "CurseForge 项目或文件不存在";
pub(crate) const CF_UNREACHABLE: &str = "CurseForge 连接失败，请检查网络后重试";
pub(crate) const CF_READ_FAILED: &str = "读取 CurseForge 数据失败";
pub(crate) const CF_REFUSED: &str = "CurseForge 拒绝访问，请检查你自己的 API Key、账号权限或该资源的第三方分发授权";
pub(crate) const CF_RATE_LIMITED: &str = "CurseForge 请求过于频繁，请稍后重试";

/// Starts the refusal of a CurseForge file the launcher must not download:
/// the file id follows, then a line break and the explanation.
pub(crate) const MANUAL_DOWNLOAD: &str = "CurseForge 文件需要手动下载：";

/// A required dependency cannot be fetched by the launcher. The JSON part is
/// split off by `errors::expected` into `resource.dependencyManualDownload`.
pub(crate) const DEPENDENCY_MANUAL_DOWNLOAD: &str = "CurseForge 必需前置需要手动下载：";

/// A cross-category required dependency (e.g. a mod needed by a resource pack
/// or shader) is not enabled in its own folder and must be installed first.
pub(crate) const DEPENDENCY_INSTALL_FIRST: &str = "需要先安装跨分类必需前置：";
