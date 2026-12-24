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
    assert_eq!(expected(crate::errors::instances::BACKUP_CHANGED).code, "backup.filesChanged");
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
    assert_eq!(expected(crate::errors::modpacks::UNSUPPORTED_MMC_FORMAT).code, "modpack.unsupportedMmcFormat");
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
    assert_eq!(expected(crate::errors::downloads::BUSY).code, "download.busy");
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
    assert_eq!(expected(crate::errors::content::DATAPACK_INVALID).code, "datapack.invalid");
    assert_eq!(expected(crate::errors::content::DATAPACK_EXISTS).code, "datapack.exists");
    assert_eq!(expected(crate::errors::content::DATAPACK_NOT_FOUND).code, "datapack.notFound");
    assert_eq!(expected(crate::errors::content::DATAPACK_MANIFEST_CONFLICT).code, "datapack.manifestConflict");
}

#[test]
fn microsoft_auth_constants_map_to_stable_error_codes() {
    use crate::errors::auth::{
        APP_NOT_APPROVED, AUTH_RATE_LIMITED, CLIENT_MISSING, CLIENT_REJECTED, MC_EXCHANGE_FAILED, XBOX_FAILED,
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
    let detail = format!("{}8675309\n「Fixture」文件 8675309 禁止第三方分发或未提供可用下载地址。", crate::errors::curseforge::MANUAL_DOWNLOAD);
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
        crate::errors::curseforge::DEPENDENCY_INSTALL_FIRST,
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
        crate::errors::curseforge::DEPENDENCY_MANUAL_DOWNLOAD,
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
    let detail = format!("{}{list}", crate::errors::modpacks::MANUAL_DOWNLOAD);
    let error = expected(detail.clone());
    assert_eq!(error.code, "modpack.manualDownload");
    assert_eq!(error.params["files"], list);
    assert_eq!(error.detail.as_deref(), Some(detail.as_str()));
    assert_eq!(expected(crate::errors::modpacks::NOT_RELEASE).code, "modpack.versionMismatch");
    assert_eq!(
        expected(crate::errors::modpacks::MANUAL_DOWNLOAD_REQUIRED).code,
        "modpack.manualDownloadRequired"
    );
    assert_eq!(expected(crate::errors::modpacks::PACK_NOT_DOWNLOADABLE).code, "modpack.packNotDownloadable");
    for missing in [crate::errors::modpacks::MANIFEST_FILE_MISSING, crate::errors::modpacks::MANIFEST_PROJECT_MISSING] {
        assert_eq!(expected(missing).code, "modpack.manifestMissing");
    }
}

#[test]
fn v2_server_import_refusals_have_their_own_codes() {
    use crate::errors::server_manager::{
        IMPORT_ARGS_FILE, IMPORT_CHANGED, IMPORT_INSTALLER, IMPORT_JAR_NAME, IMPORT_LINKS, IMPORT_NEEDS_FOLDER,
        IMPORT_NOT_JAR, IMPORT_NO_JAR, IMPORT_OWN_DATA, IMPORT_PROPERTIES, IMPORT_PROPERTIES_TEXT,
        IMPORT_TOO_LARGE,
    };
    for (detail, code) in [
        (IMPORT_INSTALLER, "server.importInstaller"),
        (IMPORT_ARGS_FILE, "server.importArgsFile"),
        (IMPORT_NO_JAR, "server.importNoJar"),
        (IMPORT_NOT_JAR, "server.importNotJar"),
        (IMPORT_OWN_DATA, "server.importOwnData"),
        (IMPORT_LINKS, "server.importLinks"),
        (IMPORT_TOO_LARGE, "server.importTooLarge"),
        (IMPORT_CHANGED, "server.importChanged"),
        (crate::errors::server_manager::IMPORTED_JAR_MISSING, "server.importedJarMissing"),
        (crate::errors::server_manager::IMPORTED_RECORD_INVALID, "server.importedRecordInvalid"),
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
    use crate::errors::assistant::{MCP_FAILED, MCP_NOT_RUNNING, bind_failed};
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
    use crate::{
        errors::loaders::{OPTIFINE_CHANGED, OPTIFINE_FILENAME_INVALID, OPTIFINE_INVALID, OPTIFINE_NAME_INVALID, OPTIFINE_NOT_JAR, OPTIFINE_ONLINE_UNAVAILABLE, OPTIFINE_OPEN_FAILED, OPTIFINE_READ_FAILED, OPTIFINE_SIZE_INVALID},
        optifine::optifine_version_mismatch,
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
    assert_eq!(expected(crate::errors::loaders::LOADER_BUILD_UNSUPPORTED).code, "loader.buildUnsupported");
    assert_eq!(online.detail.as_deref(), Some(OPTIFINE_ONLINE_UNAVAILABLE));
    assert_eq!(
        expected(crate::errors::instances::BASE_VERSION_UNKNOWN).code,
        "instance.baseVersionUnknown"
    );
    assert_eq!(
        expected("所选参数文件不在导入的内容中").code,
        "server.importArgsFileMismatch"
    );
}

#[test]
fn u7_refused_pre_switch_backups_name_their_reason() {
    use crate::{
        errors::instances::{BACKUP_CHANGED, LINKS_REFUSED, TREE_SPECIAL_FILE, TREE_TOO_DEEP, TREE_TOO_LARGE, TREE_TOO_MANY_ENTRIES, TREE_TOO_MANY_FILES},
        instance_loader::loader_backup_error,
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
    use crate::{
        curseforge_api::CF_HTTP_FAILED,
        errors::curseforge::{CF_RATE_LIMITED, CF_READ_FAILED, CF_REFUSED, CF_UNREACHABLE, NOT_FOUND},
    };
    use crate::{
        errors::resources::{MODRINTH_NOT_FOUND, MODRINTH_RATE_LIMITED, MODRINTH_READ_FAILED, MODRINTH_UNREACHABLE},
        resource_catalog::{curseforge_sort, search_limit, search_offset, version_offset},
        resource_search::modrinth_search_query,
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
        (Modrinth, expected(crate::errors::network::Error::Authentication.code()), "proxy.authentication"),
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
    use crate::errors::adopt::{
        SOURCE_CHANGED, SOURCE_DISMISS_FAILED_PREFIX, SOURCE_INSIDE_DATA, SOURCE_INVALID_PROFILE_PREFIX,
        SOURCE_KEPT_FILES_PREFIX, SOURCE_KEPT_SEPARATOR, SOURCE_KEPT_STAGE_PREFIX, SOURCE_LINKS,
        SOURCE_NOT_FOUND, SOURCE_NOT_INSTANCE, SOURCE_NO_SPACE_PREFIX, SOURCE_OVERLAPS_GAME_FOLDER,
        SOURCE_REQUIRES_LOADER_VERSION, SOURCE_REQUIRES_VERSION, SOURCE_TOO_LARGE_PREFIX, SOURCE_TOO_MANY,
        SOURCE_UNAVAILABLE_PREFIX, SOURCE_UNSUPPORTED,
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
