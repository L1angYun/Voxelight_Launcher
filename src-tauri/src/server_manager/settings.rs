//! Recoverable publication of the two managed server settings files.

use super::{
    MAX_DEFINITION_BYTES, MAX_PROPERTIES_BYTES, SETTINGS_NOT_RESTORED, ServerDefinition,
    ServerSettings, StagedFile, definition_bytes, existing_properties, parse_definition,
    settings_from_properties, validate_settings,
};
use crate::{
    errors::server_manager::SETTINGS_RECOVERY,
    server_properties::{merge_fields, merge_settings, patch_properties},
    storage::{publish_archive_file, retry_transient_io, safe_join, sha256_bytes},
};
use serde::{Deserialize, Serialize};
use std::{fs, io::{ErrorKind, Read}, path::Path};

pub(super) const INTENT_FILE: &str = ".launcher-settings.pending";
const MAX_INTENT_BYTES: u64 = 16 * 1024;

/// A save that changes both files. Recovery rebuilds them from checked settings, never from
/// paths, launch arguments or EULA consent in the record.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    id: String,
    /// What the server ran with before the save, and after it.
    before: ServerSettings,
    after: ServerSettings,
}

/// The record, or none when it is damaged: it then says nothing about the save. One that cannot
/// be read right now is an error, so it stays for the next time.
fn read_intent(path: &Path) -> Result<Option<Intent>, String> {
    let mut text = String::new();
    let read = retry_transient_io(|| fs::File::open(path))
        .and_then(|file| file.take(MAX_INTENT_BYTES + 1).read_to_string(&mut text));
    match read {
        Err(error) if error.kind() != ErrorKind::InvalidData => return Err(SETTINGS_RECOVERY.into()),
        _ => {}
    }
    Ok(text.split_once('\n')
        .filter(|(digest, record)| sha256_bytes(record.as_bytes()) == *digest)
        .and_then(|(_, record)| serde_json::from_str::<Intent>(record).ok())
        .filter(|intent| validate_settings(&intent.after).is_ok()))
}

fn clear_intent(path: &Path) -> Result<(), String> {
    retry_transient_io(|| fs::remove_file(path)).map_err(|_| SETTINGS_RECOVERY.into())
}

fn output(
    definition: &ServerDefinition,
    previous: Option<&str>,
    current: &ServerSettings,
) -> Result<(Vec<u8>, String), String> {
    let text = patch_properties(previous.unwrap_or_default(), previous.map(|_| current), &definition.settings);
    if text.len() as u64 > MAX_PROPERTIES_BYTES {
        return Err("server.properties 过大".into());
    }
    let json = serde_json::to_vec_pretty(definition).map_err(|_| "服务端配置编码失败")?;
    if json.len() as u64 > MAX_DEFINITION_BYTES {
        return Err("服务端配置过大".into());
    }
    Ok((json, text))
}

/// Finishes a save that was cut off. Each of the two files is whole at every moment. A setting
/// that another program changed since then stays as it is, and nothing here keeps a server closed
/// for longer than its files are held.
pub(super) fn recover_settings(dir: &Path) -> Result<(), String> {
    let path = safe_join(dir, INTENT_FILE)?;
    if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
        return Ok(());
    }
    let json = definition_bytes(dir)?;
    let mut definition = parse_definition(dir, &json)?;
    let intent = read_intent(&path)?.filter(|intent| intent.id == definition.id);
    // server.json is published last: its new settings prove that both files were saved.
    if let Some(intent) = intent.filter(|intent| definition.settings != intent.after) {
        let previous = existing_properties(dir)?;
        let current = settings_from_properties(previous.as_deref().unwrap_or_default(), &definition.settings)?;
        definition.settings = merge_fields(&current, &intent.after, &intent.before).0;
        let (new_json, text) = output(&definition, previous.as_deref(), &current)?;
        if previous.as_deref() != Some(text.as_str()) {
            let file = StagedFile::prepare(dir, "server.properties", text.as_bytes())?;
            crate::test_points::at(dir, "settings-recovery");
            if existing_properties(dir)? != previous {
                return Err(SETTINGS_RECOVERY.into());
            }
            file.publish().map_err(|_| SETTINGS_RECOVERY)?;
        }
        if new_json != json {
            let file = StagedFile::prepare(dir, "server.json", &new_json)?;
            if definition_bytes(dir)? != json {
                return Err(SETTINGS_RECOVERY.into());
            }
            file.publish().map_err(|_| SETTINGS_RECOVERY)?;
        }
    }
    clear_intent(&path)
}

pub(super) fn save_settings(
    dir: &Path,
    draft: &ServerSettings,
    base: Option<&ServerSettings>,
) -> Result<ServerDefinition, String> {
    recover_settings(dir)?;
    let old_json = definition_bytes(dir)?;
    let mut definition = parse_definition(dir, &old_json)?;
    let previous = existing_properties(dir)?;
    let current = settings_from_properties(previous.as_deref().unwrap_or_default(), &definition.settings)?;
    let after = merge_settings(&current, draft, base)?;
    let stored = std::mem::replace(&mut definition.settings, after);
    let (json, text) = output(&definition, previous.as_deref(), &current)?;
    let properties = (previous.as_deref() != Some(text.as_str()))
        .then(|| StagedFile::prepare(dir, "server.properties", text.as_bytes())).transpose()?;
    let config = (stored != definition.settings)
        .then(|| StagedFile::prepare(dir, "server.json", &json)).transpose()?;
    // Reserve rollback space before publishing either file.
    let both = properties.is_some() && config.is_some();
    let rollback = previous.as_ref().filter(|_| both)
        .map(|old| StagedFile::prepare(dir, "server.properties", old.as_bytes())).transpose()?;
    // One file is replaced in one step, so only a save of both needs a record.
    let marker = if both {
        let intent = Intent { id: definition.id.clone(), before: current, after: definition.settings.clone() };
        let record = serde_json::to_string(&intent).map_err(|_| SETTINGS_RECOVERY)?;
        let bytes = format!("{}\n{record}", sha256_bytes(record.as_bytes()));
        if bytes.len() as u64 > MAX_INTENT_BYTES {
            return Err(SETTINGS_RECOVERY.into());
        }
        let marker = StagedFile::prepare(dir, INTENT_FILE, bytes.as_bytes())?;
        publish_archive_file(&marker.temp, &marker.target).map_err(|_| SETTINGS_RECOVERY)?;
        Some(marker)
    } else {
        None
    };
    let drop_marker = || marker.as_ref().map_or(Ok(()), |marker| clear_intent(&marker.target));
    crate::test_points::at(dir, "settings-intent");
    // Staging and syncing may have given another editor time to save.
    let verification = existing_properties(dir).and_then(|properties| {
        if properties != previous || definition_bytes(dir)? != old_json {
            return Err(SETTINGS_RECOVERY.to_owned());
        }
        Ok(())
    });
    if let Err(error) = verification {
        drop_marker()?;
        return Err(error);
    }
    if let Some(file) = &properties {
        if let Err(error) = file.publish() {
            drop_marker()?;
            return Err(error);
        }
    }
    crate::test_points::at(dir, "settings-properties");
    let Some(config) = config else { return Ok(definition) };
    if definition_bytes(dir)? != old_json {
        return Err(SETTINGS_RECOVERY.into());
    }
    if let Err(error) = config.publish() {
        if let Some(file) = properties {
            if existing_properties(dir)?.as_deref() != Some(text.as_str()) {
                return Err(SETTINGS_NOT_RESTORED.into());
            }
            let restored = match rollback {
                Some(old) => old.publish().is_ok(),
                None => fs::remove_file(&file.target).is_ok(),
            };
            if !restored {
                return Err(SETTINGS_NOT_RESTORED.into());
            }
        }
        drop_marker()?;
        return Err(error);
    }
    crate::test_points::at(dir, "settings-json");
    // Both files are saved. A record that stays behind is dropped the next time.
    let _ = drop_marker();
    Ok(definition)
}
