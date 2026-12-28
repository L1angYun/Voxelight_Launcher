//! Retry interrupted resource changes under the existing operation lock.

use crate::{
    resource_deletion::{deletion_warning, recover_game_deletions, remove_empty_stages},
    state::LauncherState,
};
use std::{collections::HashSet, fs, path::Path};

pub(crate) fn recover_interrupted_resources(state: &LauncherState) {
    let Ok(data) = state.snapshot() else { return };
    let mut games = HashSet::new();
    for folder in data.config.game_folder_roots() {
        let Ok(root) = crate::storage::configured_game_root(Path::new(&folder)) else { continue };
        if let Ok(entries) = fs::read_dir(root.join("versions")) {
            games.extend(entries.flatten().map(|entry| entry.path()));
        }
        games.insert(root);
    }
    for item in &data.instances {
        if let Ok(directory) = crate::instance_paths::game_directory(&data.config, &item.version_id, Some(item)) {
            games.insert(directory);
        }
    }
    for game in games {
        if let Err(error) = crate::resource_history::batch::recover_interrupted(state, &game) {
            deletion_warning(&state.data_dir.join("logs"), &format!("{}: {error}", game.display()));
            continue;
        }
        let _ = recover_game_deletions(state, &game);
        if let Err(error) = crate::local_import::recover(state, &game) {
            deletion_warning(&state.data_dir.join("logs"), &format!("{}: {error}", game.display()));
        }
        remove_empty_stages(&game);
    }
}
