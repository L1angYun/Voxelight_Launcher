//! What signing in can report.

pub const CLIENT_MISSING: &str = "请先在设置中填写你自己合法注册的 Microsoft 应用 Client ID，并为个人 Microsoft 账号开启公共客户端/设备代码流；Minecraft/Xbox 服务可能还要求应用准入。不能使用其它启动器的 Client ID。";
pub const CLIENT_REJECTED: &str =
    "Microsoft 应用配置被拒绝，请开启公共客户端流并支持个人 Microsoft 账号，再重试登录。";
pub const APP_NOT_APPROVED: &str = "Microsoft 账号已登录成功，但此应用尚未通过 Mojang 的 Minecraft API 审核。请完成应用审核或使用已获准的 Client ID。";
pub const AUTH_RATE_LIMITED: &str = "认证请求过于频繁，请稍后重试。";
pub const GAME_NOT_OWNED: &str = "此账号没有可验证的 Minecraft Java 所有权，请检查购买记录或有效的 Game Pass 权限";
pub const GRANT_EXPIRED: &str = "登录授权已失效或需要重新确认，请重新登录";
pub const XBOX_PROFILE_MISSING: &str = "此 Microsoft 账号尚未建立 Xbox 档案，请先访问 Xbox 官网完成创建";
pub const XBOX_REGION_UNSUPPORTED: &str = "该地区的 Xbox Live 服务不可用";
pub const XBOX_AGE_CHECK: &str = "Xbox 要求完成年龄或成人身份验证，请到 Xbox 官网处理";
pub const XBOX_FAMILY_REQUIRED: &str = "此儿童账号需要加入 Microsoft 家庭并获得监护人许可";
pub const MC_EXCHANGE_FAILED: &str =
    "Minecraft 令牌交换失败，请检查应用的 Minecraft 服务准入与账号权限";
pub const XBOX_FAILED: &str =
    "Xbox Live 认证失败，请检查账号档案、账号限制和应用的 Xbox/Minecraft 访问权限。";
