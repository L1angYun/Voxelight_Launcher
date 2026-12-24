//! The settings and the EULA file of a managed server.

use crate::{errors::server_manager::{EULA_NOT_RESTORED, SETTINGS_CONFLICT}, storage::safe_join};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::{Read, Write}, path::{Path, PathBuf}};

pub(crate) const EULA_URL: &str = "https://www.minecraft.net/en-us/eula";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerSettings {
    pub port: u16,
    pub max_players: u32,
    pub online_mode: bool,
    pub whitelist: bool,
    pub motd: String,
    pub difficulty: String,
    pub gamemode: String,
    pub view_distance: u32,
    pub max_memory_mb: u32,
    pub bind_address: String,
}
impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            port: 25565,
            max_players: 20,
            online_mode: true,
            whitelist: false,
            motd: "A Minecraft Server".into(),
            difficulty: "normal".into(),
            gamemode: "survival".into(),
            view_distance: 10,
            max_memory_mb: 2048,
            bind_address: String::new(),
        }
    }
}

pub(crate) struct StagedFile {
    pub(crate) temp: PathBuf,
    pub(crate) target: PathBuf,
}

impl StagedFile {
    pub(crate) fn prepare(dir: &Path, name: &str, bytes: &[u8]) -> Result<Self, String> {
        let target = safe_join(dir, name)?;
        let temp = safe_join(dir, &format!(".{}.tmp", uuid::Uuid::new_v4()))?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|_| "无法创建服务端配置文件")?;
        let staged = Self { temp, target };
        file.write_all(bytes).map_err(|_| "无法写入服务端配置")?;
        file.sync_all().map_err(|_| "无法同步服务端配置")?;
        Ok(staged)
    }

    pub(crate) fn publish(&self) -> Result<(), String> {
        fs::rename(&self.temp, &self.target).map_err(|_| "无法替换服务端配置".into())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temp);
    }
}

pub(crate) fn atomic_write(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    StagedFile::prepare(dir, name, bytes)?.publish()
}

pub(crate) fn validate_settings(settings: &ServerSettings) -> Result<(), String> {
    if settings.port == 0
        || !(1..=10000).contains(&settings.max_players)
        || !(2..=32).contains(&settings.view_distance)
        || !(512..=65536).contains(&settings.max_memory_mb)
    {
        return Err("端口、人数、视距或内存设置超出允许范围".into());
    }
    if !["peaceful", "easy", "normal", "hard"].contains(&settings.difficulty.as_str())
        || !["survival", "creative", "adventure", "spectator"].contains(&settings.gamemode.as_str())
    {
        return Err("难度或游戏模式无效".into());
    }
    if settings.motd.chars().count() > 256 || settings.motd.chars().any(char::is_control) {
        return Err("MOTD 最多 256 个字符，不能包含换行或控制字符".into());
    }
    if !settings.bind_address.is_empty()
        && settings.bind_address.parse::<std::net::IpAddr>().is_err()
    {
        return Err("监听地址必须留空或填写有效的 IP 地址".into());
    }
    Ok(())
}
pub(crate) const MAX_PROPERTIES_BYTES: u64 = 1024 * 1024;

pub(crate) fn read_property_text(reader: impl Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    reader.take(MAX_PROPERTIES_BYTES + 1).read_to_end(&mut bytes)
        .map_err(|_| "无法读取 server.properties")?;
    if bytes.len() as u64 > MAX_PROPERTIES_BYTES {
        return Err("server.properties 过大".into());
    }
    String::from_utf8(bytes).map_err(|_| "server.properties 不是有效 UTF-8 文本".into())
}

pub(crate) fn existing_properties(dir: &Path) -> Result<Option<String>, String> {
    let path = safe_join(dir, "server.properties")?;
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法读取 server.properties".into()),
    };
    let metadata = file.metadata().map_err(|_| "无法读取 server.properties")?;
    if !metadata.is_file() {
        return Err("无法读取 server.properties".into());
    }
    if metadata.len() > MAX_PROPERTIES_BYTES {
        return Err("server.properties 过大".into());
    }
    read_property_text(file).map(Some)
}

pub(crate) fn properties(dir: &Path) -> Result<String, String> {
    Ok(existing_properties(dir)?.unwrap_or_default())
}
pub(crate) fn property_pair(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_start();
    if trimmed.starts_with(['#', '!']) || trimmed.is_empty() {
        return None;
    }
    let index = trimmed.find(['=', ':'])?;
    Some((trimmed[..index].trim(), trimmed[index + 1..].trim_start()))
}
pub(crate) fn java_escape(value: &str) -> String {
    let mut output = String::new();
    for unit in value.encode_utf16() {
        match unit {
            92 => output.push_str("\\\\"),
            10 => output.push_str("\\n"),
            13 => output.push_str("\\r"),
            9 => output.push_str("\\t"),
            32 => output.push_str("\\ "),
            33..=126 => output.push(char::from_u32(unit as u32).unwrap()),
            _ => output.push_str(&format!("\\u{unit:04x}")),
        }
    }
    output
}
pub(crate) fn java_unescape(value: &str) -> Result<String, String> {
    let mut output = Vec::new();
    let mut chars = value.chars();
    while let Some(value) = chars.next() {
        if value != '\\' {
            let mut encoded = [0; 2];
            output.extend_from_slice(value.encode_utf16(&mut encoded));
            continue;
        }
        match chars.next() {
            Some('u') => {
                let digits: String = chars.by_ref().take(4).collect();
                if digits.len() != 4 {
                    return Err("Java 属性转义不完整".into());
                }
                output.push(u16::from_str_radix(&digits, 16).map_err(|_| "Java 属性转义无效")?);
            }
            Some('n') => output.push(10),
            Some('r') => output.push(13),
            Some('t') => output.push(9),
            Some(c) => {
                let mut encoded = [0; 2];
                output.extend_from_slice(c.encode_utf16(&mut encoded));
            }
            None => return Err("Java 属性转义不完整".into()),
        }
    }
    String::from_utf16(&output).map_err(|_| "Java 属性 Unicode 无效".into())
}
/// What a vanilla dedicated server runs with for a key server.properties
/// leaves out. Only the difficulty differs from a new server's settings.
pub(crate) fn vanilla_property_defaults() -> ServerSettings {
    ServerSettings { difficulty: "easy".into(), ..ServerSettings::default() }
}
pub(crate) fn settings_from_properties(text: &str, base: &ServerSettings) -> Result<ServerSettings, String> {
    let map: BTreeMap<_, _> = text.lines().filter_map(property_pair).collect();
    // A key the file leaves out runs with the vanilla server default, never
    // with an older saved value; only the heap size is the launcher's own setting.
    let mut result = ServerSettings { max_memory_mb: base.max_memory_mb, ..vanilla_property_defaults() };
    macro_rules! number {
        ($key:literal,$field:ident) => {
            if let Some(value) = map.get($key) {
                result.$field = java_unescape(value)?
                    .parse()
                    .map_err(|_| format!("{} 数字格式无效", $key))?;
            }
        };
    }
    macro_rules! boolean {
        ($key:literal,$field:ident) => {
            if let Some(value) = map.get($key) {
                result.$field = match java_unescape(value)?.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(format!("{} 必须是 true 或 false", $key)),
                };
            }
        };
    }
    number!("server-port", port);
    number!("max-players", max_players);
    number!("view-distance", view_distance);
    boolean!("online-mode", online_mode);
    boolean!("white-list", whitelist);
    if let Some(value) = map.get("motd") {
        result.motd = java_unescape(value)?;
    }
    if let Some(value) = map.get("difficulty") {
        result.difficulty = match java_unescape(value)?.trim() {
            "0" => "peaceful",
            "1" => "easy",
            "2" => "normal",
            "3" => "hard",
            other => other,
        }
        .into();
    }
    if let Some(value) = map.get("gamemode") {
        result.gamemode = match java_unescape(value)?.trim() {
            "0" => "survival",
            "1" => "creative",
            "2" => "adventure",
            "3" => "spectator",
            other => other,
        }
        .into();
    }
    if let Some(value) = map.get("server-ip") {
        result.bind_address = java_unescape(value)?.trim().into();
    }
    validate_settings(&result)?;
    Ok(result)
}
/// `current` with what `draft` changed since `base`, and the settings that were changed to
/// something else in the meantime. Those keep their current value.
pub(crate) fn merge_fields(
    current: &ServerSettings,
    draft: &ServerSettings,
    base: &ServerSettings,
) -> (ServerSettings, Vec<&'static str>) {
    let mut result = current.clone();
    let mut conflicts = Vec::new();
    macro_rules! merge {
        ($field:ident, $name:literal) => {
            if draft.$field != base.$field {
                if current.$field != base.$field && current.$field != draft.$field {
                    conflicts.push($name);
                } else {
                    result.$field = draft.$field.clone();
                }
            }
        };
    }
    merge!(port, "port");
    merge!(max_players, "maxPlayers");
    merge!(online_mode, "onlineMode");
    merge!(whitelist, "whitelist");
    merge!(motd, "motd");
    merge!(difficulty, "difficulty");
    merge!(gamemode, "gamemode");
    merge!(view_distance, "viewDistance");
    merge!(max_memory_mb, "maxMemoryMb");
    merge!(bind_address, "bindAddress");
    (result, conflicts)
}

pub(crate) fn merge_settings(
    current: &ServerSettings,
    draft: &ServerSettings,
    base: Option<&ServerSettings>,
) -> Result<ServerSettings, String> {
    let (result, conflicts) = merge_fields(current, draft, base.unwrap_or(current));
    if !conflicts.is_empty() {
        return Err(format!("{SETTINGS_CONFLICT}{}", conflicts.join(",")));
    }
    validate_settings(&result)?;
    Ok(result)
}

fn property_values(settings: &ServerSettings) -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("server-port", settings.port.to_string()),
        ("max-players", settings.max_players.to_string()),
        ("online-mode", settings.online_mode.to_string()),
        ("white-list", settings.whitelist.to_string()),
        ("motd", java_escape(&settings.motd)),
        ("difficulty", settings.difficulty.clone()),
        ("gamemode", settings.gamemode.clone()),
        ("view-distance", settings.view_distance.to_string()),
        ("server-ip", settings.bind_address.clone()),
    ])
}

pub(crate) fn update_properties(text: &str, settings: &ServerSettings) -> String {
    patch_properties(text, None, settings)
}

pub(crate) fn patch_properties(text: &str, current: Option<&ServerSettings>, settings: &ServerSettings) -> String {
    let mut values = property_values(settings);
    if let Some(current) = current {
        let old = property_values(current);
        values.retain(|key, value| old.get(key) != Some(value));
    }
    let mut updated = String::with_capacity(text.len());
    let mut written = std::collections::BTreeSet::new();
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    for line in text.split_inclusive('\n') {
        if let Some((key, _)) = property_pair(line) {
            if let Some(value) = values.get(key) {
                if written.insert(key) {
                    updated.push_str(key);
                    updated.push('=');
                    updated.push_str(value);
                    updated.push_str(&line[line.trim_end_matches(['\r', '\n']).len()..]);
                }
                continue;
            }
        }
        updated.push_str(line);
    }
    for (key, value) in values {
        if written.contains(key) {
            continue;
        }
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push_str(newline);
        }
        updated.push_str(&format!("{key}={value}{newline}"));
    }
    updated
}
pub(crate) fn eula_file_accepted(dir: &Path) -> bool {
    safe_join(dir, "eula.txt")
        .ok()
        .and_then(|path| {
            if fs::metadata(&path).ok()?.len() > 16384 {
                return None;
            }
            fs::read_to_string(path).ok()
        })
        .is_some_and(|text| {
            text.lines()
                .filter_map(property_pair)
                .filter(|(key, _)| *key == "eula")
                .last()
                .is_some_and(|(_, value)| value.trim() == "true")
        })
}

pub(crate) fn existing_eula(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::File::open(path) {
        Ok(file) => {
            let mut bytes = Vec::new();
            file.take(MAX_PROPERTIES_BYTES + 1).read_to_end(&mut bytes).map_err(|_| "无法读取服务端配置")?;
            if bytes.len() as u64 > MAX_PROPERTIES_BYTES {
                return Err("服务端配置过大".into());
            }
            Ok(Some(bytes))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("无法读取服务端配置".into()),
    }
}

pub(crate) fn eula_text(accepted: bool) -> String {
    format!("# Minecraft EULA: {EULA_URL}\neula={accepted}\n")
}

pub(crate) fn eula_files(dir: &Path, accepted: bool, existed: bool) -> Result<[PathBuf; 3], String> {
    let kind = if existed { "original" } else { "absent" };
    let name = format!(".launcher-eula-{accepted}.{kind}");
    Ok([
        safe_join(dir, &name)?, // Backups from older failed saves.
        safe_join(dir, &format!("{name}.staged"))?,
        safe_join(dir, &format!("{name}.pending"))?,
    ])
}

pub(crate) fn set_aside_eula(path: &Path) -> std::io::Result<()> {
    if path.try_exists()? {
        let mut saved = path.as_os_str().to_owned();
        saved.push(format!(".saved-{}", uuid::Uuid::new_v4()));
        crate::storage::retry_transient_io(|| crate::storage::publish_archive_file(path, Path::new(&saved)))?;
    }
    Ok(())
}

pub(crate) fn restore_eula(target: &Path, backup: &Path, existed: bool) -> std::io::Result<()> {
    crate::storage::retry_transient_io(|| {
        if existed { fs::rename(backup, target) } else { fs::remove_file(target) }
    })
}

/// Retry only the failed save's exact output. A later manual edit belongs to the user.
pub(crate) fn recover_eula_file(target: &Path, backup: &Path, accepted: bool, existed: bool) -> Result<(), String> {
    let failed = || format!("{EULA_NOT_RESTORED}{}", backup.display());
    let meta = match fs::symlink_metadata(backup) {
        Ok(meta) if meta.is_file() => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        _ => return Err(failed()),
    };
    if meta.len() > if existed { MAX_PROPERTIES_BYTES } else { 0 } {
        return Err(failed());
    }
    let current = existing_eula(target).map_err(|_| failed())?;
    if current.as_deref() == Some(eula_text(accepted).as_bytes()) {
        restore_eula(target, backup, existed).map_err(|_| failed())?;
        if existed {
            return Ok(());
        }
    } else {
        // The launcher may have stopped before publishing eula.txt.
        let original = if existed { existing_eula(backup).map_err(|_| failed())? } else { None };
        if current != original {
            return Err(failed());
        }
    }
    crate::storage::retry_transient_io(|| fs::remove_file(backup)).map_err(|_| failed())
}

pub(crate) fn recover_eula(dir: &Path) -> Result<(), String> {
    let target = safe_join(dir, "eula.txt")?;
    for accepted in [true, false] {
        for existed in [true, false] {
            let [legacy, backup, pending] = eula_files(dir, accepted, existed)?;
            recover_eula_file(&target, &legacy, accepted, existed)?;
            let failed = || format!("{EULA_NOT_RESTORED}{}", backup.display());
            if pending.try_exists().map_err(|_| failed())? {
                recover_eula_file(&target, &backup, accepted, existed)?;
                crate::storage::retry_transient_io(|| fs::remove_file(&pending)).map_err(|_| failed())?;
            }
        }
    }
    Ok(())
}
