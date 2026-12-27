//! Turning a managed instance into a folder of its own, step by step with a journal.

use crate::{
    errors::{AppResult, PROFILE_CONFLICT_PREFIX},
    file_inventory::{is_runtime_scratch, runtime_directory_name},
    instance_backups::write_backup,
    instance_guards::{ConversionJournal, conversion_folder, conversion_folder_matches, conversion_journal_path, instance, normalized_folder_identity, read_conversion_journal, require_no_pending_restore, require_version_available},
    instance_profiles::resolve_instance_game_version,
    instance_records::{profile_is_owned, remember_owned_profile},
    models::{Instance, Persisted},
    state::LauncherState,
    storage::{checked_absolute, safe_join, sha256, sha256_bytes, validate_id},
};
use serde_json::Value;
use std::{fs, io::Write, path::{Path, PathBuf}, sync::Arc};
use tauri::State;

/// Names inside a version folder that mean the user (or another launcher)
/// already keeps game data there. This is the PCL/HMCL isolation marker.
pub(crate) const VERSION_DATA_DIRECTORIES: [&str; 4] = ["saves", "mods", "config", "resourcepacks"];
pub(crate) const VERSION_DATA_FILES: [&str; 1] = ["options.txt"];

pub(crate) fn write_conversion_journal(state: &LauncherState, journal: &ConversionJournal) -> Result<(), String> {
    let path = conversion_journal_path(state, &journal.instance_id)?;
    let bytes = serde_json::to_vec_pretty(journal).map_err(|error| error.to_string())?;
    let temporary = path.with_extension(format!("json-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temporary)
        .map_err(|error| format!("无法写入实例转换记录：{error}"))?;
    let written = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(format!("无法写入实例转换记录：{}", written.unwrap_err()));
    }
    if let Err(error) = fs::rename(&temporary, &path) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("无法保存实例转换记录：{error}"));
    }
    Ok(())
}

pub(crate) fn clear_conversion_journal(state: &LauncherState, instance_id: &str) -> Result<(), String> {
    match fs::remove_file(conversion_journal_path(state, instance_id)?) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("无法清理实例转换记录：{error}")),
    }
}

/// Move every entry that is not launcher runtime scratch into the new version
/// folder. Re-running is safe: entries already moved are simply gone, and a
/// directory left half-moved by a crash is merged.
pub(crate) fn move_conversion_data(source: &Path, target: &Path) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(|error| format!("无法读取实例目录：{error}"))? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        let relative = name.to_string_lossy();
        let destination = safe_join(target, &relative)?;
        if is_runtime_scratch(&entry.path()) && checked_absolute(&entry.path())?.is_dir() {
            for child in fs::read_dir(entry.path()).map_err(|error| error.to_string())? {
                let child = child.map_err(|error| error.to_string())?;
                let path = checked_absolute(&child.path())?;
                if path.is_dir() && runtime_directory_name(&path) {
                    let _ = fs::remove_dir_all(&path);
                    continue;
                }
                fs::create_dir_all(&destination).map_err(|error| error.to_string())?;
                let to = safe_join(&destination, &child.file_name().to_string_lossy())?;
                move_conversion_entry(&path, &to)?;
            }
            let _ = fs::remove_dir(entry.path());
            continue;
        }
        move_conversion_entry(&entry.path(), &destination).map_err(|error| {
            format!(
                "无法移动实例文件 {}：{error}",
                relative
            )
        })?;
    }
    Ok(())
}

pub(crate) fn move_conversion_entry(source: &Path, destination: &Path) -> Result<(), String> {
    if !destination.exists() {
        return fs::rename(source, destination).map_err(|error| error.to_string());
    }
    if destination.is_dir() && source.is_dir() {
        for entry in fs::read_dir(source).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let relative = entry.file_name().to_string_lossy().into_owned();
            let child = safe_join(destination, &relative)?;
            move_conversion_entry(&entry.path(), &child)?;
        }
        let _ = fs::remove_dir(source);
        return Ok(());
    }
    Err(format!("目标中已存在同名文件：{}", destination.display()))
}

pub(crate) fn conversion_target_name(
    root: &Path,
    current: &Instance,
    game_version: &str,
    requested: Option<&str>,
) -> Result<String, String> {
    if let Some(name) = requested.filter(|name| !name.trim().is_empty()) {
        let name = crate::storage::validate_version_folder_name(name)?;
        if crate::instance_profiles::folder_name_taken(root, &name) {
            return Err("实例文件夹名已存在，请换一个名称".into());
        }
        return Ok(name);
    }
    let display = current.name.trim();
    if let Ok(name) = crate::storage::validate_version_folder_name(display) {
        return Ok(crate::instance_profiles::unique_version_folder_name(root, &name, ""));
    }
    Ok(crate::instance_profiles::default_instance_name(
        root,
        game_version,
        &current.loader,
    ))
}

/// The game folder a journal's target belongs to. `target` is authoritative:
/// recovery must never rebuild it from whichever folder is active now.
pub(crate) fn conversion_target_root(journal: &ConversionJournal) -> Result<PathBuf, String> {
    let target = checked_absolute(Path::new(&journal.target))?;
    let versions = target.parent().ok_or("实例转换目标无效")?;
    if !versions
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("versions"))
    {
        return Err("实例转换目标不在 versions 文件夹中".into());
    }
    let root = versions.parent().ok_or("实例转换目标无效")?;
    let expected = safe_join(root, &format!("versions/{}", journal.name))?;
    if normalized_folder_identity(&expected.to_string_lossy())
        != normalized_folder_identity(&target.to_string_lossy())
    {
        return Err("实例转换目标与记录不一致".into());
    }
    Ok(root.to_path_buf())
}

pub(crate) fn conversion_target(journal: &ConversionJournal) -> Result<PathBuf, String> {
    conversion_target_root(journal)?;
    checked_absolute(Path::new(&journal.target))
}

/// The configured spelling of the folder that owns `root`, exactly as it is
/// saved in `gameFolders`. A record must use that string, not the resolved
/// canonical path, or the next scan cannot match it.
pub(crate) fn configured_folder_for_root(config: &crate::models::Config, root: &Path) -> String {
    let identity = normalized_folder_identity(&root.to_string_lossy());
    for folder in config.game_folder_roots() {
        if let Ok(configured) = crate::storage::configured_game_root(Path::new(&folder)) {
            if normalized_folder_identity(&configured.to_string_lossy()) == identity {
                return folder;
            }
        }
    }
    crate::storage::display_profile_path(root)
}

/// The folder spelling a converted record carries. The journal's own spelling
/// wins when it still names the target's root; otherwise the target is
/// authoritative and the configured folder that resolves to it is used. Either
/// way recovery finishes instead of failing on every start.
pub(crate) fn conversion_journal_root(state: &LauncherState, journal: &ConversionJournal) -> Result<String, String> {
    let target_root = conversion_target_root(journal)?;
    if conversion_folder_matches(&journal.game_folder, &target_root) {
        return Ok(journal.game_folder.trim().to_owned());
    }
    let config = state.snapshot()?.config;
    Ok(configured_folder_for_root(&config, &target_root))
}

/// The target of an unvalidated journal still holds nothing but the profile
/// this launcher wrote (and possibly its jar): no game data was moved yet.
pub(crate) fn conversion_nothing_moved(state: &LauncherState, journal: &ConversionJournal) -> Result<bool, String> {
    let target = conversion_target(journal)?;
    if !target.is_dir() || !checked_absolute(Path::new(&journal.source))?.is_dir() {
        return Ok(false);
    }
    let profile = conversion_profile_path(journal, &target)?;
    if !profile_is_owned(&state.snapshot()?, &profile) {
        return Ok(false);
    }
    let allowed = [
        format!("{}.json", journal.name),
        format!("{}.jar", journal.name),
    ];
    for entry in fs::read_dir(&target).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !allowed.iter().any(|value| value.eq_ignore_ascii_case(&name)) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Other version records for the conversion's target folder. A scan that ran
/// while the folder existed registers it as an instance of its own; the
/// converted record is the one record for that folder.
pub(crate) fn drop_conversion_placeholders(data: &mut Persisted, journal: &ConversionJournal, root: &Path) {
    data.instances.retain(|record| {
        record.id == journal.instance_id
            || !record.is_version_folder()
            || !record.version_id.eq_ignore_ascii_case(&journal.name)
            || !conversion_folder_matches(&record.game_folder, root)
    });
}

/// A converted record must stay visible: its folder joins the configured list
/// when the journal's own spelling is no longer there.
pub(crate) fn list_game_folder(config: &mut crate::models::Config, folder: &str) {
    if config
        .game_folder_roots()
        .iter()
        .any(|configured| crate::models::same_game_folder_path(configured, folder))
    {
        return;
    }
    config.game_folders.push(crate::models::GameFolder {
        path: folder.to_owned(),
        label: String::new(),
        active: false,
        ..Default::default()
    });
    config.normalize_game_folders();
}

pub(crate) fn conversion_profile_path(journal: &ConversionJournal, target: &Path) -> Result<PathBuf, String> {
    safe_join(target, &format!("{}.json", journal.name))
}

/// Only the profile can be verified, even for legacy journals. Leave any
/// other contents untouched and retain the journal for explicit recovery.
pub(crate) fn rollback_prepared_conversion(
    state: &LauncherState,
    journal: &ConversionJournal,
) -> Result<(), String> {
    let target = conversion_target(journal)?;
    if target.try_exists().map_err(|error| error.to_string())? {
        if !target.is_dir() {
            return Err("实例转换目标已存在且不是文件夹，已保留原内容".into());
        }
        let profile = conversion_profile_path(journal, &target)?;
        let owned = match &journal.profile_sha256 {
            Some(expected) => sha256(&profile).is_ok_and(|hash| hash == *expected),
            None => profile_is_owned(&state.snapshot()?, &profile),
        };
        let entries = fs::read_dir(&target)
            .map_err(|error| error.to_string())?
            .count();
        if !owned && entries > 0 {
            return Err(format!(
                "{PROFILE_CONFLICT_PREFIX}{}",
                profile.display()
            ));
        }
        // A crash between creating the folder and writing its profile leaves an
        // empty folder we just made. Anything else must be provably ours.
        if owned {
            if entries != 1 {
                return Err("实例转换目标含有非启动器创建的文件，已保留原文件夹".into());
            }
            fs::remove_file(&profile).map_err(|error| format!("无法回滚实例转换：{error}"))?;
        }
        fs::remove_dir(&target).map_err(|error| format!("无法回滚实例转换：{error}"))?;
        // The folder is gone: a record a scan made for it goes too.
        let root = conversion_target_root(journal)?;
        state.update(|data| {
            drop_conversion_placeholders(data, journal, &root);
            Ok(())
        })?;
    }
    clear_conversion_journal(state, &journal.instance_id)
}

/// Finish or resume one conversion described by its journal. Idempotent.
pub(crate) fn apply_conversion_journal(
    state: &LauncherState,
    journal: &ConversionJournal,
) -> Result<Instance, String> {
    let current = instance(&state.snapshot()?, &journal.instance_id)?;
    if current.is_version_folder() {
        if current.version_id == journal.name
            && conversion_folder_matches(&current.game_folder, &conversion_target_root(journal)?)
        {
            // The state write may have succeeded just before the journal was cleared.
            clear_conversion_journal(state, &journal.instance_id)?;
            return Ok(current);
        }
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    if !conversion_folder_matches(&current.game_directory, Path::new(&journal.source)) {
        return Err(crate::errors::STORAGE_STATE_CHANGED.into());
    }
    state.games.require_directory_stopped(Path::new(&journal.source), Some(&current.id), false)?;
    state.games.require_directory_stopped(&conversion_target(journal)?, None, false)?;
    // "prepared" means the profile may not be complete: roll it back instead of
    // treating a folder without `<name>.json` as a finished conversion.
    if journal.phase == "prepared" {
        rollback_prepared_conversion(state, journal)?;
        return instance(&state.snapshot()?, &journal.instance_id)
            .map_err(|_| "实例不存在，请刷新实例列表".to_owned());
    }
    if journal.phase != "moving" {
        return Err(format!("未知的实例转换阶段：{}", journal.phase));
    }
    if !journal.validated && conversion_nothing_moved(state, journal)? {
        // An earlier version journaled this conversion and then refused its
        // own (junctioned) game folder before moving anything, on every
        // start. Nothing was moved, so undo it exactly like a prepared
        // conversion; the instance stays as it was and can be converted again.
        rollback_prepared_conversion(state, journal)?;
        return instance(&state.snapshot()?, &journal.instance_id)
            .map_err(|_| "实例不存在，请刷新实例列表".to_owned());
    }
    let target = conversion_target(journal)?;
    if !target.is_dir() {
        return Err("实例转换目标文件夹已不存在，已保留转换记录".into());
    }
    let profile = conversion_profile_path(journal, &target)?;
    if !profile_is_owned(&state.snapshot()?, &profile) {
        return Err(format!(
            "{PROFILE_CONFLICT_PREFIX}{}",
            profile.display()
        ));
    }
    let game_folder = conversion_journal_root(state, journal)?;
    let target_root = conversion_target_root(journal)?;
    let source = checked_absolute(Path::new(&journal.source))?;
    if source.exists() {
        move_conversion_data(&source, &target)?;
        let _ = fs::remove_dir(&source);
    }
    let updated = state.update(|data| {
        list_game_folder(&mut data.config, &game_folder);
        drop_conversion_placeholders(data, journal, &target_root);
        let record = data
            .instances
            .iter_mut()
            .find(|item| item.id == journal.instance_id)
            .ok_or_else(|| "实例不存在，请刷新实例列表".to_owned())?;
        record.kind = "version".into();
        record.game_folder = game_folder;
        record.version_id = journal.name.clone();
        if record.name.trim().is_empty() {
            record.name = journal.name.clone();
        }
        record.game_directory = crate::storage::display_profile_path(&target);
        if let Some(directory) = data.session_files.get_mut(&record.id)
            .and_then(|session| session.directory.as_mut())
        {
            if crate::models::same_game_folder_path(directory, &journal.source) {
                directory.clone_from(&record.game_directory);
            }
        }
        record.isolated = true;
        record.loader = journal.loader.clone();
        record.loader_version = journal.loader_version.clone();
        record.hidden = false;
        record.folder_missing_since = None;
        record.issue = None;
        Ok(record.clone())
    })?;
    clear_conversion_journal(state, &journal.instance_id)?;
    Ok(updated)
}

pub(crate) fn recover_conversion_inner(
    state: &LauncherState,
    instance_id: &str,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    let journal = read_conversion_journal(state, instance_id)?
        .ok_or_else(|| "没有待恢复的实例转换".to_owned())?;
    apply_conversion_journal(state, &journal)
}

#[tauri::command]
pub fn recover_instance_conversion(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
) -> AppResult<Instance> {
    recover_conversion_inner(&state, &instance_id).map_err(crate::errors::expected)
}

/// Recover conversions interrupted by a crash. Called before the version scan
/// so a half-converted folder is either completed or keeps its journal.
pub(crate) fn recover_pending_conversions(state: &LauncherState) {
    let Ok(folder) = conversion_folder(state) else {
        return;
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        if validate_id(id).is_err() {
            continue;
        }
        let _ = recover_conversion_inner(state, id);
    }
}

/// Convert a launcher-managed `<root>/instances/<uuid>` into a standard
/// version folder. A backup is written first and every step is journaled.
pub(crate) fn convert_managed_instance_inner(
    state: &LauncherState,
    instance_id: &str,
    requested_name: Option<&str>,
) -> Result<Instance, String> {
    convert_managed_instance_using(state, instance_id, requested_name, crate::instance_profiles::write_instance_profile_bytes)
}

pub(crate) fn convert_managed_instance_using(
    state: &LauncherState,
    instance_id: &str,
    requested_name: Option<&str>,
    write_profile: impl FnOnce(&Path, &str, &[u8]) -> Result<(), String>,
) -> Result<Instance, String> {
    let _guard = state
        .operation
        .try_lock()
        .map_err(|_| "已有安装或启动准备任务运行，请等待完成".to_owned())?;
    if let Some(journal) = read_conversion_journal(state, instance_id)? {
        let recovered = apply_conversion_journal(state, &journal)?;
        if recovered.is_version_folder() {
            return Ok(recovered);
        }
    }
    let data = state.snapshot()?;
    let current = instance(&data, instance_id)?;
    if current.is_version_folder() {
        return Err("此实例已经是标准版本文件夹，无需转换".into());
    }
    require_no_pending_restore(state, instance_id)?;
    let root = crate::storage::configured_game_root(Path::new(&data.config.game_directory))?;
    // A record may spell its folder through the configured, junctioned or
    // symlinked game folder. game_directory rebases it onto the canonical
    // root, so only that root follows a link, never a folder below it.
    let source = crate::instance_paths::game_directory(&data.config, &current.version_id, Some(&current))?;
    // Only launcher-managed folders are converted automatically.
    let instances_dir = crate::storage::canonical_game_directory(&safe_join(&root, "instances")?)?;
    let identity = crate::storage::canonical_game_directory(&source)?;
    let relative = crate::storage::directory_tail(&identity, &instances_dir)
        .ok_or_else(|| crate::errors::INSTANCE_CONVERT_UNSUPPORTED.to_owned())?;
    let mut parts = relative.components();
    if !matches!(parts.next(), Some(std::path::Component::Normal(_))) || parts.next().is_some() {
        return Err(crate::errors::INSTANCE_CONVERT_UNSUPPORTED.to_owned());
    }
    state
        .games
        .require_directory_stopped(&source, Some(instance_id), false)?;
    let game_version = resolve_instance_game_version(state, &current)?;
    let name = conversion_target_name(&root, &current, &game_version, requested_name)?;
    crate::instance_profiles::require_non_official_folder_name(state, &data.config, &name)?;
    require_version_available(state, &root, &name)?;
    let target = safe_join(&root, &format!("versions/{name}"))?;
    if target.exists() {
        return Err("实例文件夹名已存在，请换一个名称".into());
    }
    // The profile and client names belong to the destination version.
    let stem = name.to_lowercase();
    let profile = format!("{stem}.json");
    let jar = format!("{stem}.jar");
    for entry in fs::read_dir(&source).map_err(|error| error.to_string())? {
        let file = entry.map_err(|error| error.to_string())?.file_name();
        let file = file.to_string_lossy();
        let lower = file.to_lowercase();
        if lower == profile || lower == jar || crate::instance_profiles::profile_backup_token(&lower, &stem).is_some() {
            return Err(format!("{}{file}", crate::errors::CONVERSION_CONFLICT_PREFIX));
        }
    }
    let private_jar = format!(".voxelight-client/{name}.jar");
    if safe_join(&source, &private_jar)?.try_exists().map_err(|e| e.to_string())? {
        return Err(format!("{}{private_jar}", crate::errors::CONVERSION_CONFLICT_PREFIX));
    }
    // 0. Check everything recovery will rely on before anything is written or
    //    journaled: the target must lie in this root's versions folder and the
    //    recorded folder spelling must name the same root (a junctioned or
    //    symlinked game folder does).
    let game_folder = configured_folder_for_root(&data.config, &root);
    let target_text = target.to_string_lossy().into_owned();
    {
        let probe = ConversionJournal {
            instance_id: current.id.clone(),
            source: source.to_string_lossy().into_owned(),
            target: target_text.clone(),
            name: name.clone(),
            game_version: game_version.clone(),
            installed_id: current.version_id.clone(),
            loader: String::new(),
            loader_version: String::new(),
            phase: "prepared".into(),
            backup_id: String::new(),
            game_folder: game_folder.clone(),
            validated: true,
            profile_sha256: None,
        };
        let target_root = conversion_target_root(&probe)?;
        conversion_target(&probe)?;
        if !conversion_folder_matches(&game_folder, &target_root) {
            return Err(crate::errors::INSTANCE_CONVERT_UNSUPPORTED.into());
        }
    }
    // 1. Back up first. A failed backup stops the conversion before any move.
    let backup = write_backup(state, &current, false, &|_| None)?;
    let loader = if current.loader.is_empty() { "vanilla" } else { &current.loader };
    // Keep every parent of a custom base without adding a level to the chain.
    let profile = if crate::version_context::version_context_for(state, &root, &current.version_id)
        .is_ok_and(|(folder, _)| folder != game_version && folder != current.version_id)
    {
        let id = &current.version_id;
        let path = safe_join(&root, &format!("versions/{id}/{id}.json"))?;
        let child = crate::sources::parse_json(&crate::storage::read_local_profile(&path, id)?)?;
        Value::Object(crate::instance_profiles::copy_profile_metadata(&child, &name, None, id))
    } else {
        crate::instance_profiles::instance_profile_value(&root, &name, &game_version, &current.version_id, loader)?
    };
    let bytes = serde_json::to_vec_pretty(&profile).map_err(|error| error.to_string())?;
    let journal = ConversionJournal {
        instance_id: current.id.clone(),
        source: source.to_string_lossy().into_owned(),
        target: target_text,
        name: name.clone(),
        game_version: game_version.clone(),
        installed_id: current.version_id.clone(),
        loader: loader.to_owned(),
        loader_version: current.loader_version.clone(),
        phase: "prepared".into(),
        backup_id: backup.id.clone(),
        game_folder,
        validated: true,
        profile_sha256: Some(sha256_bytes(&bytes)),
    };
    // Keep partial writes outside versions and out of the recovery journal.
    let mut stage = crate::pack_staging::pack_staging_directory(&root)?;
    write_profile(stage.path(), &name, &bytes)?;
    let profile_path = conversion_profile_path(&journal, &target)?;
    require_version_available(state, &root, &name)?;
    write_conversion_journal(state, &journal)?;
    let mut moving = journal.clone();
    moving.phase = "moving".into();
    if let Err(error) = stage.publish(&target) {
        clear_conversion_journal(state, instance_id)?;
        return Err(format!("无法创建实例文件夹（同名文件夹已存在？）：{error}"));
    }
    let prepared = remember_owned_profile(state, &profile_path, &bytes)
        .and_then(|()| write_conversion_journal(state, &moving));
    if let Err(error) = prepared {
        let rollback = rollback_prepared_conversion(state, &journal);
        return Err(match rollback {
            Ok(()) => error,
            Err(rollback) => format!("{error}；回滚未完成：{rollback}"),
        });
    }
    // 3. Move the game data, then 4. switch the record and 5. remove the old
    //    folder. A crash after this point is finished by the moving journal.
    apply_conversion_journal(state, &moving)
}

#[tauri::command]
pub async fn convert_managed_instance(
    state: State<'_, Arc<LauncherState>>,
    instance_id: String,
    name: Option<String>,
    request_id: Option<String>,
) -> AppResult<Instance> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let arc = state.inner().clone();
            let id = instance_id.clone();
            let value = tokio::task::spawn_blocking(move || {
                convert_managed_instance_inner(&arc, &id, name.as_deref())
            })
            .await
            .unwrap_or_else(|error| Err(format!("实例转换任务异常：{error}")));
            value.map_err(crate::errors::expected)
        })
        .await
}
