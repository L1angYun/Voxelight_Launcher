//! The profiles a loader installer leaves next to an instance: noticed before, dealt with after.

use crate::{
    models::{Instance, same_game_folder_path},
    standalone_fabric, state::LauncherState, storage::safe_join,
};
use std::path::Path;

/// What `versions/` held before an install, and which version folders were
/// visible instances. A create, import or loader switch hides the loader
/// folder its install produced behind the named instance it publishes, but
/// only a folder that install created: an existing one may be the user's own
/// visible instance or another instance's parent.
#[derive(Default)]
pub(crate) struct LoaderParents {
    known: bool,
    folders: std::collections::HashSet<String>,
    visible: std::collections::HashSet<String>,
    /// For a loader switch: what the instance started with before it.
    pub(crate) loader: Option<crate::instance_records::EffectiveLoader>,
    pub(crate) standalone: Option<standalone_fabric::Update>,
}

impl LoaderParents {
    /// Taken before the install starts. An unreadable folder or state hides
    /// nothing afterwards.
    pub(crate) fn before_install(state: &LauncherState, root: &Path, game_folder: &str) -> Self {
        let Ok(data) = state.snapshot() else {
            return Self::default();
        };
        let folders = match safe_join(root, "versions").map(std::fs::read_dir) {
            Ok(Ok(entries)) => entries
                .flatten()
                .filter_map(|entry| entry.file_name().to_str().map(str::to_ascii_lowercase))
                .collect(),
            Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
            _ => return Self::default(),
        };
        let visible = data
            .instances
            .iter()
            .filter(|instance| {
                instance.is_version_folder()
                    && !instance.hidden
                    && instance.folder_missing_since.is_none()
                    && same_game_folder_path(&instance.game_folder, game_folder)
            })
            .map(|instance| instance.version_id.to_ascii_lowercase())
            .collect();
        Self { known: true, folders, visible, loader: None, standalone: None }
    }

    /// `before_install` for the active game folder, where every install goes.
    pub(crate) fn before_active_install(state: &LauncherState) -> Self {
        let Ok(config) = state.snapshot().map(|data| data.config) else {
            return Self::default();
        };
        match crate::storage::configured_game_root(Path::new(&config.game_directory)) {
            Ok(root) => Self::before_install(state, &root, &config.game_directory),
            Err(_) => Self::default(),
        }
    }

    /// The `derivedFrom` of the instance in `versions/<folder>/` whose install
    /// produced `installed_id`: that id when the install created the folder.
    pub(crate) fn derived_from(&self, installed_id: &str, folder: &str) -> Option<String> {
        let lower = installed_id.to_ascii_lowercase();
        (self.known
            && !installed_id.is_empty()
            && !installed_id.eq_ignore_ascii_case(folder)
            && !self.folders.contains(&lower)
            && !self.visible.contains(&lower))
        .then(|| installed_id.to_owned())
    }

    /// Reinstalling the same parent keeps the existing link.
    pub(crate) fn after_switch(&self, current: &Instance, installed_id: &str) -> Option<String> {
        if !current.is_version_folder() || current.derived_from.as_deref()
            .is_some_and(|parent| parent.eq_ignore_ascii_case(installed_id))
        {
            current.derived_from.clone()
        } else {
            self.derived_from(installed_id, &current.version_id)
        }
    }
}
