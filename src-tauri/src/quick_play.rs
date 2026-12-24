//! Singleplayer shortcuts use the same local profiles and isolated directory as launch.

use crate::{
    content::{QuickPlayWorld, quick_play_icon, quick_play_level, quick_play_world},
    errors::{AppResult, QUICK_PLAY_UNAVAILABLE as UNAVAILABLE, expected},
    game_libraries::{client_jar_path, prepared_client_jar},
    instance_paths::{game_directory, target_instance},
    java_runtimes::numeric_release,
    manifests::{metadata_root, read_cached_manifests_sync},
    merged_profile::{rules_allow, rules_allow_feature, valid_main_class},
    models::{Instance, Persisted},
    state::LauncherState,
    storage::{safe_join, validate_id},
    version_profiles::resolve_local_chain_owned,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::{Path, PathBuf}, sync::Arc};
use tauri::State;

const FEATURE: &str = "is_quick_play_singleplayer";
const FLAG: &str = "--quickPlaySingleplayer";
const LIMIT: usize = 5;

// Check both the active templates and the expanded arguments. A loader must
// not redirect the request to another game directory or another target.
fn compatible_arguments<'a>(args: impl Iterator<Item = &'a str>, directory: &str) -> bool {
    let mut args = args.peekable();
    let mut seen_directory = false;
    while let Some(arg) = args.next() {
        match arg.split('=').next().unwrap_or_default() {
            "--" | FLAG | "--quickPlayMultiplayer" | "--quickPlayRealms" | "--server" => return false,
            "--gameDir" => {
                if seen_directory || arg != "--gameDir" || args.peek().copied() != Some(directory) {
                    return false;
                }
                seen_directory = true;
            }
            _ => {}
        }
    }
    true
}

// Only an effective opt-in counts. The normal argument reader leaves the
// conditional pair out, so we can append the exact folder without expansion.
fn supported_base(metadata: &Value) -> Option<&str> {
    let base = metadata["_launcherBaseId"].as_str()?;
    numeric_release(base)?;
    if !valid_main_class(metadata)
        || metadata["_launcherLegacyGameArguments"].is_string()
        || metadata["type"] == "snapshot"
    {
        return None;
    }
    let game = metadata["arguments"]["game"].as_array()?;
    let active = game.iter().filter(|arg| rules_allow(arg.get("rules"))).flat_map(|arg| {
        let value = arg.get("value").unwrap_or(arg);
        value.as_str().into_iter().chain(value.as_array().into_iter().flatten().filter_map(Value::as_str))
    });
    if !compatible_arguments(active, "${game_directory}") {
        return None;
    }
    let supported = game.iter().any(|arg| {
        let rules = arg.get("rules");
        arg["value"].as_array().is_some_and(|v| v.len() == 2 && v[0] == FLAG && v[1] == "${quickPlaySingleplayer}")
            && !rules_allow(rules)
            && rules_allow_feature(rules, Some(FEATURE))
            && arg["rules"].as_array().is_some_and(|items| items.iter().any(|rule| {
                rule["action"] == "allow" && rule["features"][FEATURE] == true
            }))
    });
    supported.then_some(base)
}

fn client_data_version(path: &Path, base: &str) -> Option<i32> {
    let mut file = fs::File::open(path).ok()?;
    crate::archives::preflight_zip_file(
        &mut file, crate::archives::MAX_ZIP_ENTRIES as u64, 32 * 1024 * 1024,
    ).ok()?;
    let info = crate::merged_profile::read_client_version(file)?;
    if info["id"] != base || info["stable"] == false
        || info["series_id"].as_str().is_some_and(|series| series != "main")
    {
        return None;
    }
    i32::try_from(info["world_version"].as_i64()?).ok().filter(|n| *n > 0)
}

struct Base {
    name: String,
    data_version: Option<i32>,
}

fn local_base(
    state: &LauncherState, snapshot: &Persisted, id: &str, instance: Option<&Instance>,
) -> Option<Base> {
    let root = metadata_root(snapshot, instance).ok()?;
    let manifests = read_cached_manifests_sync(&state.data_dir, &snapshot.config.download_source);
    let resolution = resolve_local_chain_owned(
        &root, id, Some(&state.data_dir), &manifests, Some(&snapshot.owned_profiles),
    ).ok()?;
    if resolution.unverified_official {
        return None;
    }
    let metadata = &resolution.metadata;
    let name = supported_base(metadata)?.to_owned();
    let client = metadata["_launcherClientId"].as_str()?;
    // A missing JAR can be repaired by launch. Check any installed copy now
    // and the actual prepared client again before accepting game arguments.
    let mut installed = false;
    for private in [false, true] {
        let path = client_jar_path(&root, client, private).ok()?;
        if path.try_exists().ok()? {
            installed = true;
            // Launch may have preserved a broken public file and repaired the
            // client in its private location. Never infer compatibility from
            // the name alone if all installed copies are unreadable.
            if let Some(version) = client_data_version(&path, &name) {
                return Some(Base { name, data_version: Some(version) });
            }
        }
    }
    (!installed).then_some(Base { name, data_version: None })
}

pub(super) struct Selection {
    game_dir: PathBuf,
    folder: String,
    base: String,
    data_version: i32,
    digest: [u8; 32],
}

// Encode each field separately to keep identities unambiguous. A snapshot from
// another instance, directory or copy of the same level must not match.
fn world_snapshot(
    game_dir: &Path, id: &str, instance: Option<&Instance>, base: &str,
    folder: &str, digest: &[u8; 32],
) -> Result<String, String> {
    let identity = (game_dir, id, instance.map(|i| i.id.as_str()), base, folder, digest);
    let bytes = serde_json::to_vec(&identity).map_err(|_| UNAVAILABLE)?;
    Ok(crate::storage::sha256_bytes(&bytes))
}

pub(crate) fn list(
    state: &LauncherState, id: &str, instance_id: Option<&str>,
) -> Result<Vec<QuickPlayWorld>, String> {
    let snapshot = state.snapshot()?;
    let instance = target_instance(&snapshot, id, instance_id)?;
    let game_dir = game_directory(&snapshot.config, id, instance)?;
    if instance.and_then(|i| i.issue.as_deref()).is_some_and(|issue| !launch_issue_is_repairable(issue)) {
        return Ok(Vec::new());
    }
    let Some(base) = local_base(state, &snapshot, id, instance) else {
        return Ok(Vec::new());
    };
    let game_dir = crate::storage::canonical_game_directory(&game_dir)?;
    let saves = safe_join(&game_dir, "saves")?;
    if !saves.is_dir() {
        return Ok(Vec::new());
    }
    let mut recent = Vec::with_capacity(LIMIT + 1);
    for entry in fs::read_dir(&saves).map_err(|e| e.to_string())?.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Ok(folder) = entry.file_name().into_string() else { continue };
        let Some(item) = quick_play_world(&saves, &folder, &base.name, base.data_version) else { continue };
        recent.push(item);
        recent.sort_by(|(a, _), (b, _)| {
            b.last_played.cmp(&a.last_played).then_with(|| a.folder_name.cmp(&b.folder_name))
        });
        recent.truncate(LIMIT);
    }
    recent.into_iter().map(|(mut world, digest)| {
        let token = world_snapshot(&game_dir, id, instance, &base.name, &world.folder_name, &digest)?;
        world.icon_data_url = quick_play_icon(&saves, &world.folder_name);
        Ok(QuickPlayWorld { world, snapshot: token })
    }).collect()
}

pub(super) enum Target {
    Server(String),
    Singleplayer(Selection),
}

fn saves_for_selection(game_dir: &Path, folder: &str) -> Option<PathBuf> {
    validate_id(folder).ok()?;
    crate::storage::checked_absolute(game_dir).ok()?;
    let saves = safe_join(game_dir, "saves").ok()?;
    // An alias can otherwise name an import in progress on Windows.
    fs::read_dir(&saves).ok()?.flatten()
        .any(|entry| entry.file_name() == folder)
        .then_some(saves)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve(
    state: &LauncherState,
    snapshot: &Persisted,
    id: &str,
    instance: Option<&Instance>,
    game_dir: &Path,
    server: Option<String>,
    folder: Option<String>,
    token: Option<String>,
) -> Result<Option<Target>, String> {
    match (server, folder, token) {
        (None, None, None) => Ok(None),
        (Some(address), None, None) => {
            server_parts(&address)?;
            Ok(Some(Target::Server(address)))
        }
        (None, Some(folder), Some(token)) if token.len() == 64 => {
            let game_dir = crate::storage::canonical_game_directory(game_dir).map_err(|_| UNAVAILABLE)?;
            let saves = saves_for_selection(&game_dir, &folder).ok_or(UNAVAILABLE)?;
            let base = local_base(state, snapshot, id, instance).ok_or(UNAVAILABLE)?;
            let (world, digest) = quick_play_world(&saves, &folder, &base.name, base.data_version)
                .ok_or(UNAVAILABLE)?;
            if token != world_snapshot(&game_dir, id, instance, &base.name, &folder, &digest)? {
                return Err(UNAVAILABLE.into());
            }
            Ok(Some(Target::Singleplayer(Selection {
                game_dir, folder, base: base.name, data_version: world.data_version.ok_or(UNAVAILABLE)?, digest,
            })))
        }
        _ => Err(UNAVAILABLE.into()),
    }
}

impl Target {
    pub(super) fn verify_client(&self, metadata: &Value, root: &Path, id: &str) -> Result<(), String> {
        if let Self::Singleplayer(world) = self {
            let client = prepared_client_jar(metadata, root, id).map_err(|_| UNAVAILABLE)?;
            if supported_base(metadata) != Some(&world.base)
                || client_data_version(&client, &world.base) != Some(world.data_version)
            {
                return Err(UNAVAILABLE.into());
            }
        }
        Ok(())
    }

    pub(super) fn append(
        &self, arguments: &mut Vec<String>, start: usize, metadata: &Value,
        variables: &HashMap<String, String>,
    ) -> Result<(), String> {
        match self {
            Self::Server(address) => append_direct_connect(arguments, metadata, address),
            Self::Singleplayer(world) => {
                if supported_base(metadata) != Some(&world.base) {
                    return Err(UNAVAILABLE.into());
                }
                let directory = variables.get("game_directory").ok_or(UNAVAILABLE)?;
                let game = arguments[start..].iter().map(String::as_str);
                if !compatible_arguments(game, directory) {
                    return Err(UNAVAILABLE.into());
                }
                arguments.extend([FLAG.into(), world.folder.clone()]);
                Ok(())
            }
        }
    }

    pub(super) fn recheck(&self) -> Result<(), String> {
        if let Self::Singleplayer(world) = self {
            let saves = saves_for_selection(&world.game_dir, &world.folder).ok_or(UNAVAILABLE)?;
            let bytes = quick_play_level(&saves, &world.folder).ok_or(UNAVAILABLE)?;
            if <[u8; 32]>::from(Sha256::digest(&bytes)) != world.digest {
                return Err(UNAVAILABLE.into());
            }
        }
        Ok(())
    }
}

pub(crate) fn server_parts(address: &str) -> Result<(String, u16), String> {
    let (host, port) = crate::servers::split_address(address)?;
    if host.starts_with('-') || host.contains(['"', '\'']) {
        return Err("服务器地址格式无效".into());
    }
    Ok((host, port))
}

pub(crate) fn append_direct_connect(
    arguments: &mut Vec<String>,
    metadata: &Value,
    address: &str,
) -> Result<(), String> {
    let (host, port) = server_parts(address)?;
    let quick_play = metadata["arguments"]["game"]
        .as_array()
        .is_some_and(|values| {
            values.iter().any(|v| {
                v["rules"].as_array().is_some_and(|rules| {
                    rules.iter().any(|rule| {
                        rule["features"]["is_quick_play_multiplayer"].as_bool() == Some(true)
                    })
                })
            })
        });
    if quick_play {
        let endpoint = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        arguments.extend(["--quickPlayMultiplayer".into(), endpoint]);
    } else {
        arguments.extend(["--server".into(), host, "--port".into(), port.to_string()]);
    }
    Ok(())
}

/// Launch preparation installs the official base and client jar. These scan
/// states are exactly what that step repairs; blocking them would turn a
/// formerly working launch into a dead end. A damaged loader profile or an
/// impossible main class cannot be fixed by the generic launch installer.
pub(crate) fn launch_issue_is_repairable(reason: &str) -> bool {
    matches!(reason, "baseMissing" | "clientJarMissing")
}

#[tauri::command]
pub async fn list_quick_play_worlds(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
) -> AppResult<Vec<QuickPlayWorld>> {
    let state = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        list(&state, &version_id, instance_id.as_deref())
    })
    .await
    .map_err(|e| expected(e.to_string()))?
    .map_err(expected)
}

#[cfg(test)]
mod tests;
