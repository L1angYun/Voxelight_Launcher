//! Which Java the installed versions need.

use crate::{instance_records::version_game_roots, models::Persisted, state::LauncherState};
use std::path::Path;

/// The Java major that a local version profile for `version_id` would ask for.
/// Uses the same rule as launch selection; `None` when no readable profile can
/// be resolved locally.
pub(crate) fn local_version_java_major(
    state: &LauncherState,
    data: &Persisted,
    version_id: &str,
) -> Option<u32> {
    for folder in version_game_roots(data) {
        let Ok(root) = crate::storage::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        if let Some(major) = local_profile_java_major(state, data, &root, version_id) {
            return Some(major);
        }
    }
    local_profile_java_major(
        state,
        data,
        &state.data_dir.join("verified-profiles"),
        version_id,
    )
}

/// One local profile requirement using the configured source's cached manifests.
pub(crate) fn local_profile_java_major(
    state: &LauncherState,
    data: &Persisted,
    root: &Path,
    version_id: &str,
) -> Option<u32> {
    crate::version_profiles::local_profile_java_major(
        root,
        version_id,
        Some(&state.data_dir),
        &data.config.download_source,
    )
}

/// Java majors required by installed versions in every configured game folder
/// and every instance folder. The offline scan is read-only and follows
/// `inheritsFrom` chains. `None` means at least one installed profile could not
/// be resolved, so the runtime sweep must keep every runtime rather than guess.
pub(crate) fn installed_java_majors(
    state: &LauncherState,
    data: &crate::models::Persisted,
) -> Option<std::collections::HashSet<u32>> {
    let mut majors = std::collections::HashSet::new();
    for folder in version_game_roots(data) {
        let Ok(root) = crate::storage::configured_game_root(Path::new(&folder)) else {
            continue;
        };
        for version in crate::installed_versions::scan_versions_at_root_with_owned(
            &root,
            &data.config.download_source,
            Some(&state.data_dir),
            Some(&data.owned_profiles),
        ) {
            match version.java_major {
                Some(major) => {
                    majors.insert(major);
                }
                None => return None,
            }
        }
    }
    Some(majors)
}
