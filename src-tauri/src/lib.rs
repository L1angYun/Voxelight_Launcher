#![recursion_limit = "512"]
mod appearance;
mod adopt;
mod archives;
mod assistant;
mod auth;
mod auth_commands;
mod auth_dto;
mod authlib_injector;
mod client_id;
mod commands;
mod connections;
mod content;
mod crash_findings;
mod curseforge;
mod curseforge_api;
mod curseforge_fingerprint;
mod curseforge_identity;
mod curseforge_key;
mod curseforge_pack;
mod curseforge_packs;
mod curseforge_projects;
mod curseforge_search;
mod curseforge_updates;
mod datapacks;
mod default_skins;
mod disk_space;
mod download_commands;
mod download_io;
mod downloads;
mod errors;
mod exit_saves;
mod exit_timing;
mod file_inventory;
mod game_folder_commands;
mod game_folders;
mod game_launch;
mod game_output;
mod game_libraries;
mod game_window;
mod game_process;
mod installed_versions;
mod instance_backups;
mod instance_conversion;
mod instance_creation;
mod instance_dependencies;
mod instance_export;
mod instance_guards;
mod instance_icon;
mod instance_isolation;
mod instance_java;
mod instance_loader;
mod instance_pack_update;
mod instance_paths;
mod instance_profiles;
mod instance_records;
mod instance_removal;
mod instance_restore;
mod instance_scan;
mod instances;
mod integrity;
mod java_output;
mod java_runtimes;
mod jvm_arguments;
mod launch_commands;
mod launch_files;
mod launcher_log;
mod launcher_pack;
mod launcher_reset;
mod loader_commands;
mod loader_installer;
mod loader_parents;
mod loader_profiles;
mod loader_publication;
mod loader_switch;
mod loader_versions;
mod loaders;
mod local_import;
mod local_resources;
mod lwjgl;
mod managed_pack;
mod manifests;
mod minecraft;
mod memory;
mod merged_profile;
mod metadata_fetch;
mod models;
mod mod_metadata;
mod modpacks;
mod modrinth_api;
mod modrinth_pack;
mod nbt;
mod network;
mod network_check;
mod network_commands;
mod notifications;
mod optifine;
mod pack_cleanup;
mod pack_export;
mod pack_files;
mod pack_lock;
mod pack_staging;
mod pack_update;
mod pack_update_plan;
mod pack_versions;
mod part_store;
mod parts;
mod patched_lwjgl;
mod path_grants;
mod platform;
mod png_preview;
mod process_identity;
mod quick_play;
mod request_ledger;
mod request_pacing;
mod process_output;
mod processes;
mod proxy_detection;
mod recycle_bin;
mod redaction;
mod resource_catalog;
mod resource_deletion;
mod resource_downloads;
mod resource_history;
mod resource_paths;
mod resource_projects;
mod resource_recovery;
mod resource_request;
mod resource_search;
mod resource_support;
mod resource_targets;
mod resource_tasks;
mod resource_transactions;
mod resource_updates;
mod resources;
mod running_games;
mod runtime_cleanup;
mod screenshots;
mod secrets;
mod server_exit;
mod server_manager;
mod server_properties;
mod servers;
mod settings;
mod shutdown;
mod source_select;
mod sources;
mod staged_pack;
mod staging;
mod standalone_fabric;
mod state;
mod storage;
pub mod system_drive;
mod test_points;
mod turn_signal;
mod updates;
mod verified_downloads;
mod version_context;
mod version_profiles;
mod weather;
mod world_transfer;

use std::{fs, path::Path};
use tauri::{Emitter, Manager};

fn show_startup_error(message: &str) {
    eprintln!("[voxelight/fatal] {message}");
    #[cfg(windows)]
    {
        use windows::{
            core::HSTRING,
            Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK},
        };
        let text = HSTRING::from(message);
        let caption = HSTRING::from("Voxelight Launcher");
        unsafe {
            MessageBoxW(None, &text, &caption, MB_OK | MB_ICONERROR);
        }
    }
}

fn fail_startup(message: String) -> ! {
    show_startup_error(&message);
    std::process::exit(1);
}

fn quarantine_webview_profile(path: &Path) -> bool {
    if !path.exists() {
        return true;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let timestamp = chrono::Utc::now().format("%Y%m%d-%H%M%S-%3f");
    let backup = parent.join(format!("webview-old-{timestamp}"));
    match fs::rename(path, &backup) {
        Ok(()) => {
            eprintln!(
                "[voxelight/webview] moved locked profile {} to {}",
                path.display(),
                backup.display()
            );
            return true;
        }
        Err(error) => {
            eprintln!(
                "[voxelight/webview] could not move profile {}: {error}; deleting it",
                path.display()
            );
        }
    }
    let removed = if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    match removed {
        Ok(()) => {
            eprintln!(
                "[voxelight/webview] deleted locked profile {}",
                path.display()
            );
            true
        }
        Err(error) => {
            eprintln!(
                "[voxelight/webview] could not delete profile {}: {error}",
                path.display()
            );
            false
        }
    }
}

/// `voxelight-launcher.exe --update-helper`: the update hand-off helper.
/// Returns the process exit code; it never opens the profile or a window.
pub fn run_update_helper() -> i32 {
    updates::helper::main()
}

pub fn run() {
    let result = tauri::Builder::default()
        .manage(shutdown::Exit::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let failure = std::env::args_os().nth(1)
                .and_then(|arg| updates::helper::failure_code(arg.to_str()?));
            let state = match crate::state::LauncherState::load() {
                Ok(state) => state,
                Err(error) => {
                    let message = match error.in_use_detail() {
                        Some((path, primary)) => integrity::profile_in_use(path, primary.as_deref()),
                        None => integrity::data_directory_failure(&error.to_string()),
                    };
                    fail_startup(integrity::with_update_failure(message, failure))
                }
            };
            java_runtimes::recover_runtime_replacements(&state.data_dir);
            java_output::clear_abandoned_parts(&state.data_dir);
            // Upgrade offline before the first settings draft takes a revision.
            // Recovery remains available from Lumen even if storage is busy.
            let _ = assistant::profiles::list(&state);
            let webview_data = state.data_dir.join("webview");
            let config = state.snapshot().unwrap_or_else(|error| fail_startup(error)).config;
            let auth = std::sync::Arc::new(auth::AuthService::new(state.data_dir.clone(), &config));
            if let Err(error) = auth.recover_credential_removals(&state) {
                eprintln!("[voxelight/auth] deferred credential cleanup: {error}");
            }
            if let Ok(data) = state.snapshot() {
                let auth = auth.clone();
                tauri::async_runtime::spawn_blocking(move || auth.register_saved_tokens(&data.accounts));
            }
            let state = std::sync::Arc::new(state);
            let lumen = assistant::session::Sessions::attached(&state);
            let sessions = std::sync::Arc::downgrade(&lumen);
            let launcher = std::sync::Arc::downgrade(&state);
            app.manage(lumen);
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                    let Some(sessions) = sessions.upgrade() else { break };
                    sessions.expire(std::time::Instant::now());
                    let Some(state) = launcher.upgrade() else { break };
                    state.request_ledger.expire();
                    state.control.expire_unclaimed_reservations(std::time::Instant::now());
                }
            });
            state.control.bind_events(app.handle().clone());
            app.manage(state.games.clone());
            #[cfg(windows)]
            processes::recover_games(app.handle(), &state);
            app.manage(std::sync::Arc::new(
                server_manager::ServerRegistry::default(),
            ));
            app.manage(path_grants::PathGrants::default());
            app.manage(std::sync::Arc::new(assistant::McpService::default()));
            app.manage(std::sync::Arc::new(updates::UpdateService::on_startup(failure)));
            tauri::async_runtime::spawn_blocking(updates::sweep::sweep_on_startup);
            {
                // Parts nobody resumed for a week, then the oldest above 4 GiB (U0266).
                let (data_dir, game_directory) = (state.data_dir.clone(), config.game_directory.clone());
                tauri::async_runtime::spawn_blocking(move || {
                    let game_root = crate::storage::configured_game_root(Path::new(&game_directory)).ok();
                    crate::part_store::sweep_on_startup(crate::part_store::startup_stores(&data_dir, game_root.as_deref()));
                });
            }
            app.manage(state.clone());
            #[cfg(windows)]
            if let Ok(snapshot) = state.snapshot() {
                tauri::async_runtime::spawn_blocking(move || {
                    process_output::sweep_stale_scratch(&snapshot);
                });
            }
            app.manage(auth);
            let mut window_config = match app.config().app.windows.first().cloned() {
                Some(config) => config,
                None => fail_startup(
                    "启动器窗口配置缺失。请重新安装 Voxelight Launcher。".into(),
                ),
            };
            if let Ok(Some(screen)) = app.primary_monitor() {
                let free = screen.work_area().size.to_logical::<f64>(screen.scale_factor());
                platform::fit_window(&mut window_config, free.width, free.height);
            }
            let build_window = |profile: Option<&Path>| -> Result<(), String> {
                let builder = tauri::WebviewWindowBuilder::from_config(
                    app,
                    &window_config,
                )
                .map_err(|error| format!("准备主窗口失败：{error}"))?
                .background_color(platform::initial_window_background(&config.theme));
                let builder = match profile {
                    Some(path) => builder.data_directory(path.to_path_buf()),
                    None => builder,
                };
                let window = builder
                    .build()
                    .map_err(|error| format!("创建主窗口失败：{error}"))?;
                shutdown::listen(&window);
                let safety_window = window.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(3000)).await;
                    if matches!(safety_window.is_visible(), Ok(false)) {
                        let _ = safety_window.show();
                        let _ = safety_window.set_focus();
                    }
                });
                let handle = app.handle().clone();
                let label = window.label().to_string();
                let target = window.clone();
                window.on_window_event(move |event| {
                    if matches!(event, tauri::WindowEvent::Focused(true)) {
                        notifications::clear(&handle);
                    }
                    if matches!(event, tauri::WindowEvent::Destroyed) {
                        shutdown::destroyed(&handle, &label);
                    }
                    if let tauri::WindowEvent::DragDrop(drop_event) = event {
                        match drop_event {
                            tauri::DragDropEvent::Enter { paths, .. } => {
                                let _ = target.emit(
                                    "launcher://file-drag",
                                    serde_json::json!({ "active": true, "count": paths.len() }),
                                );
                            }
                            tauri::DragDropEvent::Leave => {
                                let _ = target.emit(
                                    "launcher://file-drag",
                                    serde_json::json!({ "active": false, "count": 0 }),
                                );
                            }
                            tauri::DragDropEvent::Drop { paths, .. } => {
                                let _ = target.emit(
                                    "launcher://file-drag",
                                    serde_json::json!({ "active": false, "count": 0 }),
                                );
                                let grants = handle.state::<path_grants::PathGrants>();
                                let dropped = grants.grant_dropped(paths, &label);
                                let _ = target.emit("launcher://file-drop", dropped);
                            }
                            _ => {}
                        }
                    }
                });
                Ok(())
            };
            let destroy_partial_window = || {
                if let Some(window) = app.get_webview_window(&window_config.label) {
                    let _ = window.destroy();
                }
            };

            eprintln!(
                "[voxelight/setup] creating WebView2 profile at {}",
                webview_data.display()
            );
            if let Err(first_error) = build_window(Some(&webview_data)) {
                eprintln!(
                    "[voxelight/setup] WebView2 profile attempt failed: {first_error}"
                );
                destroy_partial_window();
                let local_profile_fresh = quarantine_webview_profile(&webview_data);
                let retry_profile = if local_profile_fresh {
                    webview_data.clone()
                } else {
                    webview_data.with_file_name(format!(
                        "webview-recovery-{}",
                        uuid::Uuid::new_v4()
                    ))
                };
                eprintln!(
                    "[voxelight/setup] retrying with fresh local WebView2 profile {}",
                    retry_profile.display()
                );
                if let Err(retry_error) = build_window(Some(&retry_profile)) {
                    eprintln!(
                        "[voxelight/setup] fresh local profile failed: {retry_error}"
                    );
                    destroy_partial_window();
                    eprintln!(
                        "[voxelight/setup] retrying with the default WebView2 profile"
                    );
                    if let Err(default_error) = build_window(None) {
                        destroy_partial_window();
                        fail_startup(format!(
                            "无法创建启动器窗口。\n\n本地配置：{first_error}\n重建配置：{retry_error}\n系统默认配置：{default_error}\n\n请关闭残留的 msedgewebview2.exe 进程，或重启 Windows 后重试。"
                        ));
                    }
                }
            }
            if let Err(error) = platform::start_system_appearance_watcher(app.handle()) {
                eprintln!(
                    "[voxelight/setup] appearance watcher unavailable; continuing without live system appearance updates: {error}"
                );
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            path_grants::choose_launcher_path,
            commands::bootstrap,
            settings::get_config,
            patched_lwjgl::get_patched_lwjgl_info,
            settings::mark_patched_lwjgl_notice_shown,
            memory::get_memory_overview,
            settings::save_config,
            settings::set_tour_completed,
            settings::save_appearance_config,
            launcher_reset::reset_launcher_state,
            launch_commands::list_versions,
            launch_commands::scan_versions,
            launch_commands::detect_java,
            instance_creation::create_instance,
            instance_creation::create_game_instance,
            instance_creation::create_instance_from_version,
            instance_creation::copy_instance,
            instance_creation::suggest_instance_name,
            instance_removal::delete_instance,
            instance_removal::list_instance_dependants,
            instance_removal::list_hidden_instances,
            instance_restore::list_interrupted_instances,
            instance_removal::restore_instance,
            instance_isolation::set_instance_isolation,
            game_folder_commands::set_active_game_folder,
            game_folder_commands::open_game_folder,
            game_folder_commands::list_game_folder_counts,
            game_folder_commands::remove_game_folder_settings,
            adopt::list_launcher_sources,
            adopt::inspect_launcher_source,
            adopt::import_launcher_instance,
            adopt::dismiss_launcher_suggestion,
            instance_removal::remove_instance,
            auth_commands::add_offline_account,
            auth_commands::select_account,
            auth_commands::remove_account,
            launch_commands::install_version,
            launch_commands::launch_game,
            game_folder_commands::open_folder,
            auth_commands::start_microsoft_login,
            resources::install_resource,
            resources::resolve_resource_targets,
            resources::create_instance_for_resource,
            resources::get_resource_context,
            resources::get_mod_support,
            resource_projects::get_modrinth_project_details,
            resource_projects::get_modrinth_project_versions,
            curseforge_projects::get_curseforge_project_details,
            curseforge_projects::get_curseforge_project_versions,
            local_resources::list_local_resources,
            local_resources::read_local_mod_icon,
            local_resources::toggle_resource,
            local_resources::delete_local_resources,
            resource_updates::check_resource_updates,
            resource_updates::cancel_resource_checks,
            resource_updates::update_resource,
            resource_updates::update_resources,
            resource_updates::list_resource_update_history,
            resource_updates::rollback_resource_update,
            resource_updates::clear_resource_update_history,
            resource_updates::recover_resource_update,
            auth_commands::begin_microsoft_login,
            auth_commands::poll_microsoft_login,
            auth_commands::cancel_auth_login,
            auth_commands::login_authlib,
            auth_commands::select_authlib_profile,
            auth_commands::refresh_account,
            auth_commands::get_player_profile,
            auth_commands::read_skin_preview,
            auth_commands::upload_account_skin,
            auth_commands::reset_account_skin,
            auth_commands::select_account_cape,
            auth_commands::set_service_secret,
            auth_commands::get_service_status,
            network_commands::test_proxy_connection,
            network_commands::detect_local_proxies,
            source_select::get_download_source_verdict,
            updates::check_launcher_update,
            updates::get_launcher_update_state,
            updates::set_launcher_update_preferences,
            updates::download_launcher_update,
            updates::cancel_launcher_update,
            updates::install_launcher_update_and_exit,
            network_commands::set_proxy_credentials,
            loader_commands::list_loader_versions,
            loader_commands::install_loader,
            loader_commands::install_optifine_installer,
            download_commands::reserve_launch_task,
            resource_tasks::reserve_resource_task,
            download_commands::list_download_tasks,
            download_commands::set_download_paused,
            download_commands::cancel_download_task,
            download_commands::queue_install,
            download_commands::retry_download_task,
            download_commands::retry_failed_downloads,
            download_commands::clear_unfinished_downloads,
            download_commands::clear_download_history,
            instances::update_instance,
            instance_icon::choose_instance_icon,
            instance_icon::read_instance_icon,
            instance_conversion::convert_managed_instance,
            instance_conversion::recover_instance_conversion,
            instance_loader::change_instance_loader,
            instance_backups::backup_instance,
            instance_backups::list_instance_backups,
            instance_restore::restore_instance_backup,
            instance_restore::recover_instance_restore,
            instance_export::export_instance_zip,
            pack_versions::list_modpack_versions,
            pack_versions::list_curseforge_modpack_versions,
            pack_update::check_modpack_update,
            pack_update::plan_modpack_update,
            pack_update::apply_modpack_update,
            modpacks::import_modpack,
            modpacks::install_modrinth_modpack,
            modpacks::install_curseforge_modpack,
            pack_export::plan_modrinth_export,
            pack_export::export_modrinth_modpack,
            processes::list_running_games,
            processes::stop_game,
            processes::diagnose_instance,
            processes::read_game_log,
            processes::export_diagnostics,
            servers::list_servers,
            servers::save_server,
            servers::remove_server,
            servers::ping_server,
            servers::discover_lan,
            network_check::check_network_environment,
            server_manager::list_managed_servers,
            server_manager::create_managed_server,
            server_manager::update_managed_server,
            server_manager::set_managed_server_eula,
            server_manager::start_managed_server,
            server_manager::stop_managed_server,
            server_manager::send_managed_server_command,
            server_manager::read_managed_server_logs,
            server_manager::import::inspect_server_import,
            server_manager::import::import_managed_server,
            java_runtimes::install_java,
            default_skins::get_default_skin,
            content::list_worlds,
            quick_play::list_quick_play_worlds,
            world_transfer::backup_world,
            world_transfer::import_world,
            datapacks::list_world_datapacks,
            datapacks::import_world_datapacks,
            datapacks::toggle_world_datapack,
            datapacks::delete_world_datapack,
            screenshots::list_screenshots,
            screenshots::read_screenshot,
            local_import::import_local_resources,
            resource_search::search_modrinth,
            curseforge_search::search_curseforge,
            resources::install_curseforge_resource,
            appearance::get_launcher_background,
            appearance::set_launcher_background,
            appearance::export_launcher_config,
            appearance::import_launcher_config,
            assistant::get_assistant_status,
            assistant::list_assistant_profiles,
            assistant::edit_assistant_profile,
            assistant::list_assistant_models,
            assistant::test_assistant_connection,
            assistant::assistant_chat,
            assistant::get_assistant_reasoning,
            assistant::open_assistant_session,
            assistant::resume_assistant_turn,
            assistant::retry_assistant_answer,
            assistant::assistant_wake,
            assistant::cancel_assistant_session,
            assistant::start_mcp_server,
            assistant::stop_mcp_server,
            assistant::rotate_mcp_token,
            assistant::get_mcp_token,
            weather::weather_position,
            weather::local_weather,
            weather::find_weather_places,
            weather::open_location_settings,
            notifications::show_notification,
            notifications::notifications_disabled,
            notifications::open_notification_settings,
            platform::get_system_appearance,
        ])
        .build(tauri::generate_context!())
        .map(|app| app.run(|handle, event| {
            if let tauri::RunEvent::ExitRequested { code, api, .. } = &event {
                shutdown::step(handle, "server-gate");
                let mut prevented = false;
                if let Some(servers) = handle.try_state::<std::sync::Arc<server_manager::ServerRegistry>>() {
                    if servers.request_exit(|| {
                        prevented = true;
                        api.prevent_exit();
                    }) {
                        let servers = servers.inner().clone();
                        let handle = handle.clone();
                        let code = code.unwrap_or(0);
                        shutdown::step(&handle, "server-stop");
                        tauri::async_runtime::spawn(async move {
                            if servers.shutdown(std::time::Duration::from_secs(30)).await {
                                shutdown::step(&handle, "exit-request");
                                handle.exit(code);
                            } else {
                                shutdown::blocked(&handle);
                            }
                        });
                    }
                }
                if !prevented {
                    shutdown::step(handle, "event-loop-exit");
                }
            }
            if matches!(event, tauri::RunEvent::Exit) {
                shutdown::finish(handle);
            }
        }));
    if let Err(error) = result {
        fail_startup(format!("Voxelight Launcher 启动失败。\n\n{error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview_profile_is_quarantined_before_retry() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/core-tests")
            .join(format!("webview-recovery-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let profile = root.join("webview");
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join("locked"), b"synthetic").unwrap();

        assert!(quarantine_webview_profile(&profile));
        assert!(!profile.exists());
        let backups = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("webview-old-")
            })
            .count();
        assert_eq!(backups, 1);

        fs::remove_dir_all(root).unwrap();
    }
}
