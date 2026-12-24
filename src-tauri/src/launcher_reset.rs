//! Setting the launcher back to how it was first installed.

use crate::{errors::{AppResult, expected}, models::Config, state::{LauncherState, Shared}};
use std::{path::Path, sync::Arc};
use tauri::State;

/// Restores all launcher preferences, registrations, encrypted secrets, and task history
/// back to factory defaults (including re-enabling the first-run welcome OOBE).
/// Never deletes the Minecraft game directory, worlds, saves, mods, backups, or server files.
pub(crate) async fn reset_launcher_state_inner(
    state: &Arc<LauncherState>,
    auth: &crate::auth::AuthService,
    servers: &crate::server_manager::ServerRegistry,
    mcp: &crate::assistant::McpService,
    updates: &crate::updates::UpdateService,
) -> Result<Config, String> {
    let _operation = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成后修改配置".to_owned())?;
    let _server_hold = servers
        .try_hold()
        .ok_or_else(|| crate::errors::RESET_SERVER_RUNNING.to_owned())?;
    if !state.games.snapshot()?.is_empty() {
        return Err(crate::errors::RESET_GAME_RUNNING.into());
    }
    if servers.any_running_with_records(state) {
        return Err(crate::errors::RESET_SERVER_RUNNING.into());
    }
    // Paused tasks count too. The history itself goes after the commit: a
    // reset that cannot finish must not take anything with it.
    if state.control.has_unfinished() {
        return Err(crate::errors::RESET_DOWNLOADS_ACTIVE.into());
    }
    let old_game_dir = state.snapshot()?.config.game_directory;

    mcp.stop();

    // Everything runs under the credential lock that a login commit takes, so
    // the accounts read here are exactly the ones the commit clears.
    //
    // 1. Every secret that is not an account token (the CurseForge and Lumen
    //    keys, proxy credentials of any endpoint, leftovers) is moved aside. A
    //    file that cannot be moved aborts the reset with everything put back.
    // 2. The commit clears the accounts and, in the same durable revision,
    //    queues every account id in `pending_credential_removals` and the
    //    folder of step 1 in `discarded_secret_folders`. A failed commit puts
    //    the files back; so does startup recovery when the folder is not queued.
    // 3. The folder and the tokens are deleted after the commit. What cannot be
    //    deleted, or a crash at this point, leaves only queued entries, which
    //    startup recovery finishes. Nothing else can be left behind.
    let fresh = Config::default();
    let mut channel_changed = false;
    let data_dir = state.data_dir.clone();
    let mut committed = None;
    let mut discarded = Vec::new();
    let result = {
        let _keys = crate::assistant::KEY_WRITE.lock().map_err(|_| "assistant.profileRecovery")?;
        auth.reset_all_credentials(|| {
            let live = state.snapshot()?;
            let mut account_ids: std::collections::BTreeSet<String> =
                live.accounts.iter().map(|account| account.id.clone()).collect();
            account_ids.extend(live.pending_credential_removals.iter().cloned());
            // A locked key may still be waiting for an earlier reset to roll back.
            let older = crate::secrets::SetAside::outstanding(&data_dir)
                .map_err(|_| crate::errors::RESET_SECRETS_LOCKED.to_owned())?;
            let aside = set_service_secrets_aside(&data_dir, &account_ids)?;
            let pending = account_ids.clone();
            let saved = state.update(|data| {
                data.discarded_secret_folders.extend(older.iter().chain(&aside).map(crate::secrets::SetAside::name));
                channel_changed = crate::updates::Channel::effective(&data.config.update_channel)
                    != crate::updates::Channel::effective(&fresh.update_channel);
                data.config = fresh.clone();
                data.accounts.clear();
                data.instances.clear();
                data.pending_credential_removals = pending;
                data.update_highest_seen = None;
                data.update_highest_seen_beta = None;
                Ok(data.config.clone())
            });
            let saved = match saved {
                Ok(saved) => saved,
                Err(error) => {
                    if let Some(aside) = &aside {
                        aside.restore();
                    }
                    return Err(error);
                }
            };
            for folder in older.into_iter().chain(aside) {
                if folder.discard() {
                    discarded.push(folder.name());
                }
            }
            committed = Some(saved.clone());
            Ok((saved, account_ids))
        })
    };
    let Some(saved) = committed else {
        return result;
    };
    if channel_changed {
        updates.reset_channel(&saved.update_channel).await;
    }
    state.control.set_limit(saved.download_limit_kib);
    state.control.set_concurrency(saved.download_concurrency);
    if !discarded.is_empty() {
        // A failure only leaves the name of a folder that no longer exists.
        let _ = state.update(|data| {
            for name in discarded {
                data.discarded_secret_folders.remove(&name);
            }
            Ok(())
        });
    }
    let shared_for_clear = state.clone();
    let cleared = tokio::task::spawn_blocking(move || {
        let game_root = crate::storage::configured_game_root(Path::new(&old_game_dir)).ok();
        let stores = crate::part_store::startup_stores(&shared_for_clear.data_dir, game_root.as_deref());
        shared_for_clear.control.clear_all_history(&stores)
    })
    .await;
    if !matches!(cleared, Ok(Ok(_))) {
        // The reset stands; the tasks stay listed, where the user can clear them.
        eprintln!("[voxelight/reset] the download history could not be cleared");
    }
    // Clears the queued ids once their tokens are gone, and retries a token
    // the transaction could not delete.
    let recovered = auth.recover_credential_removals(state);
    if result.is_err() && recovered.is_err() {
        return Err(format!(
            "{}：无法删除账号凭据",
            crate::errors::RESET_CREDENTIALS_PENDING
        ));
    }
    // Only an empty folder is removed: a login that commits after the lock was
    // released keeps its token.
    let _ = std::fs::remove_dir(data_dir.join("secrets"));
    Ok(saved)
}

/// Moves every file of the secrets folder aside except the tokens of
/// `account_ids`, which the reset deletes after its commit. One file that
/// cannot be moved puts the others back and fails the reset.
pub(crate) fn set_service_secrets_aside(
    data_dir: &Path,
    account_ids: &std::collections::BTreeSet<String>,
) -> Result<Option<crate::secrets::SetAside>, String> {
    let tokens = account_ids
        .iter()
        .map(|id| crate::secrets::file_name(&format!("account:{id}")).into())
        .collect();
    crate::secrets::SetAside::take(data_dir, &tokens).map_err(|_| {
        format!("{}：部分加密凭据文件无法删除", crate::errors::RESET_SECRETS_LOCKED)
    })
}

#[tauri::command]
pub async fn reset_launcher_state(
    state: Shared<'_>,
    auth: State<'_, Arc<crate::auth::AuthService>>,
    servers: State<'_, Arc<crate::server_manager::ServerRegistry>>,
    mcp: State<'_, Arc<crate::assistant::McpService>>,
    updates: State<'_, Arc<crate::updates::UpdateService>>,
    request_id: Option<String>,
) -> AppResult<Config> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            reset_launcher_state_inner(&state, &auth, &servers, &mcp, &updates).await.map_err(expected)?;
            crate::assistant::profiles::list(&state).map_err(expected)?;
            Ok(state.snapshot()?.config.with_folder_availability())
        })
        .await
}
