//! Finishing an interrupted loader change at startup or when a game drive returns.

use crate::{models::Persisted, storage::{safe_join, sha256_bytes}};
use std::path::Path;


/// Profile ownership hash lookup key: the path spelling is normalized, the
/// file content is not.
pub(crate) fn owned_profile_key(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        text.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        text
    }
}

/// Whether these bytes are exactly the profile Voxelight wrote at this path.
/// Used by the launch resolver to trust its own named instance profiles.
pub(crate) fn profile_hash_matches(
    owned: &std::collections::BTreeMap<String, String>,
    path: &Path,
    bytes: &[u8],
) -> bool {
    owned
        .get(&owned_profile_key(path))
        .is_some_and(|expected| *expected == sha256_bytes(bytes))
}

pub(crate) fn set_loader_parent(data: &mut Persisted, index: usize, derived_from: Option<String>) {
    let value = &mut data.instances[index];
    if value.derived_from != derived_from {
        let released = std::mem::replace(&mut value.derived_from, derived_from);
        let game_folder = value.game_folder.clone();
        if let Some(parent) = released {
            release_loader_parent(data, &parent, &game_folder);
        }
    }
}

/// Run at startup or under the operation lock during refresh. Never grant ownership
/// to an external edit, or infer a switch from just the folder name.
pub(crate) fn recover_loader_switches(data: &mut Persisted) -> bool {
    let mut changed = false;
    for (id, intent) in std::mem::take(&mut data.pending_loader_switches) {
        let Some(index) = data.instances.iter().position(|item| item.id == id && item.is_version_folder()) else {
            changed = true;
            continue;
        };
        let item = &data.instances[index];
        let folder = &item.version_id;
        let live = crate::storage::configured_game_root(Path::new(&item.game_folder))
            .and_then(|root| safe_join(&root, &format!("versions/{folder}/{folder}.json")))
            .ok()
            .filter(|path| owned_profile_key(path) == intent.profile)
            .and_then(|path| crate::storage::read_local_profile(&path, folder).ok());
        let Some(bytes) = live else {
            // An offline game folder can be checked on the next refresh.
            data.pending_loader_switches.insert(id, intent);
            continue;
        };
        changed = true;
        let hash = sha256_bytes(&bytes);
        if hash == intent.replacement {
            data.owned_profiles.insert(intent.profile, hash);
            data.instances[index].loader = intent.loader;
            data.instances[index].loader_version = intent.loader_version;
            set_loader_parent(data, index, intent.derived_from);
        } else if hash != intent.original {
            eprintln!("[voxelight/instances] profile changed during loader switch for {id}");
        }
    }
    changed
}

/// The loader folder a named instance hid becomes a normal version again once
/// no visible instance in its game folder derives from it any more.
pub(crate) fn release_loader_parent(data: &mut Persisted, parent: &str, game_folder: &str) {
    let still_derived = data.instances.iter().any(|other| {
        !other.hidden
            && other.folder_missing_since.is_none()
            && other
                .derived_from
                .as_deref()
                .is_some_and(|value| value.eq_ignore_ascii_case(parent))
            && crate::models::same_game_folder_path(&other.game_folder, game_folder)
    });
    if still_derived {
        return;
    }
    set_loader_parent_hidden(data, parent, game_folder, false);
}

pub(crate) fn set_loader_parent_hidden(data: &mut Persisted, parent: &str, game_folder: &str, hidden: bool) {
    if let Some(record) = data.instances.iter_mut().find(|other| {
        other.is_version_folder()
            && other.version_id.eq_ignore_ascii_case(parent)
            && crate::models::same_game_folder_path(&other.game_folder, game_folder)
    }) {
        record.hidden = hidden;
    }
}
