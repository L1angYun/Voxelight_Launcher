//! What Modrinth requests can report.

use crate::errors::AppError;


pub(crate) const MODRINTH_UNREACHABLE: &str = "无法连接 Modrinth，请检查网络后重试";
pub(crate) const MODRINTH_READ_FAILED: &str = "读取 Modrinth 响应失败，请重试";
pub(crate) const MODRINTH_RATE_LIMITED: &str = "Modrinth 请求过于频繁，请稍后重试";
pub(crate) const MODRINTH_NOT_FOUND: &str = "Modrinth 项目或版本不存在";

pub(crate) const VERSION_PAGE_LIMIT: &str = "资源版本分页超过上限，请打开项目页面查看更早版本";

pub(crate) const SEARCH_PAGE_LIMIT: &str = "搜索分页超过 10000 项限制";
/// Prefix of a Discover request refused before anything was sent; the rest
/// names the invalid part.
pub(crate) const DISCOVER_REQUEST_INVALID: &str = "资源搜索请求无效：";

pub(crate) fn no_compatible_version(game: &str, loader: Option<&str>) -> AppError {
    AppError::new("resource.noCompatibleVersion")
        .with_param("gameVersion", game)
        .with_param("loader", loader.unwrap_or("vanilla"))
        .with_detail(format!(
            "没有适用于 Minecraft {game} / {} 的兼容版本",
            loader.unwrap_or("vanilla")
        ))
}
