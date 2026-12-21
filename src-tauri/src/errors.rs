use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: String,
    pub params: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AppError {
    pub fn new(code: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            params: BTreeMap::new(),
            detail: None,
        }
    }

    pub fn with_param(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.params.insert(key.into(), value.into());
        self
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn internal(detail: impl Into<String>) -> Self {
        Self::new("internal.unexpected").with_detail(detail)
    }
}

pub type AppResult<T> = Result<T, AppError>;
pub(crate) const STORAGE_STATE_CHANGED: &str = "数据文件已被其他程序修改，为保留最新数据未保存。";
pub(crate) const RESOURCE_RECOVERY_RUNNING: &str = "resource.recoveryRunning";
pub(crate) const RESOURCE_RECOVERY_CONFLICT: &str = "resource.recoveryConflict";
pub(crate) const RESOURCE_RECOVERY_INCOMPLETE: &str = "resource.recoveryIncomplete";
pub(crate) const RESOURCE_RECOVERY_NOT_NEEDED: &str = "resource.recoveryNotNeeded";
pub(crate) const RESOURCE_RECOVERY_REQUIRED: &str = "存在未完成的资源事务，请先在更新历史中恢复。";
pub(crate) const RESOURCE_HISTORY_UNREADABLE_PREFIX: &str = "无法读取资源事务记录：";
pub(crate) const RESOURCE_PLAN_CHANGED: &str = "待更新资源已改变，请重新检查更新";
pub(crate) const RESOURCE_NOT_NEWER: &str = "无法确认所选文件的发布时间晚于当前文件，更新不会降级";
/// Followed by the human-readable name of the enabled incompatible project.
pub(crate) const RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX: &str = "已启用不兼容的项目：";
/// Followed by the replaced filename, a newline and the missing mod IDs.
pub(crate) const RESOURCE_BUNDLE_MISSING_PREFIX: &str = "替换文件缺少模组：";
/// Followed by the reason (too many projects or too deep).
pub(crate) const RESOURCE_DEPENDENCY_LIMIT_PREFIX: &str = "必需前置依赖图超出安全上限：";
/// Followed by the project name involved in the required-dependency cycle.
pub(crate) const RESOURCE_DEPENDENCY_CYCLE_PREFIX: &str = "必需前置存在循环依赖：";
/// Followed by `<project name>\t<reason>` when a required dependency has no
/// usable compatible file or fails validation.
pub(crate) const RESOURCE_DEPENDENCY_UNAVAILABLE_PREFIX: &str = "必需前置不可用：";
/// Followed by the conflict description (two required versions or colliding filenames).
pub(crate) const RESOURCE_DEPENDENCY_CONFLICT_PREFIX: &str = "必需前置冲突：";
pub(crate) const RESTORE_PENDING: &str = "此实例有未完成的备份恢复或整合包更新，请先在实例备份中恢复，再启动或修改实例。";
pub(crate) const CONVERSION_PENDING: &str = "此实例有未完成的转换，请先恢复转换再启动或修改实例。";
pub(crate) const CONVERSION_CONFLICT_PREFIX: &str = "实例中已有同名文件，请换一个转换目标文件夹名：";
pub(crate) const EXPORT_DEPENDENCIES_PREFIX: &str = "无法确定实例依赖，已停止导出：";
/// Followed by `<file name>` and one of the endings that say what was kept.
const RESOURCE_SAME_NAME: [(&str, &str); 3] = [
    (RESOURCE_SAME_NAME_PREFIX, RESOURCE_SAME_NAME_SUFFIX),
    ("已存在内容不同的同名文件 ", "，已保留原文件，请先备份或重命名"),
    ("已存在同名文件 ", "，停用的副本未更新，原目录未改变"),
];
pub(crate) const RESOURCE_SAME_NAME_PREFIX: &str = "已存在不同内容的同名文件 ";
pub(crate) const RESOURCE_SAME_NAME_SUFFIX: &str = "。为保留现有内容，请先备份或重命名该文件。";
/// Followed by the folder that holds the files a failed batch deletion could not put back.
pub(crate) const RESOURCE_DELETE_INCOMPLETE_PREFIX: &str = "删除资源失败，未能还原的文件保留在：";
pub(crate) const SERVER_FORCE_STOP_ONLY: &str = "server.forceStopOnly";
pub(crate) const SERVER_FORCE_STOP_FAILED: &str = "server.forceStopFailed";
pub(crate) const SERVER_PROCESS_UNAVAILABLE: &str = "server.processUnavailable";
pub(crate) const LOADER_INSTALLER_INCOMPLETE: &str = "loader.installerIncomplete";
/// Followed by `<loader>\t<exit code>\t<technical text>`. An empty exit code
/// field means the process reported no exit code.
/// How every refusal starts while an install or launch preparation holds the operation lock.
pub(crate) const OPERATION_BUSY_PREFIX: &str = "已有安装或启动准备任务运行";
pub(crate) const LOADER_INSTALLER_FAILED_PREFIX: &str = "loader.installerFailed:";
/// Used when the installer exited without reporting an exit code.
pub(crate) const LOADER_INSTALLER_FAILED_NO_CODE: &str = "loader.installerFailedNoCode";
/// Followed by `<loader>\t<minutes>\t<technical text>`.
pub(crate) const LOADER_INSTALLER_TIMEOUT_PREFIX: &str = "loader.installerTimeout:";
/// Followed by `<loader>\t<loader version>\t<game version>\t<technical text>`.
pub(crate) const LOADER_VERSION_UNAVAILABLE_PREFIX: &str = "loader.versionUnavailable:";
/// `<prefix><reason>（<cause>）`, then the kept backup's path after the separator if there is one.
pub(crate) const LOADER_ROLLBACK_FAILED_PREFIX: &str = "加载器更换失败，无法还原原版本配置：";
pub(crate) const LOADER_ROLLBACK_BACKUP_SEPARATOR: &str = "；已保留更换前备份：";
pub(crate) const INSTALL_GAME_RUNNING: &str = "同一游戏目录中有游戏正在运行。请先退出游戏，再安装版本或加载器。";
/// A game record from the last session could not be checked yet, so any game
/// folder may still be in use by that game.
pub(crate) const GAME_RECOVERY_PENDING: &str = "正在确认上次运行的游戏是否仍在运行，请稍后再试。";
/// Factory-reset refusals. These deliberately do not reuse the launcher-update
/// texts: the user is restoring the launcher, not installing an update.
pub(crate) const RESET_GAME_RUNNING: &str = "有游戏正在运行，请先退出游戏后再还原初始状态。";
pub(crate) const RESET_SERVER_RUNNING: &str = "有托管服务端正在运行，请先停止服务端后再还原初始状态。";
pub(crate) const RESET_DOWNLOADS_ACTIVE: &str =
    "有下载任务正在运行、排队或已暂停，请先完成或取消这些任务后再还原初始状态。";
/// A saved key, proxy credential or other non-account secret could not be
/// erased, so the reset stopped before it changed any state. The detail after
/// the colon names the failing operation.
pub(crate) const RESET_SECRETS_LOCKED: &str = "无法删除已保存的密钥，启动器未被还原";
/// The reset committed its new state, but an account token could not be erased
/// yet. Its id stays queued, so the next start finishes the deletion.
pub(crate) const RESET_CREDENTIALS_PENDING: &str = "还原初始状态时未能删除全部加密凭据";

pub(crate) const LOADER_REINSTALL_PREFIX: &str = "加载器版本元数据损坏，需重新安装：";
pub(crate) const LOADER_ARTIFACT_MISSING_PREFIX: &str = "缺少安装器后处理生成的文件：";
pub(crate) const GAME_FOLDER_NOT_FOUND: &str = "gameFolder.notFound";
pub(crate) const GAME_FOLDER_UNSUPPORTED: &str = "gameFolder.unsupported";
pub(crate) const GAME_FOLDER_UNAVAILABLE_PREFIX: &str = "gameFolder.unavailable:";
/// Reason codes of `gameFolder.unavailable`; the interface translates them.
pub(crate) const GAME_FOLDER_INVALID_PATH: &str = "invalidPath";
pub(crate) const GAME_FOLDER_OPEN_FAILED: &str = "openFailed";
pub(crate) const GAME_FOLDER_DRIVE_MISSING: &str = "driveMissing";
pub(crate) const GAME_FOLDER_NESTED: &str = "gameFolder.nested";
pub(crate) const GAME_FOLDER_DATA_DIRECTORY: &str = "gameFolder.dataDirectory";
/// Bringing instances over from another launcher. Each code names a reason the
/// import dialog can explain before anything is copied.
pub(crate) const LAUNCHER_SOURCE_NO_SPACE: &str = "launcherSource.noSpace";
pub(crate) const LAUNCHER_SOURCE_TOO_LARGE: &str = "launcherSource.tooLarge";
pub(crate) const LAUNCHER_SOURCE_INVALID_PROFILE: &str = "launcherSource.invalidProfile";
pub(crate) const LAUNCHER_SOURCE_UNAVAILABLE: &str = "launcherSource.unavailable";
pub(crate) const LAUNCHER_SOURCE_DISMISS_FAILED: &str = "launcherSource.dismissFailed";
pub(crate) const LAUNCHER_SOURCE_KEPT_STAGE: &str = "launcherSource.keptStage";
pub(crate) const LAUNCHER_SOURCE_KEPT_FILES: &str = "launcherSource.keptFiles";
pub(crate) const INSTANCE_SHARED_ROOT: &str = "instance.sharedRootRequired";
pub(crate) const INSTANCE_DELETE_CONFIRM_REQUIRED: &str = "instance.deleteConfirmRequired";
/// Followed by the names of the instances that inherit from the folder, one
/// per line. Deleting the folder would stop every one of them from launching.
pub(crate) const INSTANCE_DELETE_DEPENDANTS_PREFIX: &str = "instance.deleteDependants:";
pub(crate) const INSTANCE_OFFICIAL_NAME: &str = "instance.officialVersionName";
/// A loader switch would rewrite a version profile that is not the instance's
/// own: an official version, a complete standalone profile, or a folder other
/// instances inherit from.
pub(crate) const INSTANCE_LOADER_SWITCH_SHARED: &str = "instance.loaderSwitchShared";
/// A loader switch would rewrite the version folder a loader installer created
/// (for example `fabric-loader-0.16.9-1.21.1`), which the next install of that
/// loader overwrites again. A copy of the instance can be switched.
pub(crate) const INSTANCE_LOADER_SWITCH_INSTALLER_FOLDER: &str = "instance.loaderSwitchInstallerFolder";
/// The selected backup was made of another kind of instance (for example the
/// managed instance before its conversion), so it cannot be restored in place.
pub(crate) const BACKUP_KIND_MISMATCH: &str = "backup.kindMismatch";
/// Followed by the operating-system failure when the folder could not be moved
/// to the Recycle Bin. The files were not deleted.
pub(crate) const INSTANCE_RECYCLE_FAILED_PREFIX: &str = "instance.recycleFailed:";
/// Followed by the reason this path's volume cannot use the Recycle Bin. The
/// interface offers the separately confirmed permanent delete instead.
pub(crate) const INSTANCE_RECYCLE_UNAVAILABLE_PREFIX: &str = "instance.recycleUnavailable:";
/// Followed by the stable reason code of an unlaunchable version folder.
pub(crate) const INSTANCE_LAUNCH_BLOCKED_PREFIX: &str = "instance.launchBlocked:";
pub(crate) const QUICK_PLAY_UNAVAILABLE: &str = "该存档暂时无法快速游玩，请刷新后重试";
pub(crate) const GAME_RECORD_FAILED_PREFIX: &str = "无法保存游戏进程记录：";
pub(crate) const JAVA_HEAP_32BIT_PREFIX: &str = "32 位 Java 的最大内存上限为 ";
pub(crate) const GAME_JAVA_64BIT_PREFIX: &str = "游戏需要 64 位 Java";
/// The parts of a Java refusal that `java_mismatch` reads back.
pub(crate) const JAVA_NEEDED: &str = "需要 Java ";
pub(crate) const JAVA_OR_NEWER: &str = " 或更高版本";
pub(crate) const JAVA_FOUND: &str = "；检测到的 Java 主版本：";
pub(crate) const JAVA_SELECTED: &str = "，当前选择 Java ";
pub(crate) const JAVA_MANAGED_DAMAGED: &str = "所选的托管 Java 未通过完整性检查";
pub(crate) const JAVA_PATH_INVALID: &str = "Java 路径无效或无法运行";
pub(crate) const JAVA_INSTANCE_PIN: &str = "实例设置中的";
pub(crate) const CLASSPATH_SEPARATOR_PREFIX: &str = "Java 类路径不能包含分号：";
pub(crate) const RETRY_OTHER_FOLDER_PREFIX: &str = "download.retryOtherFolder:";
pub(crate) const INSTANCE_FOLDER_UNSAFE: &str = "instance.folderUnsafe";
pub(crate) const INSTANCE_FOLDER_NAME_INVALID: &str = "instance.folderNameInvalid";
pub(crate) const INSTANCE_FOLDER_NAME_TAKEN: &str = "instance.folderNameTaken";
pub(crate) const SHARED_EXPORT_SIZE_PREFIX: &str = "instance.exportSizeLimit:";
pub(crate) const INSTANCE_CREATE_UNSUPPORTED_LOADER: &str = "instance.createUnsupportedLoader";
pub(crate) const INSTANCE_CONVERT_UNSUPPORTED: &str = "instance.convertUnsupported";
pub(crate) const INSTANCE_CONVERT_NOT_NEEDED: &str = "instance.convertNotNeeded";
pub(crate) const INSTANCE_CONVERSION_NOT_PENDING: &str = "instance.conversionNotPending";
pub(crate) const INSTANCE_ISOLATION_UNSUPPORTED: &str = "instance.isolationUnsupported";
pub(crate) const INSTANCE_ISOLATION_COPY_ONLY: &str = "instance.isolationCopyOnly";
pub(crate) const PROFILE_CONFLICT_PREFIX: &str = "版本配置的来源无法确认，原文件已保留：";
pub(crate) const PROFILE_OFFLINE_UNVERIFIED_PREFIX: &str =
    "离线状态下无法校验现有版本配置，请联网一次后再启动：";
pub(crate) const ACCOUNT_SESSION_CHANGED: &str = "账号会话已更换或移除，请重新选择账号";
pub(crate) const CREDENTIAL_CLEANUP_PENDING: &str = "账号已从资料中移除，但加密凭据清理待重试";
pub(crate) const CREDENTIAL_RECOVERY_FAILED: &str = "无法恢复账号原有的加密凭据，请重新登录";

impl From<String> for AppError {
    fn from(detail: String) -> Self {
        expected(detail)
    }
}

impl From<&str> for AppError {
    fn from(detail: &str) -> Self {
        expected(detail)
    }
}

fn megabytes(value: &str) -> u64 {
    let bytes = value.trim().parse::<u64>().unwrap_or(0);
    bytes.saturating_add(1024 * 1024 - 1) / (1024 * 1024)
}

fn assistant_provider_error(detail: &str) -> AppError {
    let detail = detail.strip_prefix(crate::assistant::ASSISTANT_PROVIDER_ERROR)
        .unwrap_or(detail)
        .trim_start_matches([':', '：'])
        .trim();
    let http = detail.strip_prefix("HTTP ").and_then(|rest| {
        let (code, message) = rest.split_once(' ').unwrap_or((rest, ""));
        let status = code.parse::<u16>().ok().filter(|n| (100..=599).contains(n))?;
        Some((status, message.trim_start_matches('—').trim()))
    });
    let (status, message) = match http {
        Some((status, message)) => (Some(status), message),
        None => (None, detail),
    };
    if let Some(category) = message.strip_prefix("category=") {
        let mut error = AppError::new("assistant.providerError").with_param("kind", category);
        if let Some(status) = status { error = error.with_param("status", status); }
        return error;
    }
    let mut error = AppError::new("assistant.providerError")
        .with_param("kind", crate::assistant::llm::classify_failure(status, message))
        .with_detail(message);
    if let Some(status) = status {
        error = error.with_param("status", status);
    }
    error
}

pub fn expected(detail: impl Into<String>) -> AppError {
    let detail = detail.into();
    if crate::network::Error::is_code(&detail) {
        return AppError::new(detail);
    }
    if matches!(
        detail.as_str(),
        crate::modpacks::UNSUPPORTED_MMC_FORMAT
            | crate::modpacks::MISSING_GAME_VERSION
            | crate::modpacks::CONFLICTING_LOADERS
            | GAME_FOLDER_NOT_FOUND
            | GAME_FOLDER_UNSUPPORTED
            | GAME_FOLDER_NESTED
            | GAME_FOLDER_DATA_DIRECTORY
            | INSTANCE_SHARED_ROOT
            | INSTANCE_DELETE_CONFIRM_REQUIRED
            | INSTANCE_OFFICIAL_NAME
            | INSTANCE_LOADER_SWITCH_SHARED
            | INSTANCE_LOADER_SWITCH_INSTALLER_FOLDER
            | LOADER_INSTALLER_INCOMPLETE
            | LOADER_INSTALLER_FAILED_NO_CODE
            | SERVER_FORCE_STOP_ONLY
            | SERVER_FORCE_STOP_FAILED
            | SERVER_PROCESS_UNAVAILABLE
            | INSTANCE_FOLDER_UNSAFE
            | INSTANCE_FOLDER_NAME_INVALID
            | INSTANCE_FOLDER_NAME_TAKEN
            | INSTANCE_CREATE_UNSUPPORTED_LOADER
            | INSTANCE_CONVERT_UNSUPPORTED
            | INSTANCE_CONVERT_NOT_NEEDED
            | INSTANCE_CONVERSION_NOT_PENDING
            | INSTANCE_ISOLATION_UNSUPPORTED
            | INSTANCE_ISOLATION_COPY_ONLY
            | crate::content::SCREENSHOT_INVALID
            | crate::content::SCREENSHOT_TOO_LARGE
            | crate::assistant::ASSISTANT_REPLY_TRUNCATED
            | crate::assistant::ASSISTANT_TEXT_TOOL_CALL
            | crate::assistant::ASSISTANT_EMPTY_REPLY
            | "assistant.unsupportedEffort"
            | "assistant.invalidReplay"
            | "assistant.invalidSession"
            | "assistant.invalidHandle"
            | "assistant.sessionLimit"
            | "assistant.recapUnavailable"
            | "assistant.invalidProfile"
            | "assistant.staleProfile"
            | "assistant.profileRecovery"
            | "assistant.defaultReplacement"
    ) {
        return AppError::new(detail);
    }
    if matches!(
        detail.as_str(),
        crate::adopt::SOURCE_NOT_FOUND
            | crate::adopt::SOURCE_UNSUPPORTED
            | crate::adopt::SOURCE_INSIDE_DATA
            | crate::adopt::SOURCE_OVERLAPS_GAME_FOLDER
            | crate::adopt::SOURCE_REQUIRES_VERSION
            | crate::adopt::SOURCE_REQUIRES_LOADER_VERSION
            | crate::adopt::SOURCE_CHANGED
            | crate::adopt::SOURCE_LINKS
            | crate::adopt::SOURCE_NOT_INSTANCE
            | crate::adopt::SOURCE_TOO_MANY
    ) {
        return AppError::new(detail);
    }
    if let Some((size, limit)) = detail.strip_prefix(SHARED_EXPORT_SIZE_PREFIX).and_then(|s| s.split_once('\t')) {
        let limit = megabytes(limit);
        let label = if limit >= 1024 { format!("{} GiB", limit / 1024) } else { format!("{limit} MiB") };
        return AppError::new("instance.exportSizeLimit")
            .with_param("size", megabytes(size))
            .with_param("limit", label)
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::adopt::SOURCE_NO_SPACE_PREFIX) {
        let (needed, available) = rest.split_once('\t').unwrap_or((rest, "0"));
        return AppError::new(LAUNCHER_SOURCE_NO_SPACE)
            .with_param("needed", megabytes(needed))
            .with_param("available", megabytes(available))
            .with_detail(detail);
    }
    if let Some(size) = detail.strip_prefix(crate::adopt::SOURCE_TOO_LARGE_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_TOO_LARGE)
            .with_param("size", megabytes(size))
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(crate::adopt::SOURCE_INVALID_PROFILE_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_INVALID_PROFILE)
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(crate::adopt::SOURCE_UNAVAILABLE_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_UNAVAILABLE)
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::adopt::SOURCE_DISMISS_FAILED_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_DISMISS_FAILED)
            .with_param("reason", rest.trim())
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::adopt::SOURCE_KEPT_STAGE_PREFIX) {
        let (path, reason) = rest.split_once(crate::adopt::SOURCE_KEPT_SEPARATOR).unwrap_or((rest, ""));
        return AppError::new(LAUNCHER_SOURCE_KEPT_STAGE)
            .with_param("path", path.trim())
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::adopt::SOURCE_KEPT_FILES_PREFIX) {
        let (path, reason) = rest.split_once(crate::adopt::SOURCE_KEPT_SEPARATOR).unwrap_or((rest, ""));
        return AppError::new(LAUNCHER_SOURCE_KEPT_FILES)
            .with_param("path", path.trim())
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(names) = detail.strip_prefix(INSTANCE_DELETE_DEPENDANTS_PREFIX) {
        let names: Vec<&str> = names.lines().filter(|name| !name.trim().is_empty()).collect();
        return AppError::new("instance.deleteDependants")
            .with_param("instances", names.join("、"))
            .with_detail(detail);
    }
    if detail == QUICK_PLAY_UNAVAILABLE {
        return AppError::new("launch.quickPlayUnavailable");
    }
    if detail.starts_with(GAME_RECORD_FAILED_PREFIX) {
        return AppError::new("launch.gameRecordFailed").with_detail(detail);
    }
    if detail.starts_with(GAME_JAVA_64BIT_PREFIX) {
        return AppError::new("java.requires64Bit").with_detail(detail);
    }
    if detail.starts_with(JAVA_HEAP_32BIT_PREFIX) {
        return AppError::new("java.heap32Bit")
            .with_param("limitMb", crate::memory::MAX_32BIT_CHOSEN_HEAP_MB)
            .with_detail(detail);
    }
    if let Some(error) = java_mismatch(&detail) {
        return error.with_detail(detail);
    }
    if let Some(path) = detail.strip_prefix(RETRY_OTHER_FOLDER_PREFIX) {
        return AppError::new("download.retryOtherFolder").with_param("path", path);
    }
    if let Some(path) = detail.strip_prefix(CLASSPATH_SEPARATOR_PREFIX) {
        return AppError::new("launch.classpathSeparator")
            .with_param("path", path)
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(INSTANCE_LAUNCH_BLOCKED_PREFIX) {
        return AppError::new("instance.launchBlocked")
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(INSTANCE_RECYCLE_UNAVAILABLE_PREFIX) {
        return AppError::new("instance.recycleUnavailable")
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(INSTANCE_RECYCLE_FAILED_PREFIX) {
        // `<reason code>[:<system error code>]`; the interface translates the
        // reason and shows the system code as it is.
        let (reason, code) = reason
            .trim()
            .split_once(':')
            .map_or((reason.trim(), None), |(reason, code)| (reason, Some(code)));
        let mut error = AppError::new("instance.recycleFailed").with_param("reason", reason);
        if let Some(code) = code {
            error = error.with_param("code", code);
        }
        return error.with_detail(detail);
    }
    if detail == crate::instances::BACKUP_CHANGED {
        return AppError::new("backup.filesChanged").with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(GAME_FOLDER_UNAVAILABLE_PREFIX) {
        return AppError::new("gameFolder.unavailable")
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(id) = detail.strip_prefix(LOADER_REINSTALL_PREFIX) {
        return AppError::new("version.loaderReinstall")
            .with_param("id", id)
            .with_detail(detail);
    }
    if let Some(file) = detail.strip_prefix(CONVERSION_CONFLICT_PREFIX) {
        return AppError::new("instance.conversionConflict").with_param("file", file).with_detail(detail);
    }
    if detail.starts_with(EXPORT_DEPENDENCIES_PREFIX) {
        return AppError::new("instance.exportDependenciesUnknown").with_detail(detail);
    }
    if let Some(id) = detail.strip_prefix(PROFILE_CONFLICT_PREFIX) {
        return AppError::new("version.profileConflict")
            .with_param("id", id.lines().next().unwrap_or_default())
            .with_detail(detail);
    }
    if let Some(id) = detail.strip_prefix(PROFILE_OFFLINE_UNVERIFIED_PREFIX) {
        return AppError::new("version.offlineUnverified")
            .with_param("id", id.lines().next().unwrap_or_default())
            .with_detail(detail);
    }
    if detail.starts_with(LOADER_ARTIFACT_MISSING_PREFIX) {
        return AppError::new("version.loaderArtifactMissing").with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(LOADER_INSTALLER_FAILED_PREFIX) {
        let mut fields = rest.splitn(3, '\t');
        let loader = fields.next().unwrap_or_default();
        let raw_code = fields.next().unwrap_or_default();
        let technical = fields.next().unwrap_or(rest);
        let error = if let Ok(code) = raw_code.parse::<i32>() {
            AppError::new("loader.installerFailed")
                .with_param("loader", loader)
                .with_param("code", code)
        } else {
            AppError::new(LOADER_INSTALLER_FAILED_NO_CODE).with_param("loader", loader)
        };
        return error.with_detail(technical);
    }
    if let Some(rest) = detail.strip_prefix(LOADER_VERSION_UNAVAILABLE_PREFIX) {
        let mut fields = rest.splitn(4, '\t');
        let loader = fields.next().unwrap_or_default();
        let version = fields.next().unwrap_or_default();
        let game = fields.next().unwrap_or_default();
        let technical = fields.next().unwrap_or(rest);
        return AppError::new("loader.versionUnavailable")
            .with_param("loader", loader)
            .with_param("version", version)
            .with_param("game", game)
            .with_detail(technical);
    }
    if let Some(rest) = detail.strip_prefix(LOADER_INSTALLER_TIMEOUT_PREFIX) {
        let mut fields = rest.splitn(3, '\t');
        let loader = fields.next().unwrap_or_default();
        let minutes = fields.next().and_then(|value| value.parse::<u32>().ok()).unwrap_or_default();
        let technical = fields.next().unwrap_or(rest);
        return AppError::new("loader.installerTimeout")
            .with_param("loader", loader)
            .with_param("minutes", minutes)
            .with_detail(technical);
    }
    if let Some(path) = detail.strip_prefix(crate::server_manager::EULA_NOT_RESTORED) {
        return AppError::new("server.eulaNotRestored")
            .with_param("path", path)
            .with_detail(detail);
    }
    if let Some(pid) = detail.strip_prefix(crate::server_manager::SERVER_STILL_RUNNING)
        .and_then(|pid| pid.parse::<u32>().ok())
    {
        return AppError::new("server.stillRunning")
            .with_param("pid", pid)
            .with_detail(detail);
    }
    if let Some(key) = detail.strip_prefix(crate::server_manager::import::IMPORT_PROPERTIES) {
        return AppError::new("server.importProperties")
            .with_param("key", key)
            .with_detail(detail);
    }
    if let Some(files) = detail.strip_prefix(crate::modpacks::MANUAL_DOWNLOAD) {
        return AppError::new("modpack.manualDownload")
            .with_param("files", files)
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::curseforge::MANUAL_DOWNLOAD) {
        let file_id = rest.split_once('\n').map_or(rest, |(id, _)| id);
        return AppError::new("resource.manualDownload")
            .with_param("fileId", file_id)
            .with_detail(detail);
    }
    if let Some((file, ids)) = detail.strip_prefix(RESOURCE_BUNDLE_MISSING_PREFIX).and_then(|rest| rest.split_once('\n')) {
        return AppError::new("resource.bundleReplacementMissing")
            .with_param("file", file)
            .with_param("ids", ids)
            .with_detail(detail);
    }
    if let Some(project) = detail.strip_prefix(RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX) {
        return AppError::new("resource.dependencyIncompatible")
            .with_param("project", project)
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(RESOURCE_DEPENDENCY_LIMIT_PREFIX) {
        return AppError::new("resource.dependencyLimit")
            .with_param("reason", reason)
            .with_detail(detail);
    }
    if let Some(project) = detail.strip_prefix(RESOURCE_DEPENDENCY_CYCLE_PREFIX) {
        return AppError::new("resource.dependencyCycle")
            .with_param("project", project)
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(RESOURCE_DEPENDENCY_UNAVAILABLE_PREFIX) {
        let name = rest.split_once('\t').map_or(rest, |(name, _)| name);
        return AppError::new("resource.dependencyUnavailable")
            .with_param("name", name)
            .with_detail(detail);
    }
    if detail.starts_with(RESOURCE_DEPENDENCY_CONFLICT_PREFIX) {
        return AppError::new("resource.dependencyConflict").with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::curseforge::DEPENDENCY_INSTALL_FIRST) {
        let encoded = rest.rsplit_once('\t').map_or(rest, |(_, encoded)| encoded);
        let value: Value = serde_json::from_str(encoded).unwrap_or(Value::Null);
        let mut error = AppError::new("resource.dependencyInstallFirst")
            .with_param("name", value["name"].as_str().unwrap_or_default());
        if let Some(folder) = value["folder"].as_str().filter(|folder| !folder.is_empty()) {
            error = error.with_param("folder", folder);
        }
        return error.with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::curseforge::DEPENDENCY_MANUAL_DOWNLOAD) {
        let encoded = rest.rsplit_once('\t').map_or(rest, |(_, encoded)| encoded);
        let value: Value = serde_json::from_str(encoded).unwrap_or(Value::Null);
        return AppError::new("resource.dependencyManualDownload")
            .with_param("name", value["name"].as_str().unwrap_or_default())
            .with_param("url", value["url"].as_str().unwrap_or_default())
            .with_param("file", value["file"].as_str().unwrap_or_default())
            .with_param("folder", value["folder"].as_str().unwrap_or("mods"))
            .with_detail(detail);
    }
    if let Some(port) = crate::assistant::mcp::unavailable_port(&detail) {
        return AppError::new("assistant.mcpPortUnavailable")
            .with_param("port", port)
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(crate::instances::LOADER_BACKUP_FAILED_PREFIX) {
        return loader_backup_failure(reason).with_detail(detail);
    }
    if detail.starts_with(LOADER_ROLLBACK_FAILED_PREFIX) {
        return match detail.rsplit_once(LOADER_ROLLBACK_BACKUP_SEPARATOR) {
            Some((_, path)) => AppError::new("loader.switchRollbackFailedBackup").with_param("path", path),
            None => AppError::new("loader.switchRollbackFailed"),
        }
        .with_detail(detail);
    }
    if let Some(path) = detail.strip_prefix(RESOURCE_DELETE_INCOMPLETE_PREFIX) {
        return AppError::new("resource.deleteIncomplete")
            .with_param("path", path)
            .with_detail(detail);
    }
    for (suffix, code) in [
        (crate::content::RESOURCE_EXISTS_SUFFIX, "resource.alreadyExists"),
        (crate::content::RESOURCE_NOT_ZIP_SUFFIX, "resource.fileInvalid"),
        (crate::content::RESOURCE_TYPE_UNKNOWN_SUFFIX, "resource.typeUnknown"),
    ] {
        if let Some(file) = detail.strip_suffix(suffix) {
            return AppError::new(code).with_param("file", file).with_detail(detail);
        }
    }
    if let Some(path) = detail.strip_prefix(RESOURCE_HISTORY_UNREADABLE_PREFIX) {
        return AppError::new("resource.historyUnreadable")
            .with_param("path", path)
            .with_detail(detail);
    }
    if let Some(file) = RESOURCE_SAME_NAME
        .iter()
        .find_map(|(prefix, suffix)| detail.strip_prefix(prefix)?.strip_suffix(suffix))
    {
        return AppError::new("resource.sameName")
            .with_param("file", file)
            .with_detail(detail);
    }
    for invalid in [
        crate::loaders::OPTIFINE_READ_FAILED,
        crate::loaders::OPTIFINE_SIZE_INVALID,
        crate::loaders::OPTIFINE_NAME_INVALID,
        crate::loaders::OPTIFINE_OPEN_FAILED,
        crate::loaders::OPTIFINE_NOT_JAR,
        crate::loaders::OPTIFINE_INVALID,
        crate::loaders::OPTIFINE_FILENAME_INVALID,
        crate::loaders::OPTIFINE_CHANGED,
    ] {
        if detail.starts_with(invalid) {
            return AppError::new("loader.optifineInvalid").with_detail(detail);
        }
    }
    if detail.starts_with("所选 JAR 不是有效的 OptiFine 安装器") {
        return AppError::new("loader.optifineInvalid").with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(crate::loaders::OPTIFINE_VERSION_MISMATCH_PREFIX) {
        let mut error = AppError::new("loader.optifineVersionMismatch");
        let split = rest
            .split_once(crate::loaders::OPTIFINE_VERSION_MISMATCH_INFIX)
            .or_else(|| rest.split_once("，与当前所选版本 "));
        if let Some((installer, expected)) = split {
            error = error
                .with_param("installer", installer)
                .with_param(
                    "expected",
                    expected
                        .strip_suffix(crate::loaders::OPTIFINE_VERSION_MISMATCH_SUFFIX)
                        .unwrap_or(expected),
                );
        }
        return error.with_detail(detail);
    }
    if let Some(error) = file_download_failure(&detail) {
        return error.with_detail(detail);
    }
    let code = if detail.starts_with("预设 JSON 无效") {
        "config.presetInvalid"
    } else if detail.starts_with(crate::modpacks::PLATFORM_REFUSED) {
        "modpack.platformUnavailable"
    } else if detail.starts_with(crate::assistant::ASSISTANT_PROVIDER_ERROR) {
        return assistant_provider_error(&detail);
    } else if detail.starts_with(RESET_CREDENTIALS_PENDING) {
        "reset.credentialsPending"
    } else if detail.starts_with(RESET_SECRETS_LOCKED) {
        "reset.secretsLocked"
    } else if detail.starts_with(crate::assistant::mcp::MCP_FAILED) {
        "assistant.mcpFailed"
    } else {
        match detail.as_str() {
            crate::assistant::ASSISTANT_API_KEY_REQUIRED => "assistant.apiKeyRequired",
            crate::assistant::ASSISTANT_API_KEY_UNCONFIRMED => "assistant.apiKeyUnconfirmed",
            crate::assistant::ASSISTANT_MODEL_REQUIRED => "assistant.modelRequired",
            crate::assistant::ASSISTANT_INVALID_BASE_URL => "assistant.invalidBaseUrl",
            crate::assistant::ASSISTANT_EMPTY_MESSAGE => "assistant.emptyMessage",
            crate::assistant::mcp::MCP_NOT_RUNNING => "assistant.mcpNotRunning",
            // The launcher's own words, not the service's: no reason to classify.
            "助手提供商配置已变更，请重新发送消息"
            | "助手工具调用上下文已达上限，请重新发送消息" => "assistant.providerError",
            STORAGE_STATE_CHANGED => "storage.stateChanged",
            "instance.exportPreviewChanged" => "instance.exportPreviewChanged",
            crate::modpacks::pack_update::UNMANAGED => "modpack.unmanaged",
            crate::modpacks::pack_update::PLAN_CHANGED => "modpack.planChanged",
            crate::modpacks::pack_update::NOT_NEWER => "modpack.notNewer",
            crate::modpacks::pack_update::VERSION_MISMATCH | crate::modpacks::NOT_RELEASE => "modpack.versionMismatch",
            crate::modpacks::pack_update::DEPENDENCY_DRIFT => "modpack.dependencyDrift",
            crate::modpacks::pack_update::CONFLICT_CHOICE_INVALID => "modpack.conflictChoiceInvalid",
            crate::modpacks::pack_update::STAGE_MISMATCH | crate::modpacks::pack_update::LOCK_INVALID => "modpack.stageMismatch",
            crate::modpacks::pack_update::MANUAL_DOWNLOAD_REQUIRED => "modpack.manualDownloadRequired",
            crate::modpacks::pack_update::PACK_NOT_DOWNLOADABLE => "modpack.packNotDownloadable",
            crate::modpacks::MANIFEST_FILE_MISSING | crate::modpacks::MANIFEST_PROJECT_MISSING => "modpack.manifestMissing",
            crate::modpacks::NOT_MRPACK => "modpack.notMrpack",
            crate::modpacks::pack_update::SHARED_ROOT => "modpack.sharedRoot",
            crate::modpacks::PLATFORM_UNREACHABLE | crate::modpacks::PLATFORM_INTERRUPTED => "modpack.platformUnavailable",
            RESOURCE_RECOVERY_REQUIRED => "resource.recoveryRequired",
            RESOURCE_PLAN_CHANGED => "resource.planChanged",
            RESOURCE_NOT_NEWER => "resource.notNewer",
            crate::resources::MODRINTH_RATE_LIMITED => "discover.modrinthRateLimited",
            RESTORE_PENDING => "instance.restorePending",
            CONVERSION_PENDING => "instance.conversionPending",
            INSTALL_GAME_RUNNING => "install.gameRunning",
            GAME_RECOVERY_PENDING => "game.recoveryPending",
            crate::server_manager::import::IMPORT_INSTALLER => "server.importInstaller",
            "所选参数文件不在导入的内容中" => "server.importArgsFileMismatch",
            crate::server_manager::import::IMPORT_ARGS_FILE => "server.importArgsFile",
            crate::server_manager::import::IMPORT_ARGS_INVALID => "server.importArgsInvalid",
            crate::server_manager::import::IMPORT_NO_JAR => "server.importNoJar",
            crate::server_manager::import::IMPORT_NOT_JAR => "server.importNotJar",
            crate::server_manager::import::IMPORT_OWN_DATA => "server.importOwnData",
            crate::server_manager::import::IMPORT_LINKS => "server.importLinks",
            crate::server_manager::import::IMPORT_TOO_LARGE => "server.importTooLarge",
            crate::server_manager::import::IMPORT_CHANGED => "server.importChanged",
            crate::server_manager::CONSOLE_TIMEOUT => "server.consoleTimeout",
            crate::server_manager::PROCESS_UNVERIFIED => "server.processUnverified",
            crate::server_manager::SETTINGS_NOT_RESTORED => "server.settingsNotRestored",
            "server.properties 过大" => "server.propertiesTooLarge",
            // Codes another step already chose.
            "discover.projectNotFound" => "discover.projectNotFound",
            crate::server_manager::IMPORTED_JAR_MISSING => "server.importedJarMissing",
            crate::server_manager::IMPORTED_ARGS_MISSING => "server.importedArgsMissing",
            crate::server_manager::IMPORTED_RECORD_INVALID => "server.importedRecordInvalid",
            crate::server_manager::import::IMPORT_NEEDS_FOLDER => "server.importNeedsFolder",
            crate::server_manager::import::IMPORT_PROPERTIES_TEXT => "server.importPropertiesText",
            crate::server_manager::import::IMPORT_JAR_NAME => "server.importJarName",
            crate::auth::CLIENT_MISSING => "auth.clientIdRequired",
            crate::auth::CLIENT_REJECTED => "auth.clientRejected",
            crate::auth::APP_NOT_APPROVED => "auth.appNotApproved",
            ACCOUNT_SESSION_CHANGED => "auth.sessionChanged",
            CREDENTIAL_CLEANUP_PENDING => "auth.credentialCleanupPending",
            CREDENTIAL_RECOVERY_FAILED => "auth.credentialRecoveryFailed",
            crate::auth::AUTH_RATE_LIMITED => "auth.rateLimited",
            crate::auth::GAME_NOT_OWNED => "auth.gameNotOwned",
            crate::auth::GRANT_EXPIRED => "auth.grantExpired",
            crate::auth::XBOX_PROFILE_MISSING => "auth.xboxProfileMissing",
            crate::auth::XBOX_REGION_UNSUPPORTED => "auth.xboxRegionUnsupported",
            crate::auth::XBOX_AGE_CHECK => "auth.xboxAgeCheck",
            crate::auth::XBOX_FAMILY_REQUIRED => "auth.xboxFamilyRequired",
            crate::auth::MC_EXCHANGE_FAILED => "auth.minecraftExchangeFailed",
            crate::auth::XBOX_FAILED => "auth.xboxFailed",
            "此离线账号已存在" => "auth.offlineAccountExists",
            "玩家名需为 3–16 位英文字母、数字或下划线" => "auth.offlineNameInvalid",
            "此实例已在运行，请勿重复启动"
            | "此实例的游戏仍在运行。请先正常退出游戏，再备份、克隆、导出或恢复实例。" => {
                "instance.running"
            }
            "实例不存在" | "实例不存在，请刷新实例列表" | "目标实例不存在，请重新选择实例" => {
                "instance.notFound"
            }
            "备份标识无效" | "所选备份不属于此实例" => "backup.notFound",
            "备份清单无效" => "backup.invalid",
            "世界备份需要保存为 .zip"
            | "备份文件不能写入正在备份的世界目录"
            | "个人备份导出路径必须以 .zip 结尾" => "backup.path",
            "资源路径不安全" | "资源路径越界" => "resource.pathUnsafe",
            "无法读取资源目录，请检查访问权限" => "resource.unavailable",
            "依赖图包含仅服务端资源，不能安装到客户端"
            | "依赖文件类型不匹配，未修改任何资源"
            | "依赖图出现不支持的依赖关系类型"
            | "必需前置没有可核验的项目标识"
            | "不兼容依赖没有可核验标识，无法安全继续"
            | "CurseForge 必需前置不支持固定文件版本"
            | "CurseForge 安装计划缺少文件"
            | "CurseForge 安装计划包含错误的文件类型"
            | "缺少根资源计划"
            | "已安装的必需前置不应再次下载" => "resource.dependencyInvalid",
            "两个依赖项目需要同名文件，无法安全安装" => "resource.dependencyConflict",
            crate::content::DATAPACK_INVALID => "datapack.invalid",
            crate::content::DATAPACK_EXISTS => "datapack.exists",
            crate::content::DATAPACK_NOT_FOUND => "datapack.notFound",
            crate::content::DATAPACK_MANIFEST_CONFLICT => "datapack.manifestConflict",
            "请先在设置中保存你自己申请的 CurseForge API Key；不会使用其它启动器的 Key。" => {
                "auth.serviceKeyMissing"
            }
            "任务不存在" => "download.notFound",
            "任务已取消，已校验文件保留供下次复用" => "download.cancelled",
            "此游戏版本没有可安装的加载器版本" => "resource.loaderUnavailable",
            crate::loaders::OPTIFINE_ONLINE_UNAVAILABLE => "loader.optifineOnlineUnavailable",
            crate::loaders::LOADER_BUILD_UNSUPPORTED => "loader.buildUnsupported",
            crate::instances::BASE_VERSION_UNKNOWN => "instance.baseVersionUnknown",
            "请回到对应资源、整合包或备份页面重新执行；已校验文件会复用" => {
                "download.retryUnsupported"
            }
            "该任务仍在执行或排队" => "download.active",
            crate::downloads::BUSY => "download.busy",
            crate::downloads::ALREADY_RETRIED => "download.alreadyRetried",
            "只能结束由本启动器启动、且仍在运行的游戏进程" => "game.notRunning",
            "正在处理此游戏的结束请求" => "game.stopBusy",
            "无法确认或结束游戏进程" => "game.stopFailed",
            "无法获取 Minecraft 角色，请刷新登录后重试" | "无法获取第三方角色皮肤" => {
                "auth.profileUnavailable"
            }
            "请输入第三方认证服务的用户名和密码" => "auth.credentialsRequired",
            "此上传入口只适用于 Microsoft 正版账号；第三方皮肤请到对应认证服务管理"
            | "此操作只适用于 Microsoft 正版账号" => "auth.microsoftRequired",
            "皮肤文件须为不超过 1 MB 的 PNG"
            | "请选择本地绝对路径的 PNG 皮肤文件"
            | "请选择有效且不超过 1 MB 的 PNG 皮肤"
            | "正版皮肤上传要求 64×64 或 64×32 PNG（高清贴图仅供本地预览）"
            | "64×32 旧版皮肤仅支持 classic 模型" => "skin.fileInvalid",
            "皮肤模型必须是 classic 或 slim" => "skin.modelInvalid",
            "设备代码或临时授权已过期，请重新开始登录" | "设备代码已过期或无效，请重新开始登录" => {
                "auth.deviceExpired"
            }
            "登录会话已取消或不存在，请重新开始登录"
            | "角色选择已取消或过期，请重新登录"
            | "角色选择已过期，请重新登录" => "auth.sessionExpired",
            "第三方认证失败，用户名、密码或会话可能无效，请重新登录" => {
                "auth.credentialsRejected"
            }
            "认证服务必须使用不含用户名、密码或片段的 HTTPS 网址"
            | "请填写第三方认证 API 根地址，不要包含查询参数" => {
                "auth.serverInvalid"
            }
            "请先阅读 Minecraft EULA 并在界面勾选同意，才能启动服务端" => {
                "server.eulaRequired"
            }
            "服务器不存在" | "服务端不存在" => "server.notFound",
            "请输入主机名或 IP，可附端口，例如 example.org:25565"
            | "IPv6 地址需使用方括号"
            | "端口格式错误"
            | "端口无效"
            | "地址无效"
            | "主机名或端口无效" => "server.addressInvalid",
            "另一个由启动器管理的服务端已使用此端口，请先更换端口" => {
                "server.portInUse"
            }
            "已有服务端管理操作正在进行"
            | "已有服务端操作正在进行"
            | "已有下载或启动准备任务运行" => "server.busy",
            "游戏目录必须是绝对路径" => "config.gameDirectory",
            "不支持所选内存分配模式" => "config.memoryMode",
            "最小内存需要在 256–65536 MB 之间" => "config.minMemoryRange",
            "最小内存不能大于最大内存" => "config.minMemoryAboveMax",
            "请使用最小和最大内存设置，不要在自定义 JVM 参数里使用 -Xms 或 -Xmx" => {
                "config.heapArguments"
            }
            "已有安装或启动准备任务运行，请等待完成后修改配置" => {
                "config.busy"
            }
            RESET_GAME_RUNNING => "reset.gameRunning",
            RESET_SERVER_RUNNING => "reset.serverRunning",
            RESET_DOWNLOADS_ACTIVE => "reset.downloadsActive",
            "背景图片需要本地绝对路径"
            | "请选择不超过 12 MB 的背景图片"
            | "PNG 图片不完整"
            | "背景图片尺寸过大"
            | "背景只支持 PNG、JPEG 或 WebP 图片" => "config.backgroundInvalid",
            "请选择绝对路径的 JSON 配置文件"
            | "请选择本地配置文件"
            | "配置文件过大"
            | "请选择本启动器导出的配置预设" => "config.presetInvalid",
            "默认角色仅支持 steve 或 alex"
            | "路径包含非法字符"
            | "最大内存需要在 512–65536 MB 之间"
            | "下载并发需要在 1–16 之间"
            | "不支持的主题"
            | "Microsoft Client ID 应为应用注册获得的 UUID"
            | "限速或窗口尺寸超出范围"
            | "下载源无效"
            | "强调色需要为 #RRGGBB"
            | "特效级别仅支持精简或完全"
            | "强调色来源无效"
            | "暂不支持所选界面语言"
            | "助手服务提供商无效"
            | "助手权限级别无效"
            | "MCP 端口需要在 1024–65535 之间"
            | "模型名称无效"
            | "API Key 格式无效" => "config.invalid",
            // Settings have their own wording above; any other refusal while one runs says to wait.
            busy if busy.starts_with(OPERATION_BUSY_PREFIX) => "operation.busy",
            _ => "internal.unexpected",
        }
    };
    AppError::new(code).with_detail(detail)
}

/// A file the launcher could not download, from the messages of its download
/// paths (modpack files, resources, game files and Java), with the server's
/// HTTP status or the file's name when the message has them.
fn file_download_failure(detail: &str) -> Option<AppError> {
    let rest = ["整合包文件下载失败", "Modrinth 资源下载失败", "CurseForge 资源下载失败", "资源下载失败", "下载失败"]
        .iter()
        .find_map(|prefix| detail.strip_prefix(prefix))?;
    if rest.is_empty() || rest == "，请检查网络和磁盘空间后重试" {
        return Some(AppError::new("download.fileFailed"));
    }
    if let Some(status) = rest
        .strip_prefix("（HTTP ")
        .and_then(|status| status.strip_suffix('）'))
        .and_then(|status| status.parse::<u16>().ok())
    {
        return Some(AppError::new("download.fileFailedStatus").with_param("status", status));
    }
    // `（<file>）：<one reason per source>`
    let (file, _) = rest.strip_prefix('（')?.split_once("）：")?;
    (!file.is_empty()).then(|| AppError::new("download.fileFailedNamed").with_param("file", file))
}

/// The remote source of a Discover search, project or version page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscoverSource {
    Modrinth,
    CurseForge,
}

/// A Discover failure as a code the page can explain. Launcher-wide codes
/// (proxy, the missing CurseForge key) stay as they are; a refused request,
/// the paging limits and every source failure get a Discover code, so a search
/// never ends in the generic error.
pub(crate) fn discover_error(source: DiscoverSource, error: AppError) -> AppError {
    if error.code != "internal.unexpected" {
        return error;
    }
    let detail = error.detail.unwrap_or_default();
    let code = if detail.starts_with(crate::resources::DISCOVER_REQUEST_INVALID) {
        "discover.requestInvalid"
    } else {
        match detail.as_str() {
            crate::resources::SEARCH_PAGE_LIMIT => "discover.pageLimit",
            crate::resources::VERSION_PAGE_LIMIT => "discover.versionPageLimit",
            crate::resources::MODRINTH_NOT_FOUND | crate::curseforge::NOT_FOUND => {
                "discover.projectNotFound"
            }
            crate::resources::MODRINTH_UNREACHABLE | crate::resources::MODRINTH_READ_FAILED => {
                "discover.modrinthUnreachable"
            }
            crate::curseforge::CF_UNREACHABLE | crate::curseforge::CF_READ_FAILED => {
                "discover.curseforgeUnreachable"
            }
            crate::curseforge::CF_RATE_LIMITED => "discover.curseforgeRateLimited",
            crate::curseforge::CF_REFUSED => "discover.curseforgeRefused",
            _ => match source {
                DiscoverSource::Modrinth => "discover.modrinthFailed",
                DiscoverSource::CurseForge => "discover.curseforgeFailed",
            },
        }
    };
    AppError::new(code).with_detail(detail)
}

pub(crate) fn discover_failure(source: DiscoverSource, detail: impl Into<String>) -> AppError {
    discover_error(source, expected(detail))
}

/// The reason a pre-switch backup was refused, so the user can decide whether
/// to switch without one. The free-space refusal carries both sizes in MB.
fn loader_backup_failure(reason: &str) -> AppError {
    use crate::instances::{
        backup_space_shortfall, BACKUP_CHANGED, LINKS_REFUSED, TREE_SPECIAL_FILE, TREE_TOO_DEEP,
        TREE_TOO_LARGE, TREE_TOO_MANY_ENTRIES, TREE_TOO_MANY_FILES,
    };
    if let Some((needed, available)) = backup_space_shortfall(reason) {
        return AppError::new("loader.switchBackupNoSpace")
            .with_param("needed", needed)
            .with_param("available", available);
    }
    AppError::new(match reason {
        LINKS_REFUSED | TREE_SPECIAL_FILE => "loader.switchBackupLinks",
        TREE_TOO_DEEP | TREE_TOO_MANY_ENTRIES | TREE_TOO_MANY_FILES => "loader.switchBackupTooManyFiles",
        TREE_TOO_LARGE => "loader.switchBackupTooLarge",
        BACKUP_CHANGED => "loader.switchBackupChanged",
        _ => "loader.switchBackupFailed",
    })
}

/// No installed Java fits, or the one that was chosen does not. Which Java is
/// needed and where the path is set decide what the player can do about it.
fn java_mismatch(detail: &str) -> Option<AppError> {
    let instance = detail.contains(JAVA_INSTANCE_PIN);
    if detail.contains(JAVA_MANAGED_DAMAGED) {
        return Some(AppError::new("java.managedDamaged"));
    }
    if detail.contains(JAVA_PATH_INVALID) {
        return Some(AppError::new(if instance { "java.instancePathInvalid" } else { "java.pathInvalid" }));
    }
    let (_, rest) = detail.split_once(JAVA_NEEDED)?;
    let needed = |range: &str| range.replace(JAVA_OR_NEWER, "+");
    if let Some((range, _)) = rest.split_once(JAVA_FOUND) {
        return Some(AppError::new("java.missing").with_param("java", needed(range)));
    }
    let (range, rest) = rest.split_once(JAVA_SELECTED)?;
    let selected: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some(AppError::new(if instance { "java.instanceWrongVersion" } else { "java.wrongVersion" })
        .with_param("java", needed(range))
        .with_param("selected", selected))
}

#[cfg(test)]
mod tests {
    use super::*;

    // A refused or broken download ended in "an unexpected error, see the
    // diagnostics" (the toast) and in "the task failed" (the queue outside
    // Chinese): it now says a file was not downloaded, with the server's HTTP
    // status or the file's name when the message has them.
    #[test]
    fn a_file_that_was_not_downloaded_says_so() {
        let cases: [(&str, &str, Option<(&str, serde_json::Value)>); 9] = [
            ("整合包文件下载失败", "download.fileFailed", None),
            ("整合包文件下载失败（HTTP 503）", "download.fileFailedStatus", Some(("status", 503.into()))),
            ("Modrinth 资源下载失败（HTTP 404）", "download.fileFailedStatus", Some(("status", 404.into()))),
            ("CurseForge 资源下载失败（HTTP 429）", "download.fileFailedStatus", Some(("status", 429.into()))),
            ("Modrinth 资源下载失败，请检查网络和磁盘空间后重试", "download.fileFailed", None),
            ("资源下载失败（HTTP 502）", "download.fileFailedStatus", Some(("status", 502.into()))),
            ("下载失败（HTTP 500）", "download.fileFailedStatus", Some(("status", 500.into()))),
            (
                "资源下载失败（java.exe）：a：下载服务返回错误：404；b：SHA-1 或文件大小校验失败",
                "download.fileFailedNamed",
                Some(("file", "java.exe".into())),
            ),
            (
                "资源下载失败（client.jar）：https://piston-data.mojang.com/x：error sending request",
                "download.fileFailedNamed",
                Some(("file", "client.jar".into())),
            ),
        ];
        for (detail, code, param) in cases {
            let error = expected(detail);
            assert_eq!(error.code, code, "{detail}");
            assert_eq!(error.detail.as_deref(), Some(detail), "the diagnostic detail is kept");
            if let Some((name, value)) = param {
                assert_eq!(error.params[name], value, "{detail}");
            }
        }
        // Other messages that only mention a download keep their own codes.
        assert_eq!(expected("任务已取消，已校验文件保留供下次复用").code, "download.cancelled");
        assert_eq!(expected("资源下载失败（").code, "internal.unexpected");
    }

    #[test]
    fn a_loader_version_the_publisher_no_longer_has_says_so() {
        let detail = format!("{LOADER_VERSION_UNAVAILABLE_PREFIX}NeoForge\t21.1.9\t1.21.1\t下载服务返回错误：HTTP status client error (404 Not Found)");
        let error = expected(detail);
        assert_eq!(error.code, "loader.versionUnavailable");
        assert_eq!(error.params["loader"], "NeoForge");
        assert_eq!(error.params["version"], "21.1.9");
        assert_eq!(error.params["game"], "1.21.1");
        assert_eq!(error.detail.as_deref(), Some("下载服务返回错误：HTTP status client error (404 Not Found)"));
    }

    #[test]
    fn quick_play_failure_has_a_localizable_launch_error() {
        let error = expected(super::QUICK_PLAY_UNAVAILABLE);
        assert_eq!(error.code, "launch.quickPlayUnavailable");
    }

    #[test]
    fn a_backup_of_changing_files_says_so_instead_of_an_unexpected_error() {
        assert_eq!(expected(crate::instances::BACKUP_CHANGED).code, "backup.filesChanged");
    }

    #[test]
    fn fb_adopt_2_new_instance_and_folder_errors_have_stable_codes_and_params() {
        use super::*;
        let dependants = expected(format!(
            "{INSTANCE_DELETE_DEPENDANTS_PREFIX}1.21.1-Fabric\n1.21.1-Forge"
        ));
        assert_eq!(dependants.code, "instance.deleteDependants");
        assert_eq!(dependants.params["instances"], "1.21.1-Fabric、1.21.1-Forge");
        assert_eq!(expected(INSTANCE_OFFICIAL_NAME).code, "instance.officialVersionName");
        assert_eq!(
            expected(INSTANCE_LOADER_SWITCH_SHARED).code,
            "instance.loaderSwitchShared"
        );
        assert_eq!(
            expected(INSTANCE_LOADER_SWITCH_INSTALLER_FOLDER).code,
            "instance.loaderSwitchInstallerFolder"
        );
        let blocked = expected(format!("{INSTANCE_LAUNCH_BLOCKED_PREFIX}baseMissing"));
        assert_eq!(blocked.code, "instance.launchBlocked");
        assert_eq!(blocked.params["reason"], "baseMissing");
        let recycle = expected(format!("{INSTANCE_RECYCLE_FAILED_PREFIX}aborted"));
        assert_eq!(recycle.code, "instance.recycleFailed");
        assert_eq!(recycle.params["reason"], "aborted");
        assert!(!recycle.params.contains_key("code"));
        let shell = expected(format!("{INSTANCE_RECYCLE_FAILED_PREFIX}shellError:0x7C"));
        assert_eq!(shell.params["reason"], "shellError");
        assert_eq!(shell.params["code"], "0x7C");
        let unavailable = expected(format!(
            "{INSTANCE_RECYCLE_UNAVAILABLE_PREFIX}networkShare"
        ));
        assert_eq!(unavailable.code, "instance.recycleUnavailable");
        assert_eq!(unavailable.params["reason"], "networkShare");
        assert_eq!(expected(GAME_FOLDER_NESTED).code, "gameFolder.nested");
        assert_eq!(
            expected(GAME_FOLDER_DATA_DIRECTORY).code,
            "gameFolder.dataDirectory"
        );
    }

    #[test]
    fn refusals_that_keep_files_have_stable_codes_and_paths() {
        assert_eq!(expected(CONVERSION_PENDING).code, "instance.conversionPending");
        assert_eq!(expected(crate::modpacks::UNSUPPORTED_MMC_FORMAT).code, "modpack.unsupportedMmcFormat");
        let rollback = format!("{LOADER_ROLLBACK_FAILED_PREFIX}reason（cause）");
        assert_eq!(expected(rollback.as_str()).code, "loader.switchRollbackFailed");
        let kept = expected(format!("{rollback}{LOADER_ROLLBACK_BACKUP_SEPARATOR}D:/backups/a.zip"));
        assert_eq!(kept.code, "loader.switchRollbackFailedBackup");
        assert_eq!(kept.params["path"], "D:/backups/a.zip");
        let deleted = expected(format!("{RESOURCE_DELETE_INCOMPLETE_PREFIX}D:/mods/.launcher-delete-1"));
        assert_eq!(deleted.code, "resource.deleteIncomplete");
        assert_eq!(deleted.params["path"], "D:/mods/.launcher-delete-1");
        for (prefix, suffix) in RESOURCE_SAME_NAME {
            let same = expected(format!("{prefix}a b.jar{suffix}"));
            assert_eq!(same.code, "resource.sameName");
            assert_eq!(same.params["file"], "a b.jar");
        }
    }

    #[test]
    fn c2_install_while_a_game_runs_has_a_stable_code() {
        assert_eq!(expected(INSTALL_GAME_RUNNING).code, "install.gameRunning");
        assert_eq!(expected(GAME_RECOVERY_PENDING).code, "game.recoveryPending");
    }

    #[test]
    fn resource_cancellation_has_a_stable_code() {
        assert_eq!(
            expected("任务已取消，已校验文件保留供下次复用").code,
            "download.cancelled"
        );
    }

    #[test]
    fn clearing_downloads_while_busy_has_a_stable_code() {
        assert_eq!(expected(crate::downloads::BUSY).code, "download.busy");
    }

    #[test]
    fn reset_refusals_do_not_reuse_the_launcher_update_texts() {
        for (detail, code) in [
            (RESET_GAME_RUNNING, "reset.gameRunning"),
            (RESET_SERVER_RUNNING, "reset.serverRunning"),
            (RESET_DOWNLOADS_ACTIVE, "reset.downloadsActive"),
        ] {
            assert_eq!(expected(detail).code, code, "{detail}");
        }
        let pending = format!("{RESET_CREDENTIALS_PENDING}：无法删除账号凭据");
        let error = expected(pending.clone());
        assert_eq!(error.code, "reset.credentialsPending");
        assert_eq!(error.detail.as_deref(), Some(pending.as_str()));
        let locked = format!("{RESET_SECRETS_LOCKED}：部分加密凭据文件无法删除");
        let error = expected(locked.clone());
        assert_eq!(error.code, "reset.secretsLocked");
        assert_eq!(error.detail.as_deref(), Some(locked.as_str()));
    }

    #[test]
    fn datapack_errors_map_to_stable_codes() {
        assert_eq!(expected(crate::content::DATAPACK_INVALID).code, "datapack.invalid");
        assert_eq!(expected(crate::content::DATAPACK_EXISTS).code, "datapack.exists");
        assert_eq!(expected(crate::content::DATAPACK_NOT_FOUND).code, "datapack.notFound");
        assert_eq!(expected(crate::content::DATAPACK_MANIFEST_CONFLICT).code, "datapack.manifestConflict");
    }

    #[test]
    fn microsoft_auth_constants_map_to_stable_error_codes() {
        use crate::auth::{
            APP_NOT_APPROVED, AUTH_RATE_LIMITED, CLIENT_MISSING, CLIENT_REJECTED, MC_EXCHANGE_FAILED,
            XBOX_FAILED,
        };
        for (detail, code) in [
            (CLIENT_MISSING, "auth.clientIdRequired"),
            (CLIENT_REJECTED, "auth.clientRejected"),
            (APP_NOT_APPROVED, "auth.appNotApproved"),
            (AUTH_RATE_LIMITED, "auth.rateLimited"),
            (MC_EXCHANGE_FAILED, "auth.minecraftExchangeFailed"),
            (XBOX_FAILED, "auth.xboxFailed"),
        ] {
            assert_eq!(expected(detail).code, code);
        }
    }

    #[test]
    fn app_error_serializes_stable_code_params_and_detail() {
        let error = AppError::new("instance.running").with_param("id", "fixture");
        assert_eq!(error.code, "instance.running");
        let value = serde_json::to_value(&error).unwrap();
        assert_eq!(value["params"]["id"], "fixture");

        let internal = AppError::internal("旧内部错误");
        assert_eq!(internal.code, "internal.unexpected");
        assert_eq!(internal.detail.as_deref(), Some("旧内部错误"));
        assert_eq!(
            serde_json::to_value(internal).unwrap()["detail"],
            "旧内部错误"
        );

        let detailed = AppError::new("auth.required").with_detail("需要登录");
        assert_eq!(detailed.detail.as_deref(), Some("需要登录"));
    }

    #[test]
    fn expected_errors_have_stable_codes_and_legacy_detail() {
        let running = expected("此实例已在运行，请勿重复启动".to_string());
        assert_eq!(running.code, "instance.running");
        assert_eq!(
            running.detail.as_deref(),
            Some("此实例已在运行，请勿重复启动")
        );
        let missing = expected("实例不存在".to_string());
        assert_eq!(missing.code, "instance.notFound");
        let unknown = expected("磁盘读取失败".to_string());
        assert_eq!(unknown.code, "internal.unexpected");
        assert_eq!(expected("任务不存在".to_string()).code, "download.notFound");
        assert_eq!(
            expected("请回到对应资源、整合包或备份页面重新执行；已校验文件会复用".to_string()).code,
            "download.retryUnsupported"
        );
        assert_eq!(
            expected("该任务仍在执行或排队".to_string()).code,
            "download.active"
        );
        assert_eq!(
            expected("无法获取 Minecraft 角色，请刷新登录后重试".to_string()).code,
            "auth.profileUnavailable"
        );
        assert_eq!(
            expected("请输入第三方认证服务的用户名和密码".to_string()).code,
            "auth.credentialsRequired"
        );
        assert_eq!(
            expected("此操作只适用于 Microsoft 正版账号".to_string()).code,
            "auth.microsoftRequired"
        );
        assert_eq!(
            expected("皮肤文件须为不超过 1 MB 的 PNG".to_string()).code,
            "skin.fileInvalid"
        );
        assert_eq!(
            expected("请先阅读 Minecraft EULA 并在界面勾选同意，才能启动服务端".to_string()).code,
            "server.eulaRequired"
        );
        assert_eq!(expected("服务器不存在".to_string()).code, "server.notFound");
        assert_eq!(
            expected("请输入主机名或 IP，可附端口，例如 example.org:25565".to_string()).code,
            "server.addressInvalid"
        );
        assert_eq!(
            expected("另一个由启动器管理的服务端已使用此端口，请先更换端口".to_string()).code,
            "server.portInUse"
        );
        assert_eq!(
            expected("已有服务端操作正在进行".to_string()).code,
            "server.busy"
        );
        assert_eq!(
            expected("游戏目录必须是绝对路径".to_string()).code,
            "config.gameDirectory"
        );
        assert_eq!(
            expected("已有安装或启动准备任务运行，请等待完成后修改配置".to_string()).code,
            "config.busy"
        );
        // Every other refusal while an install or launch preparation runs says to wait,
        // not "something went wrong": switching folders, removing an instance and the rest.
        for busy in [
            "已有安装或启动准备任务运行",
            "已有安装或启动准备任务运行，请等待完成",
            "已有安装或启动准备任务运行，请等待完成后切换游戏目录",
            "已有安装或启动准备任务运行，请等待完成后清理游戏文件夹设置",
            "已有安装或启动准备任务运行，请等待完成后移除实例",
            "已有安装或启动准备任务运行，请等待完成后删除实例",
            "已有安装或启动准备任务运行，请等待完成后修改实例隔离",
        ] {
            let error = expected(busy);
            assert_eq!(error.code, "operation.busy", "{busy}");
            assert_eq!(error.detail.as_deref(), Some(busy), "the log keeps the text");
        }
        assert_eq!(
            expected("请选择不超过 12 MB 的背景图片".to_string()).code,
            "config.backgroundInvalid"
        );
        assert_eq!(
            expected("预设 JSON 无效：fixture".to_string()).code,
            "config.presetInvalid"
        );
        assert_eq!(expected("下载源无效".to_string()).code, "config.invalid");
    }

    #[test]
    fn u27_a_curseforge_file_to_download_by_hand_has_its_own_code_and_file_id() {
        let detail = format!("{}8675309\n「Fixture」文件 8675309 禁止第三方分发或未提供可用下载地址。", crate::curseforge::MANUAL_DOWNLOAD);
        let error = expected(detail.clone());
        assert_eq!(error.code, "resource.manualDownload");
        assert_eq!(error.params["fileId"], "8675309");
        assert_eq!(error.detail.as_deref(), Some(detail.as_str()));
    }

    #[test]
    fn curseforge_dependency_errors_have_stable_codes_and_params() {
        let incompatible = format!("{RESOURCE_DEPENDENCY_INCOMPATIBLE_PREFIX}Incompatible Mod (incompatible.jar)");
        let error = expected(incompatible.clone());
        assert_eq!(error.code, "resource.dependencyIncompatible");
        assert_eq!(error.params["project"], "Incompatible Mod (incompatible.jar)");
        assert_eq!(error.detail.as_deref(), Some(incompatible.as_str()));

        let limit = format!("{RESOURCE_DEPENDENCY_LIMIT_PREFIX}超过 16 层");
        let error = expected(limit.clone());
        assert_eq!(error.code, "resource.dependencyLimit");
        assert_eq!(error.params["reason"], "超过 16 层");
        assert_eq!(error.detail.as_deref(), Some(limit.as_str()));

        let cycle = format!("{RESOURCE_DEPENDENCY_CYCLE_PREFIX}Dependency");
        let error = expected(cycle.clone());
        assert_eq!(error.code, "resource.dependencyCycle");
        assert_eq!(error.params["project"], "Dependency");
        assert_eq!(error.detail.as_deref(), Some(cycle.as_str()));

        let unavailable = format!(
            "{RESOURCE_DEPENDENCY_UNAVAILABLE_PREFIX}Fabric API\tCurseForge 必需前置「Fabric API」没有适用于当前游戏版本和加载器的文件"
        );
        let error = expected(unavailable.clone());
        assert_eq!(error.code, "resource.dependencyUnavailable");
        assert_eq!(error.params["name"], "Fabric API");
        assert_eq!(error.detail.as_deref(), Some(unavailable.as_str()));

        let conflict = format!("{RESOURCE_DEPENDENCY_CONFLICT_PREFIX}项目 789 被要求使用两个不同版本，未修改任何资源");
        let error = expected(conflict.clone());
        assert_eq!(error.code, "resource.dependencyConflict");
        assert_eq!(error.detail.as_deref(), Some(conflict.as_str()));

        for detail in [
            "依赖图包含仅服务端资源，不能安装到客户端",
            "依赖文件类型不匹配，未修改任何资源",
            "依赖图出现不支持的依赖关系类型",
            "必需前置没有可核验的项目标识",
            "不兼容依赖没有可核验标识，无法安全继续",
            "CurseForge 必需前置不支持固定文件版本",
            "CurseForge 安装计划缺少文件",
            "CurseForge 安装计划包含错误的文件类型",
        ] {
            assert_eq!(expected(detail).code, "resource.dependencyInvalid", "{detail}");
        }

        let install_first = format!(
            "{}「Entity Model Features」属于其他资源分类\t{}",
            crate::curseforge::DEPENDENCY_INSTALL_FIRST,
            serde_json::json!({
                "name": "Entity Model Features",
                "folder": "mods",
            })
        );
        let error = expected(install_first.clone());
        assert_eq!(error.code, "resource.dependencyInstallFirst");
        assert_eq!(error.params["name"], "Entity Model Features");
        assert_eq!(error.params["folder"], "mods");
        assert_eq!(error.detail.as_deref(), Some(install_first.as_str()));

        let manual = format!(
            "{}「Dependency」文件 dependency.jar（9001）禁止第三方分发\t{}",
            crate::curseforge::DEPENDENCY_MANUAL_DOWNLOAD,
            serde_json::json!({
                "name": "Dependency",
                "file": "dependency.jar",
                "url": "https://www.curseforge.com/projects/789",
                "folder": "resourcepacks",
            })
        );
        let error = expected(manual.clone());
        assert_eq!(error.code, "resource.dependencyManualDownload");
        assert_eq!(error.params["name"], "Dependency");
        assert_eq!(error.params["file"], "dependency.jar");
        assert_eq!(
            error.params["url"],
            "https://www.curseforge.com/projects/789"
        );
        assert_eq!(error.params["folder"], "resourcepacks");
        assert_eq!(error.detail.as_deref(), Some(manual.as_str()));
    }

    #[test]
    fn c12_manual_download_and_non_release_errors_have_their_own_codes() {
        let list = "「Pack」 → mods/a.jar（https://www.curseforge.com/minecraft/modpacks/pack）";
        let detail = format!("{}{list}", crate::modpacks::MANUAL_DOWNLOAD);
        let error = expected(detail.clone());
        assert_eq!(error.code, "modpack.manualDownload");
        assert_eq!(error.params["files"], list);
        assert_eq!(error.detail.as_deref(), Some(detail.as_str()));
        assert_eq!(expected(crate::modpacks::NOT_RELEASE).code, "modpack.versionMismatch");
        assert_eq!(
            expected(crate::modpacks::pack_update::MANUAL_DOWNLOAD_REQUIRED).code,
            "modpack.manualDownloadRequired"
        );
        assert_eq!(expected(crate::modpacks::pack_update::PACK_NOT_DOWNLOADABLE).code, "modpack.packNotDownloadable");
        for missing in [crate::modpacks::MANIFEST_FILE_MISSING, crate::modpacks::MANIFEST_PROJECT_MISSING] {
            assert_eq!(expected(missing).code, "modpack.manifestMissing");
        }
    }

    #[test]
    fn v2_server_import_refusals_have_their_own_codes() {
        use crate::server_manager::import::*;
        for (detail, code) in [
            (IMPORT_INSTALLER, "server.importInstaller"),
            (IMPORT_ARGS_FILE, "server.importArgsFile"),
            (IMPORT_NO_JAR, "server.importNoJar"),
            (IMPORT_NOT_JAR, "server.importNotJar"),
            (IMPORT_OWN_DATA, "server.importOwnData"),
            (IMPORT_LINKS, "server.importLinks"),
            (IMPORT_TOO_LARGE, "server.importTooLarge"),
            (IMPORT_CHANGED, "server.importChanged"),
            (crate::server_manager::IMPORTED_JAR_MISSING, "server.importedJarMissing"),
            (crate::server_manager::IMPORTED_RECORD_INVALID, "server.importedRecordInvalid"),
            (IMPORT_NEEDS_FOLDER, "server.importNeedsFolder"),
            (IMPORT_PROPERTIES_TEXT, "server.importPropertiesText"),
            (IMPORT_JAR_NAME, "server.importJarName"),
        ] {
            assert_eq!(expected(detail).code, code);
        }
        let detail = format!("{IMPORT_PROPERTIES}view-distance");
        let error = expected(detail.clone());
        assert_eq!(error.code, "server.importProperties");
        assert_eq!(error.params["key"], "view-distance", "the page names the key");
        assert_eq!(error.detail.as_deref(), Some(detail.as_str()));
    }

    #[test]
    fn assistant_provider_errors_expose_kind_status_and_message() {
        let error = expected("AI 服务请求失败: HTTP 400 — Model Not Exist (request_id: 123)");
        assert_eq!(error.code, "assistant.providerError");
        assert_eq!(error.params["kind"], "model");
        assert_eq!(error.params["status"], 400);
        assert_eq!(error.detail.as_deref(), Some("Model Not Exist (request_id: 123)"));

        let error = expected("AI 服务请求失败: HTTP 401 — ");
        assert_eq!(error.params["kind"], "unauthorized");
        assert_eq!(error.params["status"], 401);
        assert_eq!(error.detail.as_deref(), Some(""));

        let error = expected("助手提供商配置已变更，请重新发送消息");
        assert_eq!(error.code, "assistant.providerError");
        assert!(!error.params.contains_key("kind"));

        for (message, kind) in [("request timed out", "timeout"), ("connection refused", "network")] {
            let error = expected(format!("AI 服务请求失败: {message}"));
            assert_eq!(error.params["kind"], kind);
            assert!(!error.params.contains_key("status"));
            assert_eq!(error.detail.as_deref(), Some(message));
        }
    }

    #[test]
    fn mcp_server_failures_have_their_own_codes() {
        use crate::assistant::mcp::{bind_failed, MCP_FAILED, MCP_NOT_RUNNING};
        for error in [
            std::io::Error::from(std::io::ErrorKind::AddrInUse),
            std::io::Error::from(std::io::ErrorKind::PermissionDenied),
        ] {
            let detail = bind_failed(25590, &error);
            let mapped = expected(detail.clone());
            assert_eq!(mapped.code, "assistant.mcpPortUnavailable", "{detail}");
            assert_eq!(mapped.params["port"], 25590);
            assert_eq!(mapped.detail.as_deref(), Some(detail.as_str()));
        }
        assert_eq!(expected(MCP_NOT_RUNNING).code, "assistant.mcpNotRunning");
        assert_eq!(expected(format!("{MCP_FAILED}服务锁异常")).code, "assistant.mcpFailed");
        // A managed server's own port conflict keeps its multiplayer code.
        assert_eq!(
            expected("另一个由启动器管理的服务端已使用此端口，请先更换端口").code,
            "server.portInUse"
        );
    }

    #[test]
    fn u7_optifine_loader_switch_and_args_file_errors_have_stable_codes() {
        use crate::loaders::{
            optifine_version_mismatch, OPTIFINE_CHANGED, OPTIFINE_FILENAME_INVALID,
            OPTIFINE_INVALID, OPTIFINE_NAME_INVALID, OPTIFINE_NOT_JAR, OPTIFINE_ONLINE_UNAVAILABLE,
            OPTIFINE_OPEN_FAILED, OPTIFINE_READ_FAILED, OPTIFINE_SIZE_INVALID,
        };
        for detail in [
            OPTIFINE_READ_FAILED,
            OPTIFINE_SIZE_INVALID,
            OPTIFINE_NAME_INVALID,
            OPTIFINE_OPEN_FAILED,
            OPTIFINE_NOT_JAR,
            OPTIFINE_INVALID,
            OPTIFINE_FILENAME_INVALID,
            OPTIFINE_CHANGED,
        ] {
            let error = expected(detail);
            assert_eq!(error.code, "loader.optifineInvalid", "{detail}");
            assert_eq!(error.detail.as_deref(), Some(detail), "{detail}");
        }
        assert_eq!(
            expected("所选 JAR 不是有效的 OptiFine 安装器").code,
            "loader.optifineInvalid"
        );
        let mismatch = optifine_version_mismatch("1.21.4", "1.20.4");
        let error = expected(mismatch.clone());
        assert_eq!(error.code, "loader.optifineVersionMismatch");
        assert_eq!(error.params["installer"], "1.21.4");
        assert_eq!(error.params["expected"], "1.20.4");
        assert_eq!(error.detail.as_deref(), Some(mismatch.as_str()));
        let legacy = expected(
            "所选 OptiFine 安装器适用于 Minecraft 1.21.4，与当前所选版本 1.20.4 不匹配",
        );
        assert_eq!(legacy.code, "loader.optifineVersionMismatch");
        assert_eq!(legacy.params["installer"], "1.21.4");
        assert_eq!(legacy.params["expected"], "1.20.4");
        let online = expected(OPTIFINE_ONLINE_UNAVAILABLE);
        assert_eq!(online.code, "loader.optifineOnlineUnavailable");
        assert_eq!(expected(crate::loaders::LOADER_BUILD_UNSUPPORTED).code, "loader.buildUnsupported");
        assert_eq!(online.detail.as_deref(), Some(OPTIFINE_ONLINE_UNAVAILABLE));
        assert_eq!(
            expected(crate::instances::BASE_VERSION_UNKNOWN).code,
            "instance.baseVersionUnknown"
        );
        assert_eq!(
            expected("所选参数文件不在导入的内容中").code,
            "server.importArgsFileMismatch"
        );
    }

    #[test]
    fn u7_refused_pre_switch_backups_name_their_reason() {
        use crate::instances::{
            loader_backup_error, BACKUP_CHANGED, LINKS_REFUSED, TREE_SPECIAL_FILE, TREE_TOO_DEEP,
            TREE_TOO_LARGE, TREE_TOO_MANY_ENTRIES, TREE_TOO_MANY_FILES,
        };
        for (reason, code) in [
            (LINKS_REFUSED, "loader.switchBackupLinks"),
            (TREE_SPECIAL_FILE, "loader.switchBackupLinks"),
            (TREE_TOO_DEEP, "loader.switchBackupTooManyFiles"),
            (TREE_TOO_MANY_ENTRIES, "loader.switchBackupTooManyFiles"),
            (TREE_TOO_MANY_FILES, "loader.switchBackupTooManyFiles"),
            (TREE_TOO_LARGE, "loader.switchBackupTooLarge"),
            (BACKUP_CHANGED, "loader.switchBackupChanged"),
            ("Access is denied. (os error 5)", "loader.switchBackupFailed"),
        ] {
            let detail = loader_backup_error(reason.to_owned());
            let error = expected(detail.clone());
            assert_eq!(error.code, code, "{reason}");
            assert_eq!(error.detail.as_deref(), Some(detail.as_str()), "{reason}");
        }
        // A Cancel pressed while the backup runs is the user's choice, not a
        // refused backup.
        assert_eq!(
            expected(loader_backup_error(crate::downloads::CANCELLED.to_owned())).code,
            "download.cancelled"
        );
    }

    #[test]
    fn c5_memory_validation_errors_have_their_own_codes() {
        for (detail, code) in [
            (crate::memory::validate_mode("bogus").unwrap_err(), "config.memoryMode"),
            (crate::memory::validate_min("auto", Some(100), 4096).unwrap_err(), "config.minMemoryRange"),
            (crate::memory::validate_min("manual", Some(8192), 4096).unwrap_err(), "config.minMemoryAboveMax"),
            (crate::memory::validate_changed_heap_arguments("", "-Xmx2G").unwrap_err(), "config.heapArguments"),
        ] {
            assert_eq!(expected(detail.clone()).code, code, "{detail}");
            assert_eq!(crate::errors::AppError::from(detail).code, code);
        }
    }

    #[test]
    fn discover_failures_have_their_own_codes_and_keep_launcher_codes() {
        use crate::curseforge::{
            CF_HTTP_FAILED, CF_RATE_LIMITED, CF_READ_FAILED, CF_REFUSED, CF_UNREACHABLE, NOT_FOUND,
        };
        use crate::resources::{
            curseforge_sort, modrinth_search_query, search_limit, search_offset, version_offset,
            MODRINTH_NOT_FOUND, MODRINTH_RATE_LIMITED, MODRINTH_READ_FAILED, MODRINTH_UNREACHABLE,
        };
        use DiscoverSource::{CurseForge, Modrinth};
        let window = search_offset(Some(9977), 24).unwrap_err();
        let query = modrinth_search_query(&"x".repeat(501), "mod", None, None, None, None, None)
            .unwrap_err();
        let cases = [
            (Modrinth, expected(window.clone()), "discover.pageLimit"),
            (CurseForge, expected(window), "discover.pageLimit"),
            (Modrinth, expected(search_limit(Some(51)).unwrap_err()), "discover.requestInvalid"),
            (CurseForge, expected(curseforge_sort(Some("relevance")).unwrap_err()), "discover.requestInvalid"),
            (Modrinth, expected(query), "discover.requestInvalid"),
            (Modrinth, version_offset(Some(301)).unwrap_err(), "discover.versionPageLimit"),
            (Modrinth, expected(MODRINTH_UNREACHABLE), "discover.modrinthUnreachable"),
            (Modrinth, expected(MODRINTH_READ_FAILED), "discover.modrinthUnreachable"),
            (Modrinth, expected(MODRINTH_RATE_LIMITED), "discover.modrinthRateLimited"),
            (Modrinth, expected(MODRINTH_NOT_FOUND), "discover.projectNotFound"),
            (Modrinth, expected("Modrinth 请求失败（HTTP 502）"), "discover.modrinthFailed"),
            (Modrinth, expected("Modrinth 返回的资源信息无法解析"), "discover.modrinthFailed"),
            (CurseForge, expected(CF_UNREACHABLE), "discover.curseforgeUnreachable"),
            (CurseForge, expected(CF_READ_FAILED), "discover.curseforgeUnreachable"),
            (CurseForge, expected(CF_RATE_LIMITED), "discover.curseforgeRateLimited"),
            (CurseForge, expected(CF_REFUSED), "discover.curseforgeRefused"),
            (CurseForge, expected(NOT_FOUND), "discover.projectNotFound"),
            (CurseForge, expected(format!("{CF_HTTP_FAILED}500）")), "discover.curseforgeFailed"),
            (CurseForge, expected("CurseForge 数据格式无法解析"), "discover.curseforgeFailed"),
            // Launcher-wide codes keep their own explanation.
            (Modrinth, expected(crate::network::Error::Authentication.code()), "proxy.authentication"),
            (
                CurseForge,
                expected("请先在设置中保存你自己申请的 CurseForge API Key；不会使用其它启动器的 Key。"),
                "auth.serviceKeyMissing",
            ),
        ];
        for (source, error, code) in cases {
            let detail = error.detail.clone();
            let mapped = discover_error(source, error);
            assert_eq!(mapped.code, code, "{detail:?}");
            assert_ne!(mapped.code, "internal.unexpected");
            if code.starts_with("discover.") {
                assert_eq!(mapped.detail, detail, "the diagnostic detail is kept");
            }
        }
        assert_eq!(
            discover_failure(Modrinth, MODRINTH_RATE_LIMITED).code,
            "discover.modrinthRateLimited"
        );
    }

    #[test]
    fn fb_launch_version_error_codes_map_stably() {
        let offline = expected(format!("{PROFILE_OFFLINE_UNVERIFIED_PREFIX}1.21.1"));
        assert_eq!(offline.code, "version.offlineUnverified");
        assert_eq!(offline.params["id"], "1.21.1");

        let conflict = expected(format!("{PROFILE_CONFLICT_PREFIX}1.21.1\n原有版本元数据保存在 C:\\backup"));
        assert_eq!(conflict.code, "version.profileConflict");
        assert_eq!(conflict.params["id"], "1.21.1");

        let reinstall = expected(format!("{LOADER_REINSTALL_PREFIX}1.21.1-fabric-0.19.3"));
        assert_eq!(reinstall.code, "version.loaderReinstall");
        assert_eq!(reinstall.params["id"], "1.21.1-fabric-0.19.3");

        let artifact = expected(format!("{LOADER_ARTIFACT_MISSING_PREFIX}client-srg.jar；请重新安装对应加载器"));
        assert_eq!(artifact.code, "version.loaderArtifactMissing");
    }

    #[test]
    fn r10_other_launcher_sources_have_translatable_codes() {
        use crate::adopt::{
            SOURCE_CHANGED, SOURCE_DISMISS_FAILED_PREFIX, SOURCE_INSIDE_DATA, SOURCE_INVALID_PROFILE_PREFIX,
            SOURCE_KEPT_FILES_PREFIX, SOURCE_KEPT_SEPARATOR, SOURCE_KEPT_STAGE_PREFIX, SOURCE_LINKS,
            SOURCE_NO_SPACE_PREFIX, SOURCE_NOT_FOUND, SOURCE_NOT_INSTANCE, SOURCE_REQUIRES_LOADER_VERSION,
            SOURCE_OVERLAPS_GAME_FOLDER,
            SOURCE_REQUIRES_VERSION, SOURCE_TOO_LARGE_PREFIX, SOURCE_TOO_MANY, SOURCE_UNAVAILABLE_PREFIX,
            SOURCE_UNSUPPORTED,
        };
        for (detail, code) in [
            (SOURCE_NOT_FOUND, "launcherSource.notFound"),
            (SOURCE_UNSUPPORTED, "launcherSource.unsupported"),
            (SOURCE_INSIDE_DATA, "launcherSource.insideData"),
            (SOURCE_OVERLAPS_GAME_FOLDER, "launcherSource.overlapsGameFolder"),
            (SOURCE_REQUIRES_VERSION, "launcherSource.requiresVersion"),
            (SOURCE_REQUIRES_LOADER_VERSION, "launcherSource.requiresLoader"),
            (SOURCE_CHANGED, "launcherSource.changed"),
            (SOURCE_LINKS, "launcherSource.links"),
            (SOURCE_NOT_INSTANCE, "launcherSource.notAnInstance"),
            (SOURCE_TOO_MANY, "launcherSource.tooMany"),
        ] {
            assert_eq!(expected(detail).code, code, "{detail}");
        }
        let no_space = expected(format!("{SOURCE_NO_SPACE_PREFIX}{}\t{}", 300 * 1024 * 1024, 100 * 1024 * 1024));
        assert_eq!(no_space.code, LAUNCHER_SOURCE_NO_SPACE);
        assert_eq!(no_space.params["needed"], 300);
        assert_eq!(no_space.params["available"], 100);
        let large = expected(format!("{SOURCE_TOO_LARGE_PREFIX}{}", 40 * 1024 * 1024));
        assert_eq!(large.code, LAUNCHER_SOURCE_TOO_LARGE);
        assert_eq!(large.params["size"], 40);
        let profile = expected(format!("{SOURCE_INVALID_PROFILE_PREFIX}missing net.minecraft"));
        assert_eq!(profile.code, LAUNCHER_SOURCE_INVALID_PROFILE);
        assert_eq!(profile.params["reason"], "missing net.minecraft");
        let unavailable = expected(format!("{SOURCE_UNAVAILABLE_PREFIX}Access is denied."));
        assert_eq!(unavailable.code, LAUNCHER_SOURCE_UNAVAILABLE);
        let dismiss = expected(format!("{SOURCE_DISMISS_FAILED_PREFIX}Access is denied."));
        assert_eq!(dismiss.code, LAUNCHER_SOURCE_DISMISS_FAILED);
        let stage = expected(format!(
            "{SOURCE_KEPT_STAGE_PREFIX} C:\\stage{SOURCE_KEPT_SEPARATOR}occupied"
        ));
        assert_eq!(stage.code, LAUNCHER_SOURCE_KEPT_STAGE);
        assert_eq!(stage.params["path"], "C:\\stage");
        let files = expected(format!(
            "{SOURCE_KEPT_FILES_PREFIX} C:\\kept{SOURCE_KEPT_SEPARATOR}state changed"
        ));
        assert_eq!(files.code, LAUNCHER_SOURCE_KEPT_FILES);
        assert_eq!(files.params["path"], "C:\\kept");
    }
}
