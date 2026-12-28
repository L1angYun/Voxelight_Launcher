//! Finding and installing newer files, and going back to the old ones.

use crate::{
    downloads::CANCELLED,
    errors::{AppError, AppResult, expected},
    instance_guards::target_running,
    resource_catalog::{ResourceInstall, local_resource_without_metadata, resource_target},
    resource_history::batch,
    resource_transactions::{InstallTarget, WorkingFolder},
    resource_deletion::require_resource_stopped, resource_request::ResourceKind, state::LauncherState,
    version_context::resource_directory,
};
use serde::Serialize;
use std::{fs, path::{Path, PathBuf}, sync::Arc};

pub(crate) fn history_target(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
) -> Result<PathBuf, String> {
    resource_directory(&state.snapshot()?, version_id, instance_id, kind)
}

/// The update rows of one resource folder, from Modrinth and CurseForge.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUpdateCheck {
    pub updates: Vec<crate::resource_transactions::ResourceUpdate>,
    /// No CurseForge key is configured, so CurseForge files were not checked.
    pub curseforge_skipped: bool,
    /// Some CurseForge projects exhausted the file page limit.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub curseforge_incomplete: bool,
    /// CurseForge could not be checked. Any Modrinth rows are still available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_error: Option<String>,
    /// Modrinth could not be checked in full; CurseForge checked every file
    /// Modrinth did not identify.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modrinth_error: Option<String>,
}

/// A CurseForge failure keeps the Modrinth rows (reported beside them); a
/// cancel still ends the whole check.
pub(crate) fn curseforge_part(
    result: Result<(Vec<crate::resource_transactions::ResourceUpdate>, bool, bool), String>,
) -> AppResult<(Vec<crate::resource_transactions::ResourceUpdate>, bool, bool, Option<String>)> {
    match result {
        Ok((rows, skipped, incomplete)) => Ok((rows, skipped, incomplete, None)),
        Err(error) if error == CANCELLED => Err(expected(error)),
        Err(error) => Ok((Vec::new(), false, false, Some(error))),
    }
}

/// Counts the resource files the update check scans, including disabled ones.
pub(crate) fn count_resource_files(directory: &Path, kind: ResourceKind) -> usize {
    let Ok(entries) = fs::read_dir(directory) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| matches!(local_resource_without_metadata(entry.path(), kind), Ok(Some(_))))
        .count()
}

pub(crate) enum CheckOwner<'a> {
    Library,
    Assistant(Option<&'a crate::downloads::TurnReservations>),
}

pub(crate) fn check_target(version: &str, instance: Option<&str>) -> String {
    match instance {
        Some(id) => format!("instance:{id}"),
        None => format!("version:{version}"),
    }
}

#[tauri::command]
pub fn cancel_resource_checks(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) {
    state.control.cancel_resource_checks(&check_target(&version_id, instance_id.as_deref()));
}

#[tauri::command]
pub async fn check_resource_updates(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    request_id: Option<String>,
) -> AppResult<ResourceUpdateCheck> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            check_resource_updates_for_state(&state, version_id, instance_id, resource_type, CheckOwner::Library)
                .await
                .map(|(check, _)| check)
        })
        .await
}

/// The Library update check and Lumen's read-only tool share this path: the
/// same task registration, cancellation, Modrinth and CurseForge checks.
pub(crate) async fn check_resource_updates_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    owner: CheckOwner<'_>,
) -> AppResult<(ResourceUpdateCheck, usize)> {
    let kind = ResourceKind::parse(&resource_type)?;
    // Register all three kinds before they queue behind the same operation lock.
    let target = match owner {
        CheckOwner::Library => check_target(&version_id, instance_id.as_deref()),
        CheckOwner::Assistant(_) => "lumen".into(),
    };
    let task = state.control.enqueue("resource-check", &target, "检查资源更新")?;
    if let CheckOwner::Assistant(Some(turn)) = owner {
        turn.track(&state.control, &task, None);
    }
    let _operation = state.control.wait_for_turn(&state.operation, &task).await.map_err(expected)?;
    if !state.control.activate(&task) {
        state.control.cancel(&task);
        return Err(expected(CANCELLED));
    }
    let result: AppResult<(ResourceUpdateCheck, usize)> = state.control.during_cancellable_io(async {
        let target = resource_target(state, &version_id, instance_id.as_deref(), kind)?;
        let checked_files = count_resource_files(&target.directory, kind);
        let (mut updates, identified, modrinth_error) = crate::resource_transactions::updates(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
        )
        .await
        .map_err(expected)?;
        // Modrinth wins: a file it identified never gets a CurseForge row.
        let curseforge = crate::curseforge_updates::curseforge_updates(
            state,
            &target.directory,
            &target.minecraft,
            target.loader.as_deref(),
            kind,
            &resource_type,
            &identified,
        )
        .await;
        // A cancel is never reported as a finished check, whatever CurseForge answered.
        state.control.checkpoint().await.map_err(expected)?;
        let (curseforge, curseforge_skipped, curseforge_incomplete, curseforge_error) = curseforge_part(curseforge)?;
        updates.extend(curseforge);
        Ok((ResourceUpdateCheck { updates, curseforge_skipped, curseforge_incomplete, curseforge_error, modrinth_error }, checked_files))
    }).await.unwrap_or_else(|error| Err(expected(error)));
    state.control.finish(&task, result.as_ref().err().map(|error| error.code.as_str()));
    result
}

#[tauri::command]
pub async fn update_resource(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
    new_version_id: String,
    source: Option<String>,
    new_file_id: Option<u64>,
    request_id: Option<String>,
) -> AppResult<ResourceInstall> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            update_resource_for_state(
                state.inner(),
                version_id,
                instance_id,
                resource_type,
                file_name,
                new_version_id,
                source,
                new_file_id,
            )
            .await
        })
        .await
}

/// The Library update command and Lumen's Controlled write tool share this
/// path, including the stopped-instance check, task registration and history.
pub(crate) async fn update_resource_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    file_name: String,
    new_version_id: String,
    source: Option<String>,
    new_file_id: Option<u64>,
) -> AppResult<ResourceInstall> {
    let kind = ResourceKind::parse(&resource_type)?;
    let _operation = state.operation.lock().await;
    require_resource_stopped(state, &version_id, instance_id.as_deref())?;
    let task = state
        .control
        .begin("resource-update", &file_name, "更新资源及必需前置")?;
    let request = UpdateRequest { resource_type, file_name, new_version_id, source, new_file_id };
    let result = update_file(state, &version_id, instance_id.as_deref(), kind, &request, None).await;
    state.control.finish(
        &task,
        result
            .as_ref()
            .err()
            .map(|error| error.detail.as_deref().unwrap_or(&error.code)),
    );
    result
}

async fn update_file(
    state: &Arc<LauncherState>, version_id: &str, instance_id: Option<&str>, kind: ResourceKind,
    request: &UpdateRequest, staged: Option<InstallTarget<'_>>,
) -> AppResult<ResourceInstall> {
    let target = resource_target(state, version_id, instance_id, kind)?;
    let live_game = staged.as_ref().and_then(|_| target.directory.parent());
    let directory = match staged {
        Some(working) => working,
        None => target.directory.as_path().into(),
    };
    match request.source.as_deref() {
        None | Some("modrinth") => crate::resource_transactions::update_one(
            state, directory, &target.minecraft, target.loader.as_deref(), kind,
            &request.file_name, &request.new_version_id,
        ).await.map_err(expected),
        Some("curseforge") => crate::curseforge_updates::update_one(
            state, directory, &target.minecraft, target.loader.as_deref(), target.detected_loader.as_deref(),
            kind, &request.resource_type, &request.file_name,
            request.new_file_id.ok_or_else(|| expected("CurseForge 文件标识无效"))?,
            live_game,
        ).await,
        Some(_) => Err(expected("资源来源无效")),
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateRequest {
    resource_type: String,
    file_name: String,
    new_version_id: String,
    source: Option<String>,
    new_file_id: Option<u64>,
}

#[derive(Clone, Serialize, Default)]
pub struct UpdateResult {
    #[serde(rename = "cleanupPending")]
    pub cleanup_pending: bool,
    pub failed: Vec<usize>,
    pub failure: Option<AppError>,
}

#[tauri::command]
pub async fn update_resources(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    updates: Vec<UpdateRequest>,
    request_id: Option<String>,
) -> AppResult<UpdateResult> {
    state.request_ledger.once(request_id.as_deref(),
        update_resources_for_state(&state, version_id, instance_id, updates),
    ).await
}

pub(crate) async fn update_resources_for_state(
    state: &Arc<LauncherState>,
    version_id: String,
    instance_id: Option<String>,
    updates: Vec<UpdateRequest>,
) -> AppResult<UpdateResult> {
    let operation = state.operation.clone().lock_owned().await;
    require_resource_stopped(state, &version_id, instance_id.as_deref())?;
    if updates.is_empty() {
        return Err("Empty resource update".into());
    }
    let game = crate::version_context::resource_game(&state.snapshot()?, &version_id, instance_id.as_deref())?;
    let total = updates.len();
    let task = state.control.begin("resource-update", &format!("batch:{total}"), "更新资源及必需前置")?;
    let owner = state.private_game_work(operation, &game);
    let result = stage_updates(state, &task, &version_id, instance_id.as_deref(), &game, updates, &owner).await;
    let failure = match &result {
        Ok(done) => done.failure.as_ref(),
        Err(error) => Some(error),
    };
    let target = result.as_ref().ok().map(|outcome| format!("batch:{total}:{}", outcome.failed.len()));
    state.control.finish_with_target(&task, failure.map(|error| error.detail.as_deref().unwrap_or(&error.code)), target);
    result
}

async fn prepare_folder(
    state: &Arc<LauncherState>, game: &Path, work: &Path, kind: ResourceKind,
) -> AppResult<WorkingFolder> {
    let from = crate::storage::safe_join(game, kind.folder())?;
    crate::resource_transactions::require_no_pending(&from)?;
    let control = state.clone();
    let target = work.join(kind.folder());
    // A failed copy must not look like an installed dependency inventory.
    let scratch = work.join(format!("copy-{}", kind.folder()));
    tokio::task::spawn_blocking(move || {
        let files = crate::file_inventory::collect_files_controlled(&from, Some(&control))?;
        crate::file_inventory::copy_snapshot_controlled(&from, &scratch, &files, Some(&control))?;
        fs::rename(scratch, target).map_err(|error| error.to_string())?;
        Ok::<_, String>(WorkingFolder::new(files))
    }).await.map_err(|error| error.to_string())?.map_err(|error| {
        if error == CANCELLED { expected(error) } else { AppError::new("resource.unavailable").with_detail(error) }
    })
}

/// Providers inspect earlier successes, including dependencies, in a private
/// copy. Each attempt can fail independently. No live file moves until the
/// successful changes have one durable record and their originals still match.
async fn stage_updates(
    state: &Arc<LauncherState>, task: &str, version: &str, instance: Option<&str>, game: &Path, updates: Vec<UpdateRequest>,
    owner: &Arc<crate::state::PrivateGameWork>,
) -> AppResult<UpdateResult> {
    use crate::resource_history::{self, batch};
    let root = batch::batch_root(game)?;
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let _held = resource_history::hold(&root)?;
    batch::require_idle(game)?;
    let mut batch = batch::Batch::new(uuid::Uuid::new_v4().to_string());
    let mut stage = crate::staging::StagingDirectory::create(root.join(&batch.id))?;
    let transaction = stage.path().to_owned();
    batch.save(&transaction)?;
    let work = transaction.join("work");
    let mut prepared = std::collections::BTreeMap::new();
    let mut verified = std::collections::BTreeMap::new();
    let mut failures = Vec::new();
    for (index, item) in updates.iter().enumerate() {
        let kind = ResourceKind::parse(&item.resource_type)?;
        let folder = kind.folder();
        let directory = work.join(folder);
        if let std::collections::btree_map::Entry::Vacant(slot) = prepared.entry(folder) {
            slot.insert(prepare_folder(state, game, &work, kind).await);
        }
        let working = match prepared.get_mut(folder).ok_or(crate::errors::RESOURCE_PLAN_CHANGED)? {
            Ok(working) => working,
            Err(error) => {
                state.control.checkpoint().await?;
                failures.push((index, error.clone()));
                continue;
            }
        };
        let target = InstallTarget::private(&directory, working);
        match update_file(state, version, instance, kind, item, Some(target)).await {
            Ok(install) => {
                if install.update_id.is_some() {
                    if !working.record(&directory, |projects, before, after| {
                        batch.record(folder, &item.file_name, &install.name, projects,
                            install.batch_plan, install.kept_files, before, after)
                    })? {
                        failures.push((index, expected(crate::errors::RESOURCE_PLAN_CHANGED)));
                        continue;
                    }
                    if let Some(owner) = batch.items.len().checked_sub(1) {
                        verified.extend(install.verified_updates.into_iter().map(|(file, id, label)| {
                            ((folder, file, id), (owner, label))
                        }));
                    }
                }
            }
            Err(error) => {
                state.control.checkpoint().await?;
                working.discard(&directory)?;
                failures.push((index, error));
            }
        }
    }
    let mut result = UpdateResult::default();
    for (index, error) in failures {
        let item = &updates[index];
        let folder = ResourceKind::parse(&item.resource_type)?.folder();
        if matches!(item.source.as_deref(), None | Some("modrinth")) {
            if let Some((owner, label)) = verified.get(&(folder, item.file_name.clone(), item.new_version_id.clone())) {
                batch.include_selection(*owner, format!("{folder}/{}", item.file_name), label);
                continue;
            }
        }
        result.failed.push(index);
        result.failure.get_or_insert(error);
    }
    if !batch.items.is_empty() {
        state.control.checkpoint().await?;
        // Hashing complete folders must not block the async runtime. Keep
        // both reservations through the durable transaction, even if the
        // caller goes away while this worker is publishing.
        let operation = owner.clone();
        let state = state.clone();
        let task = task.to_owned();
        let game = game.to_owned();
        let version = version.to_owned();
        let instance = instance.map(str::to_owned);
        let checkpoint = state.control.blocking_checkpoint();
        let cancel = state.control.task_cancellation();
        result.cleanup_pending = tokio::task::spawn_blocking(move || -> AppResult<bool> {
            let (_operation, _history) = (operation, _held);
            batch.prepare(&transaction, &checkpoint)?;
            loop {
                checkpoint()?;
                let mut paused = false;
                let publication = batch.publish(
                    &game, &transaction, crate::resource_transactions::require_no_pending, &|| cancel.check(),
                    || {
                        if crate::version_context::resource_game(&state.snapshot()?, &version, instance.as_deref())? != game {
                            return Err(crate::errors::RESOURCE_PLAN_CHANGED.into());
                        }
                        require_resource_stopped(&state, &version, instance.as_deref())?;
                        state.control.claim_start(&task, &mut paused)?;
                        stage.preserve();
                        Ok(())
                    },
                );
                if !paused {
                    publication?;
                    break;
                }
            }
            let pending = batch.cleanup_pending(&game);
            resource_history::tidy_batches(&game);
            Ok(pending)
        }).await.map_err(|error| error.to_string())??;
    }
    Ok(result)
}

#[tauri::command]
pub async fn list_resource_update_history(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
) -> Result<Vec<crate::resource_transactions::ResourceHistory>, String> {
    let kind = ResourceKind::parse(&resource_type)?;
    history_for_state(&state, version_id, instance_id, kind).await
}

pub(crate) async fn history_for_state(
    state: &Arc<LauncherState>, version_id: String, instance_id: Option<String>, kind: ResourceKind,
) -> Result<Vec<crate::resource_transactions::ResourceHistory>, String> {
    let operation = state.local_game_operation(|| {
        crate::version_context::resource_game(&state.snapshot()?, &version_id, instance_id.as_deref())
    }).await;
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _guard = operation;
        history_for_target(&state, &version_id, instance_id.as_deref(), kind)
    }).await.map_err(|error| error.to_string())?
}

// Older versions allowed a switch to Shared with a single update still
// parked. Keep its ID distinct from history in the active game directory.
const ISOLATED_RECOVERY: &str = "isolated/";

fn inactive_version_directory(
    data: &crate::models::Persisted, version_id: &str, instance_id: Option<&str>, kind: ResourceKind,
) -> Result<Option<PathBuf>, String> {
    let Some(instance) = crate::instance_paths::target_instance(data, version_id, instance_id)? else {
        return Ok(None);
    };
    if !instance.is_version_folder() || instance.isolated || instance.version_id != version_id {
        return Ok(None);
    }
    let owner = if instance.game_folder.is_empty() { &data.config.game_directory } else { &instance.game_folder };
    let root = crate::storage::configured_game_root(Path::new(owner))?;
    let version = crate::storage::safe_join(&root, &format!("versions/{}", instance.version_id))?;
    crate::storage::safe_join(&version, kind.folder()).map(Some)
}

pub(crate) fn history_for_target(
    state: &LauncherState, version_id: &str, instance_id: Option<&str>, kind: ResourceKind,
) -> Result<Vec<crate::resource_transactions::ResourceHistory>, String> {
    let data = state.snapshot()?;
    let directory = resource_directory(&data, version_id, instance_id, kind)?;
    let mut rows = crate::resource_transactions::history(&directory)?;
    if let Some(inactive) = inactive_version_directory(&data, version_id, instance_id, kind)? {
        for mut row in crate::resource_transactions::read_history(&inactive, false)? {
            if row.can_recover {
                row.update_id.insert_str(0, ISOLATED_RECOVERY);
                rows.push(row);
            }
        }
        rows.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    }
    Ok(rows)
}

#[tauri::command]
pub async fn rollback_resource_update(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    update_id: String,
    item_index: Option<usize>,
    request_id: Option<String>,
) -> AppResult<crate::resource_transactions::RollbackResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            require_resource_stopped(&state, &version_id, instance_id.as_deref())?;
            let directory = history_target(&state, &version_id, instance_id.as_deref(), kind)?;
            if let Some(id) = update_id.strip_prefix(batch::PREFIX) {
                let game = directory.parent().ok_or("Invalid game folder")?;
                crate::resource_transactions::require_no_resource_transaction(game)?;
                let batch = batch::rollback(game, id, item_index)?;
                return Ok(batch_result(batch));
            }
            if item_index.is_some() { return Err(expected("Invalid history item")); }
            crate::resource_transactions::rollback(&directory, &update_id).map_err(expected)
        })
        .await
}

/// Gives the space of finished updates back. Interrupted ones stay, since they may still need recovering.
#[tauri::command]
pub async fn clear_resource_update_history(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    request_id: Option<String>,
) -> AppResult<crate::resource_history::ClearedHistory> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            // An unfinished restore checks the folder against its record, history included.
            require_resource_stopped(&state, &version_id, instance_id.as_deref())?;
            let directory = history_target(&state, &version_id, instance_id.as_deref(), kind)?;
            tokio::task::spawn_blocking(move || crate::resource_history::clear(&directory))
                .await
                .map_err(|error| expected(error.to_string()))?
                .map_err(expected)
        })
        .await
}

pub(crate) fn recover_resource_update_inner(
    state: &LauncherState,
    version_id: &str,
    instance_id: Option<&str>,
    kind: ResourceKind,
    update_id: &str,
    running: &[crate::running_games::RunningGame],
) -> AppResult<crate::resource_transactions::RollbackResult> {
    let data = state.snapshot()?;
    let directory = resource_directory(&data, version_id, instance_id, kind)?;
    if target_running(&data, version_id, instance_id, running) {
        return Err(AppError::new(crate::errors::RESOURCE_RECOVERY_RUNNING)
            .with_detail("此目标的游戏仍在运行，请先退出游戏再恢复资源。"));
    }
    if let Some(instance) = crate::instance_paths::target_instance(&data, version_id, instance_id)? {
        crate::instance_guards::require_no_pending_restore(state, &instance.id)?;
    } else {
        crate::instance_guards::require_version_available(state, Path::new(&data.config.game_directory), version_id)?;
    }
    if let Some(id) = update_id.strip_prefix(batch::PREFIX) {
        return batch::recover(directory.parent().ok_or("Invalid game folder")?, id).map(batch_result);
    }
    if let Some(id) = update_id.strip_prefix(ISOLATED_RECOVERY) {
        let inactive = inactive_version_directory(&data, version_id, instance_id, kind)?
            .ok_or(crate::errors::RESOURCE_RECOVERY_CONFLICT)?;
        let game = crate::storage::canonical_game_directory(inactive.parent().ok_or("Invalid game folder")?)?;
        if running.iter().any(|item| crate::storage::same_canonical_directory(&game, Path::new(&item.game_directory))) {
            return Err(AppError::new(crate::errors::RESOURCE_RECOVERY_RUNNING));
        }
        let mut result = crate::resource_transactions::recover_one(&inactive, id)?;
        result.update_id = update_id.to_owned();
        return Ok(result);
    }
    crate::resource_transactions::recover_one(&directory, update_id)
}

fn batch_result(batch: batch::Batch) -> crate::resource_transactions::RollbackResult {
    crate::resource_transactions::RollbackResult {
        update_id: format!("{}{}", batch::PREFIX, batch.id),
        restored_files: batch.restored_files(),
        status: batch.status,
    }
}

#[tauri::command]
pub async fn recover_resource_update(
    state: tauri::State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    resource_type: String,
    update_id: String,
    request_id: Option<String>,
) -> AppResult<crate::resource_transactions::RollbackResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let kind = ResourceKind::parse(&resource_type)?;
            let _operation = state.operation.lock().await;
            let running = state.games.snapshot()?;
            recover_resource_update_inner(
                &state,
                &version_id,
                instance_id.as_deref(),
                kind,
                &update_id,
                &running,
            )
        })
        .await
}
