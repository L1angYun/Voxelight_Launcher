//! A merged Fabric profile owns its game arguments, client and vanilla libraries.
//! Never turn it into a child of the newly installed Fabric profile.

use crate::{
    errors::{INSTANCE_LOADER_SWITCH_SHARED as UNSUPPORTED, STORAGE_STATE_CHANGED},
    instance_profiles::{require_active_loader_folder, require_own_version_profile},
    models::Instance, sources::parse_json, state::LauncherState,
    storage::{read_local_profile, safe_join, sha256_bytes, validate_id, validate_version_folder_name},
};
use serde_json::Value;
use std::path::{Path, PathBuf};

const KNOT: &str = "net.fabricmc.loader.impl.launch.knot.KnotClient";
const LIBRARIES: [&str; 8] = [
    "org.ow2.asm:asm",
    "org.ow2.asm:asm-analysis",
    "org.ow2.asm:asm-commons",
    "org.ow2.asm:asm-tree",
    "org.ow2.asm:asm-util",
    "net.fabricmc:sponge-mixin",
    "net.fabricmc:intermediary",
    "net.fabricmc:fabric-loader",
];

/// Only a one-for-one substitution is safe. A new dependency, a classifier,
/// a duplicate or another loader alongside Fabric requires a different plan.
fn slots(profile: &Value, game: &str, target: Option<&str>) -> Result<[usize; 8], String> {
    let mut indices = [usize::MAX; LIBRARIES.len()];
    for (index, entry) in profile["libraries"].as_array().ok_or(UNSUPPORTED)?.iter().enumerate() {
        let name = entry["name"].as_str().ok_or(UNSUPPORTED)?;
        let (coordinate, build) = name.rsplit_once(':').ok_or(UNSUPPORTED)?;
        let Some(slot) = LIBRARIES.iter().position(|key| *key == coordinate) else {
            if target.is_some() || matches!(name.split(':').next(),
                Some("net.fabricmc" | "org.ow2.asm" | "net.minecraftforge" | "net.neoforged" | "org.quiltmc" | "optifine"))
            {
                return Err(UNSUPPORTED.into());
            }
            continue;
        };
        if indices[slot] != usize::MAX || build.is_empty() || build.contains('@')
            || entry.get("rules").is_some() || entry.get("natives").is_some()
            || (coordinate == "net.fabricmc:intermediary" && build != game)
            || (coordinate == "net.fabricmc:fabric-loader" && target.is_some_and(|version| version != build))
        {
            return Err(UNSUPPORTED.into());
        }
        indices[slot] = index;
    }
    if indices.contains(&usize::MAX) {
        return Err(UNSUPPORTED.into());
    }
    Ok(indices)
}

fn merge(profile: &mut Value, installed: &Value, game: &str, version: &str) -> Result<(), String> {
    let metadata = &installed["launcherMetadata"];
    if installed["inheritsFrom"] != game || installed["mainClass"] != KNOT
        || installed.get("jar").is_some() || installed.get("patches").is_some()
        || (!metadata.is_null() && (metadata["loader"] != "fabric" || metadata["loaderVersion"] != version))
        || !installed["arguments"]["game"].as_array().is_some_and(Vec::is_empty)
    {
        return Err(UNSUPPORTED.into());
    }
    let old = slots(profile, game, None)?;
    let new = slots(installed, game, Some(version))?;
    let flags = installed["arguments"]["jvm"].as_array().ok_or(UNSUPPORTED)?;
    let jvm = profile["arguments"]["jvm"].as_array_mut().ok_or(UNSUPPORTED)?;
    const EMULATE: &str = "-DFabricMcEmu= net.minecraft.client.main.Main ";
    const UNLOCK: &str = "-XX:+UnlockDiagnosticVMOptions";
    const BASE64: &str = "-XX:-UseBASE64Intrinsics";
    if flags.iter().any(|arg| !matches!(arg.as_str(), Some(EMULATE | UNLOCK | BASE64)))
        || jvm.iter().filter_map(Value::as_str).any(|arg| {
            (arg.starts_with("-DFabricMcEmu=") && arg != EMULATE)
                || matches!(arg, "-XX:-UnlockDiagnosticVMOptions" | "-XX:+UseBASE64Intrinsics")
        })
        || (flags.iter().any(|arg| arg == BASE64) && !flags.iter().any(|arg| arg == UNLOCK))
    {
        return Err(UNSUPPORTED.into());
    }
    // Insert the provider flags once, in dependency order. Preserve even
    // object-valued vanilla JVM rules and every unrelated local argument.
    let mut at = 0;
    for flag in [UNLOCK, BASE64, EMULATE] {
        if flags.iter().any(|arg| arg == flag) {
            jvm.retain(|arg| arg != flag);
            jvm.insert(at, Value::from(flag));
            at += 1;
        }
    }
    for (to, from) in old.into_iter().zip(new) {
        profile["libraries"][to] = installed["libraries"][from].clone();
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Update {
    game: String,
    path: PathBuf,
    client_size: u64,
    digest: String,
}

fn read_own(
    state: &LauncherState,
    instance: &Instance,
    game: &str,
) -> Result<(PathBuf, Vec<u8>), String> {
    if !instance.is_version_folder() || instance.loader != "fabric" {
        return Err(UNSUPPORTED.into());
    }
    let config = state.snapshot()?.config;
    require_active_loader_folder(&config, instance)?;
    let root = crate::storage::configured_game_root(Path::new(&config.game_directory))?;
    let id = &instance.version_id;
    validate_version_folder_name(id)?;
    require_own_version_profile(state, &root, id, game)?;
    let path = safe_join(&root, &format!("versions/{id}/{id}.json"))?;
    let bytes = read_local_profile(&path, id)?;
    Ok((root, bytes))
}

fn matches_client(path: &Path, size: u64) -> bool {
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.len() == size)
}

impl Update {
    pub(crate) fn inspect(state: &LauncherState, instance: &Instance, game: &str) -> Result<Self, String> {
        let (root, bytes) = read_own(state, instance, game)?;
        let profile = parse_json(&bytes)?;
        let id = &instance.version_id;
        let path = safe_join(&root, &format!("versions/{id}/{id}.jar"))?;
        let client_size = profile["downloads"]["client"]["size"].as_u64().ok_or(UNSUPPORTED)?;
        if profile["id"] != id.as_str() || !crate::merged_profile::is_complete(&profile)
            || profile["clientVersion"] != game || profile["mainClass"] != KNOT
            || ["patches", "launcherMetadata", "jar"].iter().any(|key| profile.get(*key).is_some())
            || !profile["arguments"]["jvm"].is_array() || !profile["arguments"]["game"].is_array()
            || client_size == 0 || !matches_client(&path, client_size)
        {
            return Err(UNSUPPORTED.into());
        }
        slots(&profile, game, None)?;
        Ok(Self { game: game.into(), path, client_size, digest: sha256_bytes(&bytes) })
    }

    pub(crate) fn replace<T>(
        &self,
        state: &LauncherState,
        instance: &Instance,
        installed_id: &str,
        version: &str,
        prepare: impl FnOnce(&Path, &[u8], &[u8]) -> Result<(), String>,
        commit: impl FnOnce(&Path, &[u8]) -> Result<T, String>,
    ) -> Result<T, String> {
        validate_id(installed_id)?;
        if installed_id != format!("fabric-loader-{version}-{}", self.game) {
            return Err(UNSUPPORTED.into());
        }
        let (root, bytes) = read_own(state, instance, &self.game)?;
        let id = &instance.version_id;
        let jar = safe_join(&root, &format!("versions/{id}/{id}.jar"))?;
        if jar != self.path || !matches_client(&jar, self.client_size) || sha256_bytes(&bytes) != self.digest {
            return Err(STORAGE_STATE_CHANGED.into());
        }
        let path = safe_join(&root, &format!("versions/{installed_id}/{installed_id}.json"))?;
        let installed = parse_json(&read_local_profile(&path, installed_id)?)?;
        if installed["id"] != installed_id {
            return Err(UNSUPPORTED.into());
        }
        let mut profile = parse_json(&bytes)?;
        merge(&mut profile, &installed, &self.game, version)?;
        crate::instance_profiles::replace_checked_profile(
            &root, &instance.version_id, &profile, Some(&self.digest), prepare, commit,
        )
    }
}
