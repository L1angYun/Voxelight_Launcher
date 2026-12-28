//! Clearing what interrupted installs left behind.

use crate::{
    pack_files::{sweep_one_shot_downloads, sweep_pack_cache},
    pack_staging::PACK_STAGING_DIRECTORY, state::LauncherState, storage::safe_join,
};
use std::path::Path;

#[cfg(test)]
use std::path::PathBuf;
pub(crate) fn cleanup_stale_pack_staging_unlocked(state: &LauncherState) {
    sweep_one_shot_downloads(state);
    sweep_pack_cache(state);
    crate::runtime_cleanup::sweep_unused_runtimes(state);
    crate::server_manager::import::sweep_import_stages(state);
    let Ok(data) = state.snapshot() else { return };
    let mut swept = std::collections::HashSet::new();
    // An unreadable intent can refer to any restore stage.
    let pending = std::cell::OnceCell::new();
    let unreferenced = |name: &str| {
        crate::staging::stage_token(name, ".restore-").is_some_and(|token| {
            pending.get_or_init(|| crate::instance_guards::pending_restore_tokens(state))
                .as_ref().is_some_and(|tokens| !tokens.contains(&token))
        })
    };
    for folder in data.config.game_folder_roots() {
        let Ok(root) = crate::storage::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        if let Ok(parent) = safe_join(&root, PACK_STAGING_DIRECTORY) {
            crate::instance_restore::sweep_stages(state, &parent, true, |name| {
                [".pack-staging-", ".copy-", ".copy-adopt-"].iter()
                    .any(|prefix| crate::staging::stage_token(name, prefix).is_some())
                    || unreferenced(name)
            });
            swept.insert(parent);
        }
        if let Ok(parent) = safe_join(&root, "instances") {
            crate::instance_restore::sweep_stages(state, &parent, true, |name| {
                crate::staging::stage_token(name, ".clone-").is_some() || unreferenced(name)
            });
            swept.insert(parent);
        }
    }
    // A managed instance can live outside the configured roots. Only a lock
    // establishes ownership of a stage in an arbitrary parent directory.
    for item in data.instances.iter().filter(|item| !item.is_version_folder()) {
        let Ok(live) = crate::instance_paths::game_directory(&data.config, &item.version_id, Some(item)) else {
            continue;
        };
        let Ok(parent) = crate::instance_guards::restore_stage_parent(&live) else { continue };
        if swept.insert(parent.clone()) {
            crate::instance_restore::sweep_stages(state, &parent, false, unreferenced);
        }
    }
}

/// The startup sweep: once per launcher process and only while no operation
/// (import, copy, restore, install, launch preparation) owns the lock. A
/// bootstrap called by a reload while an import runs must leave its stage alone.
pub(crate) fn cleanup_stale_pack_staging_at_startup(state: &LauncherState) {
    #[cfg(test)]
    SWEEP_THREADS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((state.data_dir.clone(), std::thread::current().id()));
    if state
        .startup_sweep_attempted
        .swap(true, std::sync::atomic::Ordering::AcqRel)
    {
        return;
    }
    let Ok(_operation) = state.operation.try_lock() else {
        return;
    };
    crate::instance_backups::sweep_partial_backups(state);
    cleanup_stale_pack_staging_unlocked(state);
    crate::instance_isolation::cleanup_stale_world_copies(state);
    crate::instance_profiles::cleanup_stale_profile_backups(state);
    crate::resource_recovery::recover_interrupted_resources(state);
}

/// Test-only record of the thread each startup sweep ran on, keyed by data
/// folder so tests running in parallel do not see each other's sweeps.
#[cfg(test)]
pub(crate) static SWEEP_THREADS: std::sync::Mutex<Vec<(PathBuf, std::thread::ThreadId)>> =
    std::sync::Mutex::new(Vec::new());

/// Kept for targeted tests: sweep without the once-per-process gate.
#[cfg(test)]
pub(crate) fn cleanup_stale_pack_staging(state: &LauncherState) {
    let Ok(_operation) = state.operation.try_lock() else {
        return;
    };
    cleanup_stale_pack_staging_unlocked(state);
    crate::instance_isolation::cleanup_stale_world_copies(state);
    crate::instance_profiles::cleanup_stale_profile_backups(state);
    crate::resource_recovery::recover_interrupted_resources(state);
}
