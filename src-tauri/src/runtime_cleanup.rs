//! Removing the Java runtimes that no installed version needs any more.

use crate::{
    java_runtimes::{RUNTIME_KEEP, RUNTIME_MARKER, clean_removing_runtime_stages, known_runtime_component_major, remove_runtime_tree, runtime_components, runtime_pinned, runtime_pins, runtime_release_major, runtime_staging_directory, runtime_tree_size, runtime_version_order, touch_runtime_marker},
    launcher_log::log_optional, state::LauncherState,
};
use std::fs;

/// Startup sweep for launcher-managed Java runtimes. The caller holds the
/// operation lock. Only real `<data>/runtimes/<component>/<version>` folders
/// unused for 30 days, unpinned and not needed by an installed version or a
/// managed server are retired through `runtime-staging/removing-<uuid>`.
pub(crate) fn sweep_unused_runtimes(state: &LauncherState) {
    let Ok(data) = state.snapshot() else { return };
    if !data.config.java_auto_download {
        return;
    }
    let now = std::time::SystemTime::now();
    let mut removed_stages = Vec::new();
    if let Some(staging) = runtime_staging_directory(&state.data_dir, false) {
        removed_stages = clean_removing_runtime_stages(&staging);
    }
    let runtimes = state.data_dir.join("runtimes");
    let mut components = runtime_components(&runtimes);
    let mut removed_live: Vec<(String, u64)> = Vec::new();
    if !components.is_empty() {
        let required_majors = crate::instance_java::installed_java_majors(state, &data)
            .zip(crate::server_manager::managed_server_java_majors(state))
            .map(|(mut installed, servers)| {
                installed.extend(servers);
                installed
            });
        let pins = runtime_pins(&data);
        for (component, mut candidates) in components.drain(..) {
            // If any installed version or managed server cannot be resolved,
            // keep every runtime rather than guess what it needs.
            let Some(required_majors) = &required_majors else { continue };
            candidates.sort_by(|left, right| runtime_version_order(&right.0, &left.0));
            let major = known_runtime_component_major(&component)
                .or_else(|| candidates.iter().find_map(|(_, root, _)| runtime_release_major(root)));
            let needed = major.is_some_and(|major| required_majors.contains(&major));
            for (index, (version, root, canonical_root)) in candidates.into_iter().enumerate() {
                let marker = root.join(RUNTIME_MARKER);
                match fs::symlink_metadata(&marker) {
                    Ok(metadata) => {
                        if crate::storage::linked(&metadata) || !metadata.is_file() {
                            continue;
                        }
                        let Ok(modified) = metadata.modified() else { continue };
                        if !now.duration_since(modified).is_ok_and(|age| age >= RUNTIME_KEEP) {
                            continue;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        touch_runtime_marker(&root);
                        continue;
                    }
                    Err(_) => continue,
                }
                if major.is_none() || (needed && index == 0) {
                    continue;
                }
                if runtime_pinned(&root, &canonical_root, &pins) {
                    continue;
                }
                let size = runtime_tree_size(&root);
                let Some(staging) = runtime_staging_directory(&state.data_dir, true) else {
                    eprintln!("[voxelight/runtimes] cannot prepare the runtime staging directory");
                    continue;
                };
                let target = staging.join(format!("removing-{}", uuid::Uuid::new_v4()));
                if let Err(error) = crate::storage::rename_owned_directory(&root, &target) {
                    eprintln!("[voxelight/runtimes] cannot retire {component}/{version}: {error}");
                    continue;
                }
                match remove_runtime_tree(&target) {
                    Ok(()) => removed_live.push((format!("runtimes/{component}/{version}"), size)),
                    Err(error) => {
                        eprintln!("[voxelight/runtimes] cannot finish removing {component}/{version}: {error}");
                    }
                }
            }
        }
    }
    if removed_live.is_empty() && removed_stages.is_empty() {
        return;
    }
    let total = removed_live
        .iter()
        .chain(removed_stages.iter())
        .fold(0u64, |sum, (_, size)| sum.saturating_add(*size));
    let mut parts = Vec::new();
    if !removed_live.is_empty() {
        let names: Vec<_> = removed_live.iter().map(|(name, _)| name.as_str()).collect();
        parts.push(format!("已清理 30 天未使用的 Java 运行时：{}", names.join("、")));
    }
    if !removed_stages.is_empty() {
        let names: Vec<_> = removed_stages.iter().map(|(name, _)| name.as_str()).collect();
        parts.push(format!("已清理上次未删完的 Java 运行时：{}", names.join("、")));
    }
    let message = format!("{}；释放 {:.1} MB（{total} 字节）", parts.join("；"), total as f64 / (1024.0 * 1024.0));
    log_optional(None, state, None, "info", message);
}
