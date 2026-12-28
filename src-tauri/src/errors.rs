use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub(crate) mod adopt;
pub(crate) mod assistant;
pub(crate) mod auth;
pub(crate) mod content;
pub(crate) mod curseforge;
pub(crate) mod downloads;
pub(crate) mod instances;
pub(crate) mod loaders;
pub(crate) mod modpacks;
pub(crate) mod network;
pub(crate) mod resources;
pub(crate) mod server_manager;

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
pub(crate) const LOCAL_IMPORT_PENDING: &str = "resource.importInterrupted";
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
pub(crate) const INSTANCE_WORLD_COPY_CONFLICT: &str = "instance.worldCopyConflict";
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
    let detail = detail.strip_prefix(assistant::ASSISTANT_PROVIDER_ERROR)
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
        .with_param("kind", assistant::classify_failure(status, message))
        .with_detail(message);
    if let Some(status) = status {
        error = error.with_param("status", status);
    }
    error
}

pub fn expected(detail: impl Into<String>) -> AppError {
    let detail = detail.into();
    if network::Error::is_code(&detail) {
        return AppError::new(detail);
    }
    if matches!(
        detail.as_str(),
        modpacks::UNSUPPORTED_MMC_FORMAT
            | modpacks::MISSING_GAME_VERSION
            | modpacks::CONFLICTING_LOADERS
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
            | INSTANCE_WORLD_COPY_CONFLICT
            | LOCAL_IMPORT_PENDING
            | content::SCREENSHOT_INVALID
            | content::SCREENSHOT_TOO_LARGE
            | assistant::ASSISTANT_REPLY_TRUNCATED
            | assistant::ASSISTANT_TEXT_TOOL_CALL
            | assistant::ASSISTANT_EMPTY_REPLY
            | "assistant.unsupportedEffort"
            | "assistant.imageRefused"
            | "assistant.imageTooLarge"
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
        adopt::SOURCE_NOT_FOUND
            | adopt::SOURCE_UNSUPPORTED
            | adopt::SOURCE_INSIDE_DATA
            | adopt::SOURCE_OVERLAPS_GAME_FOLDER
            | adopt::SOURCE_REQUIRES_VERSION
            | adopt::SOURCE_REQUIRES_LOADER_VERSION
            | adopt::SOURCE_CHANGED
            | adopt::SOURCE_LINKS
            | adopt::SOURCE_NOT_INSTANCE
            | adopt::SOURCE_TOO_MANY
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
    if let Some((needed, available)) = instances::backup_space_shortfall(&detail) {
        return AppError::new("backup.noSpace")
            .with_param("needed", needed)
            .with_param("available", available)
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(adopt::SOURCE_NO_SPACE_PREFIX) {
        let (needed, available) = rest.split_once('\t').unwrap_or((rest, "0"));
        return AppError::new(LAUNCHER_SOURCE_NO_SPACE)
            .with_param("needed", megabytes(needed))
            .with_param("available", megabytes(available))
            .with_detail(detail);
    }
    if let Some(size) = detail.strip_prefix(adopt::SOURCE_TOO_LARGE_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_TOO_LARGE)
            .with_param("size", megabytes(size))
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(adopt::SOURCE_INVALID_PROFILE_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_INVALID_PROFILE)
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(adopt::SOURCE_UNAVAILABLE_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_UNAVAILABLE)
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(adopt::SOURCE_DISMISS_FAILED_PREFIX) {
        return AppError::new(LAUNCHER_SOURCE_DISMISS_FAILED)
            .with_param("reason", rest.trim())
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(adopt::SOURCE_KEPT_STAGE_PREFIX) {
        let (path, reason) = rest.split_once(adopt::SOURCE_KEPT_SEPARATOR).unwrap_or((rest, ""));
        return AppError::new(LAUNCHER_SOURCE_KEPT_STAGE)
            .with_param("path", path.trim())
            .with_param("reason", reason.trim())
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(adopt::SOURCE_KEPT_FILES_PREFIX) {
        let (path, reason) = rest.split_once(adopt::SOURCE_KEPT_SEPARATOR).unwrap_or((rest, ""));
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
            .with_param("limitMb", MAX_32BIT_CHOSEN_HEAP_MB)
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
    if detail == instances::BACKUP_CHANGED {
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
    if let Some(path) = detail.strip_prefix(server_manager::EULA_NOT_RESTORED) {
        return AppError::new("server.eulaNotRestored")
            .with_param("path", path)
            .with_detail(detail);
    }
    if let Some(pid) = detail.strip_prefix(server_manager::SERVER_STILL_RUNNING)
        .and_then(|pid| pid.parse::<u32>().ok())
    {
        return AppError::new("server.stillRunning")
            .with_param("pid", pid)
            .with_detail(detail);
    }
    if let Some(fields) = detail.strip_prefix(server_manager::SETTINGS_CONFLICT) {
        return AppError::new("server.settingsConflict")
            .with_param("fields", fields.split(',').collect::<Vec<_>>())
            .with_detail(detail);
    }
    if let Some(key) = detail.strip_prefix(server_manager::IMPORT_PROPERTIES) {
        return AppError::new("server.importProperties")
            .with_param("key", key)
            .with_detail(detail);
    }
    if let Some(files) = detail.strip_prefix(modpacks::MANUAL_DOWNLOAD) {
        return AppError::new("modpack.manualDownload")
            .with_param("files", files)
            .with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(curseforge::MANUAL_DOWNLOAD) {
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
    if let Some(rest) = detail.strip_prefix(curseforge::DEPENDENCY_INSTALL_FIRST) {
        let encoded = rest.rsplit_once('\t').map_or(rest, |(_, encoded)| encoded);
        let value: Value = serde_json::from_str(encoded).unwrap_or(Value::Null);
        let mut error = AppError::new("resource.dependencyInstallFirst")
            .with_param("name", value["name"].as_str().unwrap_or_default());
        if let Some(folder) = value["folder"].as_str().filter(|folder| !folder.is_empty()) {
            error = error.with_param("folder", folder);
        }
        return error.with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(curseforge::DEPENDENCY_MANUAL_DOWNLOAD) {
        let encoded = rest.rsplit_once('\t').map_or(rest, |(_, encoded)| encoded);
        let value: Value = serde_json::from_str(encoded).unwrap_or(Value::Null);
        return AppError::new("resource.dependencyManualDownload")
            .with_param("name", value["name"].as_str().unwrap_or_default())
            .with_param("url", value["url"].as_str().unwrap_or_default())
            .with_param("file", value["file"].as_str().unwrap_or_default())
            .with_param("folder", value["folder"].as_str().unwrap_or("mods"))
            .with_detail(detail);
    }
    if let Some(port) = assistant::unavailable_port(&detail) {
        return AppError::new("assistant.mcpPortUnavailable")
            .with_param("port", port)
            .with_detail(detail);
    }
    if let Some(reason) = detail.strip_prefix(instances::LOADER_BACKUP_FAILED_PREFIX) {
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
        (content::RESOURCE_EXISTS_SUFFIX, "resource.alreadyExists"),
        (content::RESOURCE_NOT_ZIP_SUFFIX, "resource.fileInvalid"),
        (content::RESOURCE_TYPE_UNKNOWN_SUFFIX, "resource.typeUnknown"),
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
        loaders::OPTIFINE_READ_FAILED,
        loaders::OPTIFINE_SIZE_INVALID,
        loaders::OPTIFINE_NAME_INVALID,
        loaders::OPTIFINE_OPEN_FAILED,
        loaders::OPTIFINE_NOT_JAR,
        loaders::OPTIFINE_INVALID,
        loaders::OPTIFINE_FILENAME_INVALID,
        loaders::OPTIFINE_CHANGED,
    ] {
        if detail.starts_with(invalid) {
            return AppError::new("loader.optifineInvalid").with_detail(detail);
        }
    }
    if detail.starts_with("所选 JAR 不是有效的 OptiFine 安装器") {
        return AppError::new("loader.optifineInvalid").with_detail(detail);
    }
    if let Some(rest) = detail.strip_prefix(loaders::OPTIFINE_VERSION_MISMATCH_PREFIX) {
        let mut error = AppError::new("loader.optifineVersionMismatch");
        let split = rest
            .split_once(loaders::OPTIFINE_VERSION_MISMATCH_INFIX)
            .or_else(|| rest.split_once("，与当前所选版本 "));
        if let Some((installer, expected)) = split {
            error = error
                .with_param("installer", installer)
                .with_param(
                    "expected",
                    expected
                        .strip_suffix(loaders::OPTIFINE_VERSION_MISMATCH_SUFFIX)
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
    } else if detail.starts_with(modpacks::PLATFORM_REFUSED) {
        "modpack.platformUnavailable"
    } else if detail.starts_with(assistant::ASSISTANT_PROVIDER_ERROR) {
        return assistant_provider_error(&detail);
    } else if detail.starts_with(RESET_CREDENTIALS_PENDING) {
        "reset.credentialsPending"
    } else if detail.starts_with(RESET_SECRETS_LOCKED) {
        "reset.secretsLocked"
    } else if detail.starts_with(assistant::MCP_FAILED) {
        "assistant.mcpFailed"
    } else {
        match detail.as_str() {
            assistant::ASSISTANT_API_KEY_REQUIRED => "assistant.apiKeyRequired",
            assistant::ASSISTANT_API_KEY_UNCONFIRMED => "assistant.apiKeyUnconfirmed",
            assistant::ASSISTANT_MODEL_REQUIRED => "assistant.modelRequired",
            assistant::ASSISTANT_INVALID_BASE_URL => "assistant.invalidBaseUrl",
            assistant::ASSISTANT_EMPTY_MESSAGE => "assistant.emptyMessage",
            assistant::MCP_NOT_RUNNING => "assistant.mcpNotRunning",
            // The launcher's own words, not the service's: no reason to classify.
            "助手提供商配置已变更，请重新发送消息"
            | "助手工具调用上下文已达上限，请重新发送消息" => "assistant.providerError",
            STORAGE_STATE_CHANGED => "storage.stateChanged",
            "instance.exportPreviewChanged" => "instance.exportPreviewChanged",
            modpacks::UNMANAGED => "modpack.unmanaged",
            modpacks::PLAN_CHANGED => "modpack.planChanged",
            modpacks::NOT_NEWER => "modpack.notNewer",
            modpacks::VERSION_MISMATCH | modpacks::NOT_RELEASE => "modpack.versionMismatch",
            modpacks::DEPENDENCY_DRIFT => "modpack.dependencyDrift",
            modpacks::CONFLICT_CHOICE_INVALID => "modpack.conflictChoiceInvalid",
            modpacks::STAGE_MISMATCH | modpacks::LOCK_INVALID => "modpack.stageMismatch",
            modpacks::MANUAL_DOWNLOAD_REQUIRED => "modpack.manualDownloadRequired",
            modpacks::PACK_NOT_DOWNLOADABLE => "modpack.packNotDownloadable",
            modpacks::MANIFEST_FILE_MISSING | modpacks::MANIFEST_PROJECT_MISSING => "modpack.manifestMissing",
            modpacks::NOT_MRPACK => "modpack.notMrpack",
            modpacks::SHARED_ROOT => "modpack.sharedRoot",
            modpacks::PLATFORM_UNREACHABLE | modpacks::PLATFORM_INTERRUPTED => "modpack.platformUnavailable",
            RESOURCE_RECOVERY_CONFLICT => RESOURCE_RECOVERY_CONFLICT,
            RESOURCE_RECOVERY_INCOMPLETE => RESOURCE_RECOVERY_INCOMPLETE,
            RESOURCE_RECOVERY_REQUIRED => "resource.recoveryRequired",
            RESOURCE_PLAN_CHANGED => "resource.planChanged",
            RESOURCE_NOT_NEWER => "resource.notNewer",
            resources::MODRINTH_RATE_LIMITED => "discover.modrinthRateLimited",
            RESTORE_PENDING => "instance.restorePending",
            CONVERSION_PENDING => "instance.conversionPending",
            INSTALL_GAME_RUNNING => "install.gameRunning",
            GAME_RECOVERY_PENDING => "game.recoveryPending",
            server_manager::IMPORT_INSTALLER => "server.importInstaller",
            "所选参数文件不在导入的内容中" => "server.importArgsFileMismatch",
            server_manager::IMPORT_ARGS_FILE => "server.importArgsFile",
            server_manager::IMPORT_ARGS_INVALID => "server.importArgsInvalid",
            server_manager::IMPORT_NO_JAR => "server.importNoJar",
            server_manager::IMPORT_NOT_JAR => "server.importNotJar",
            server_manager::IMPORT_OWN_DATA => "server.importOwnData",
            server_manager::IMPORT_LINKS => "server.importLinks",
            server_manager::IMPORT_TOO_LARGE => "server.importTooLarge",
            server_manager::IMPORT_CHANGED => "server.importChanged",
            server_manager::CONSOLE_TIMEOUT => "server.consoleTimeout",
            server_manager::PROCESS_UNVERIFIED => "server.processUnverified",
            server_manager::SETTINGS_RECOVERY => "server.settingsRecovery",
            server_manager::SETTINGS_NOT_RESTORED => "server.settingsNotRestored",
            "server.properties 过大" => "server.propertiesTooLarge",
            // Codes another step already chose.
            "discover.projectNotFound" => "discover.projectNotFound",
            server_manager::IMPORTED_JAR_MISSING => "server.importedJarMissing",
            server_manager::IMPORTED_ARGS_MISSING => "server.importedArgsMissing",
            server_manager::IMPORTED_RECORD_INVALID => "server.importedRecordInvalid",
            server_manager::IMPORT_NEEDS_FOLDER => "server.importNeedsFolder",
            server_manager::IMPORT_PROPERTIES_TEXT => "server.importPropertiesText",
            server_manager::IMPORT_JAR_NAME => "server.importJarName",
            auth::CLIENT_MISSING => "auth.clientIdRequired",
            auth::CLIENT_REJECTED => "auth.clientRejected",
            auth::APP_NOT_APPROVED => "auth.appNotApproved",
            ACCOUNT_SESSION_CHANGED => "auth.sessionChanged",
            CREDENTIAL_CLEANUP_PENDING => "auth.credentialCleanupPending",
            CREDENTIAL_RECOVERY_FAILED => "auth.credentialRecoveryFailed",
            auth::AUTH_RATE_LIMITED => "auth.rateLimited",
            auth::GAME_NOT_OWNED => "auth.gameNotOwned",
            auth::GRANT_EXPIRED => "auth.grantExpired",
            auth::XBOX_PROFILE_MISSING => "auth.xboxProfileMissing",
            auth::XBOX_REGION_UNSUPPORTED => "auth.xboxRegionUnsupported",
            auth::XBOX_AGE_CHECK => "auth.xboxAgeCheck",
            auth::XBOX_FAMILY_REQUIRED => "auth.xboxFamilyRequired",
            auth::MC_EXCHANGE_FAILED => "auth.minecraftExchangeFailed",
            auth::XBOX_FAILED => "auth.xboxFailed",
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
            content::WORLD_RESERVED_NAME => "world.reservedName",
            content::DATAPACK_INVALID => "datapack.invalid",
            content::DATAPACK_EXISTS => "datapack.exists",
            content::DATAPACK_NOT_FOUND => "datapack.notFound",
            content::DATAPACK_MANIFEST_CONFLICT => "datapack.manifestConflict",
            "请先在设置中保存你自己申请的 CurseForge API Key；不会使用其它启动器的 Key。" => {
                "auth.serviceKeyMissing"
            }
            "任务不存在" => "download.notFound",
            "任务已取消，已校验文件保留供下次复用" => "download.cancelled",
            "此游戏版本没有可安装的加载器版本" => "resource.loaderUnavailable",
            loaders::OPTIFINE_ONLINE_UNAVAILABLE => "loader.optifineOnlineUnavailable",
            loaders::LOADER_BUILD_UNSUPPORTED => "loader.buildUnsupported",
            instances::BASE_VERSION_UNKNOWN => "instance.baseVersionUnknown",
            "请回到对应资源、整合包或备份页面重新执行；已校验文件会复用" => {
                "download.retryUnsupported"
            }
            "该任务仍在执行或排队" => "download.active",
            downloads::HISTORY_CHANGED => "download.historyChanged",
            downloads::BUSY => "download.busy",
            downloads::ALREADY_RETRIED => "download.alreadyRetried",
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
    let code = if detail.starts_with(resources::DISCOVER_REQUEST_INVALID) {
        "discover.requestInvalid"
    } else {
        match detail.as_str() {
            resources::SEARCH_PAGE_LIMIT => "discover.pageLimit",
            resources::VERSION_PAGE_LIMIT => "discover.versionPageLimit",
            resources::MODRINTH_NOT_FOUND | curseforge::NOT_FOUND => {
                "discover.projectNotFound"
            }
            resources::MODRINTH_UNREACHABLE | resources::MODRINTH_READ_FAILED => {
                "discover.modrinthUnreachable"
            }
            curseforge::CF_UNREACHABLE | curseforge::CF_READ_FAILED => {
                "discover.curseforgeUnreachable"
            }
            curseforge::CF_RATE_LIMITED => "discover.curseforgeRateLimited",
            curseforge::CF_REFUSED => "discover.curseforgeRefused",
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
    use instances::{
        BACKUP_CHANGED, LINKS_REFUSED, TREE_SPECIAL_FILE, TREE_TOO_DEEP, TREE_TOO_LARGE, TREE_TOO_MANY_ENTRIES,
        TREE_TOO_MANY_FILES, backup_space_shortfall,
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

/// A 32-bit process on 64-bit Windows can reserve about 1.5 GB in one piece, so a chosen
/// heap up to that still starts. Only the automatic value stays at the safer limit above.
pub(crate) const MAX_32BIT_CHOSEN_HEAP_MB: u32 = 1536;

#[cfg(test)]
mod tests;
