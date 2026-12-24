//! Which of the installed files CurseForge knows, by their fingerprints.

use crate::{
    curseforge_api::{CfFile, MAX_FILE, Response, api_post, expected_hashes, file_hashes_checked},
    resource_request::ResourceKind, state::LauncherState, storage::safe_join,
};
use serde::Deserialize;
use std::{collections::{HashMap, HashSet}, fs, path::Path};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FingerprintAnswer {
    #[serde(default)]
    exact_matches: Vec<FingerprintMatch>,
}
#[derive(Deserialize)]
pub(crate) struct FingerprintMatch {
    id: u64,
    file: CfFile,
}

/// A local file's fingerprint and what verifies a match for it.
pub(crate) struct LocalFile {
    pub(crate) name: String,
    pub(crate) enabled: bool,
    pub(crate) fingerprint: u32,
    pub(crate) sha1: String,
    pub(crate) size: u64,
}

/// The resource files in `directory` (enabled or `.disabled`) of this kind,
/// except those in `skip`, with whether each is enabled.
pub(crate) fn candidate_names(directory: &Path, kind: ResourceKind, skip: &HashSet<String>) -> Vec<(String, bool)> {
    let Ok(entries) = fs::read_dir(directory) else { return Vec::new() };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if skip.contains(&name) {
            continue;
        }
        let (base, enabled) = crate::resource_request::resource_file_name(&name);
        if kind.accepts(base) {
            names.push((name.clone(), enabled));
        }
    }
    names.sort();
    names
}

/// Fingerprints and hashes the named files, one blocking task each, with
/// cancel and pause checks on every read. Names that are not plain names,
/// links, folders, unreadable files and files over 1 GiB are skipped.
pub(crate) async fn local_files(state: &LauncherState, directory: &Path, names: Vec<(String, bool)>) -> Result<Vec<LocalFile>, String> {
    let mut files = Vec::new();
    for (name, enabled) in names {
        state.control.checkpoint().await?;
        let Ok(path) = safe_join(directory, &name) else { continue };
        let checkpoint = state.control.blocking_checkpoint();
        let file = tokio::task::spawn_blocking(move || {
            let scan = || {
                let stat = fs::symlink_metadata(&path).ok()?;
                if !stat.is_file() || crate::storage::linked(&stat) || stat.len() > MAX_FILE {
                    return None;
                }
                let fingerprint = crate::curseforge_fingerprint::fingerprint_file_checked(&path, MAX_FILE, || {
                    checkpoint().map_err(std::io::Error::other)
                }).ok()?;
                let (sha1, _, size) = file_hashes_checked(&path, &checkpoint).ok()?;
                Some(LocalFile { name, enabled, fingerprint, sha1, size })
            };
            let file = scan();
            // Read failures skip a file. Cancellation must stop the entire scan.
            checkpoint().map(|_| file)
        })
        .await
        .map_err(|e| e.to_string())??;
        files.extend(file);
    }
    Ok(files)
}

/// Which local files CurseForge knows, by name. A 32-bit fingerprint can
/// collide, so a match counts only when the mod, the game, the size and the
/// SHA-1 all agree with the local file.
pub(crate) async fn identify(client: &reqwest::Client, key: &str, files: &[LocalFile]) -> Result<HashMap<String, (u64, CfFile)>, String> {
    let mut wanted: Vec<u32> = files.iter().map(|file| file.fingerprint).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut found: HashMap<String, (u64, CfFile)> = HashMap::new();
    let mut ambiguous = HashSet::new();
    for chunk in wanted.chunks(100) {
        let answer: Response<FingerprintAnswer> =
            api_post(client, key, "fingerprints/432", &serde_json::json!({ "fingerprints": chunk })).await?;
        for matched in answer.data.exact_matches {
            let file = matched.file;
            if file.mod_id != matched.id || !(file.game_id == 0 || file.game_id == 432) {
                continue;
            }
            let Ok(expected) = expected_hashes(&file) else { continue };
            let Some(sha1) = expected.iter().find(|(algo, _)| *algo == 1).map(|(_, value)| value.as_str()) else {
                continue;
            };
            for local in files.iter().filter(|local| u64::from(local.fingerprint) == file.file_fingerprint) {
                if local.size == file.file_length && local.sha1.eq_ignore_ascii_case(sha1) {
                    if found.get(&local.name).is_some_and(|(other, _)| *other != matched.id) {
                        ambiguous.insert(local.name.clone());
                    }
                    found.insert(local.name.clone(), (matched.id, file.clone()));
                }
            }
        }
    }
    // The same bytes listed under two mods identify neither.
    found.retain(|name, _| !ambiguous.contains(name));
    Ok(found)
}
