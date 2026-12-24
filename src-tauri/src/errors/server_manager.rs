//! What managing and importing a local server can refuse.

pub(crate) const CONSOLE_TIMEOUT: &str = "服务端控制台写入超时，请尝试强制停止服务端";
pub(crate) const PROCESS_UNVERIFIED: &str = "无法确认服务端进程状态";
pub(crate) const EULA_NOT_RESTORED: &str = "无法还原 eula.txt：";
pub(crate) const SETTINGS_CONFLICT: &str = "服务端设置已在外部更改：";
pub(crate) const SETTINGS_RECOVERY: &str = "服务端设置没有完整保存，配置文件正被其他程序使用或更改";
pub(crate) const SETTINGS_NOT_RESTORED: &str = "无法替换服务端配置，且无法还原 server.properties";
pub(crate) const SERVER_STILL_RUNNING: &str = "此服务端仍在其他启动器会话中运行，请先停止该进程，PID ";

pub(crate) const IMPORTED_JAR_MISSING: &str = "找不到导入的服务端 JAR，请重新导入此服务端";
pub(crate) const IMPORTED_ARGS_MISSING: &str = "找不到导入服务端的 win_args.txt 参数文件，请重新导入此服务端";
pub(crate) const IMPORTED_RECORD_INVALID: &str = "导入的服务端记录无效，请重新导入";

pub(crate) const IMPORT_INSTALLER: &str = "这是服务端安装器，不是服务端。请先运行它安装服务端，再导入安装生成的文件夹。";
pub(crate) const IMPORT_ARGS_FILE: &str = "这个服务端只包含 Unix 参数文件（缺少 win_args.txt），无法在 Windows 上导入。";
pub(crate) const IMPORT_ARGS_INVALID: &str = "服务端的 win_args.txt 包含不受支持或不安全的 Java 参数，无法导入或启动。";
pub(crate) const IMPORT_NEEDS_FOLDER: &str = "这个 JAR 无法单独启动：它需要安装时所在文件夹里的库和服务端文件。请改为导入那个文件夹。";
pub(crate) const IMPORT_JAR_NAME: &str = "服务端 JAR 的文件名无法使用：须以 .jar 结尾，不能以 @ 或 - 开头，也不能是 Windows 保留的名称。请重命名后再导入";
pub(crate) const IMPORT_PROPERTIES_TEXT: &str = "导入的 server.properties 不是 UTF-8 文本、超过 1 MiB 或无法读取";
pub(crate) const IMPORT_NO_JAR: &str = "这个文件夹里没有启动器能运行的服务端 JAR。";
/// Followed by the server.properties key the launcher cannot manage.
pub(crate) const IMPORT_PROPERTIES: &str = "导入的 server.properties 中有超出启动器范围的设置：";
pub(crate) const IMPORT_NOT_JAR: &str = "所选文件不是有效的 JAR";
pub(crate) const IMPORT_OWN_DATA: &str = "不能导入启动器自己的数据文件夹或其中的内容";
pub(crate) const IMPORT_LINKS: &str = "服务端文件夹中有符号链接、目录联接或特殊文件，无法导入";
pub(crate) const IMPORT_TOO_LARGE: &str = "要导入的服务端超过启动器的限制（10 万个文件、32 GiB、64 层目录，或超过 2 GiB 的 JAR），无法导入";
pub(crate) const IMPORT_CHANGED: &str = "复制期间服务端的文件发生变化或无法读取。如果它正在运行，请先停止，再重新导入。";
