//! What the receipt of an installed modpack says, and whether that pack can be updated.

use crate::{
    archives::archive_relative, errors::modpacks::LOCK_INVALID, file_inventory::FileRecord,
    instance_dependencies::dependencies,
    pack_lock::{LOCK, MAX_LOCK_BYTES, lock_bytes},
    pack_update_plan::Provided, storage::safe_join,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};
use std::{collections::BTreeMap, fs, io::{Read, Write}, path::Path};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PackLock {
    format_version: u32,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    source: Option<Value>,
    #[serde(default)]
    files: Vec<LockFile>,
    #[serde(default)]
    overrides: Vec<FileRecord>,
    /// Locks written before updates existed have no field: optional files
    /// were left out unless the user asked, so `false`.
    #[serde(default)]
    include_optional: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LockFile {
    path: String,
    sha1: String,
    /// Every Modrinth file has one; a CurseForge file may.
    #[serde(default)]
    sha512: Option<String>,
    size: u64,
    /// A CurseForge file's project and file.
    #[serde(default)]
    project_id: Option<u64>,
    #[serde(default)]
    file_id: Option<u64>,
}

/// A lock that names its project and version on Modrinth or CurseForge,
/// checked like any other input from disk.
pub(crate) struct ManagedPack {
    pub(crate) origin: PackOrigin,
    /// The origin's ids as text (CurseForge ids in decimal).
    pub(crate) project_id: String,
    pub(crate) version_id: String,
    pub(crate) version_number: String,
    pub(crate) dependencies: BTreeMap<String, String>,
    pub(crate) include_optional: bool,
    /// Lowercase path → (path, what the installed version provided).
    pub(crate) baseline: BTreeMap<String, (String, Provided)>,
    /// The lock's bytes, part of the plan's fingerprint.
    pub(crate) sha256: String,
}

pub(crate) enum Management {
    /// `noLock`, `legacyLock` (format 1), `noSource` (imported from a file, or
    /// a source this launcher does not update) or `invalidLock`.
    Unmanaged(&'static str),
    Managed(Box<ManagedPack>),
}

pub(crate) fn read_lock(directory: &Path) -> Management {
    match lock_bytes(directory) {
        Ok(bytes) => parse_lock(&bytes),
        Err(reason) => Management::Unmanaged(reason),
    }
}

pub(crate) fn parse_lock(bytes: &[u8]) -> Management {
    if bytes.len() as u64 > MAX_LOCK_BYTES {
        return Management::Unmanaged("invalidLock");
    }
    let Ok(lock) = serde_json::from_slice::<PackLock>(crate::storage::json_body(bytes)) else {
        return Management::Unmanaged("invalidLock");
    };
    match lock.format_version {
        1 => return Management::Unmanaged("legacyLock"),
        2 => {}
        _ => return Management::Unmanaged("invalidLock"),
    }
    let Some(source) = lock.source.clone() else { return Management::Unmanaged("noSource") };
    // A platform this launcher does not update is no source; a known one that
    // does not read is a broken lock.
    if !matches!(source.get("kind").and_then(Value::as_str), Some("modrinth" | "curseforge")) {
        return Management::Unmanaged("noSource");
    }
    let Ok(origin) = serde_json::from_value::<PackOrigin>(source) else {
        return Management::Unmanaged("invalidLock");
    };
    match managed(lock, origin, bytes) {
        Ok(pack) => Management::Managed(Box::new(pack)),
        Err(_) => Management::Unmanaged("invalidLock"),
    }
}

/// Every value from the lock is checked before it is used: ids, paths,
/// hashes, sizes and counts.
pub(crate) fn managed(lock: PackLock, origin: PackOrigin, bytes: &[u8]) -> Result<ManagedPack, String> {
    let (project_id, version_id, version_number) = match &origin {
        PackOrigin::Modrinth { project_id, version_id, version_number } => {
            identifier(project_id)?;
            identifier(version_id)?;
            (project_id.clone(), version_id.clone(), version_number.clone())
        }
        PackOrigin::Curseforge { project_id, file_id, version_number } => {
            curseforge_id(*project_id)?;
            curseforge_id(*file_id)?;
            (project_id.to_string(), file_id.to_string(), version_number.clone())
        }
    };
    if version_number.len() > 256 {
        return Err("整合包版本号过长".into());
    }
    dependencies(&lock.dependencies)?;
    if lock.files.len() > 20_000 || lock.overrides.len() > 100_000 {
        return Err("整合包锁文件条目过多".into());
    }
    let mut baseline = BTreeMap::new();
    for file in lock.files {
        archive_relative(&file.path)?;
        let invalid = || "整合包锁文件的文件记录无效".to_string();
        if !valid_hash(&file.sha1, 40) || file.size == 0 || file.size > MAX_ARCHIVE_BYTES {
            return Err(invalid());
        }
        if file.sha512.as_deref().is_some_and(|sha512| !valid_hash(sha512, 128)) {
            return Err(invalid());
        }
        let sha1 = file.sha1.to_ascii_lowercase();
        let provided = match &origin {
            PackOrigin::Modrinth { .. } => {
                let sha512 = file.sha512.as_deref().ok_or_else(invalid)?.to_ascii_lowercase();
                Provided::Download { sha1, sha512, size: file.size }
            }
            // CurseForge describes a file by SHA-1 and size (and its ids).
            PackOrigin::Curseforge { .. } => {
                file.project_id.map(curseforge_id).ok_or_else(invalid)??;
                file.file_id.map(curseforge_id).ok_or_else(invalid)??;
                Provided::Sha1Download { sha1, size: file.size }
            }
        };
        if baseline.insert(file.path.to_lowercase(), (file.path, provided)).is_some() {
            return Err("整合包锁文件路径重复".into());
        }
    }
    for record in lock.overrides {
        archive_relative(&record.relative)?;
        if !valid_hash(&record.sha256, 64) || record.size > MAX_ARCHIVE_BYTES {
            return Err("整合包锁文件的覆盖记录无效".into());
        }
        let provided = Provided::Override { sha256: record.sha256.to_ascii_lowercase(), size: record.size };
        if baseline.insert(record.relative.to_lowercase(), (record.relative, provided)).is_some() {
            return Err("整合包锁文件路径重复".into());
        }
    }
    Ok(ManagedPack {
        origin,
        project_id,
        version_id,
        version_number,
        dependencies: lock.dependencies,
        include_optional: lock.include_optional,
        baseline,
        sha256: format!("{:x}", Sha256::digest(bytes)),
    })
}

/// A CurseForge project or file id: 1..=u32::MAX, as the API uses.
pub(crate) fn curseforge_id(id: u64) -> Result<u64, String> {
    if id == 0 || id > u64::from(u32::MAX) {
        return Err("CurseForge 标识超出范围".into());
    }
    Ok(id)
}

pub(super) fn write_pack_lock(stage: &Path, payload: &Value) -> Result<FileRecord, String> {
    let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    match parse_lock(&bytes) {
        Management::Managed(_) => {}
        Management::Unmanaged("noSource") if payload.get("source").is_none() => {}
        _ => return Err(LOCK_INVALID.into()),
    }
    let path = safe_join(stage, LOCK)?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(&bytes).and_then(|()| file.sync_all()))
        .map_err(|e| e.to_string())?;
    Ok(FileRecord { relative: LOCK.into(), size: bytes.len() as u64, sha256: format!("{:x}", Sha256::digest(&bytes)) })
}

pub(crate) const MAX_ARCHIVE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

pub(crate) fn identifier(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err("整合包项目或版本标识无效".into());
    }
    Ok(())
}

pub(crate) fn valid_hash(value: &str, size: usize) -> bool {
    value.len() == size && value.bytes().all(|b| b.is_ascii_hexdigit())
}
pub(crate) fn hashes(path: &Path) -> Result<(String, String, u64), String> {
    hashes_controlled(path, &|| Ok(()), None)
}

pub(crate) fn hashes_controlled(
    path: &Path,
    checkpoint: &dyn Fn() -> Result<(), String>,
    mut sha256: Option<&mut Sha256>,
) -> Result<(String, String, u64), String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut a = Sha1::new();
    let mut b = Sha512::new();
    let mut size = 0;
    let mut buffer = [0u8; 128 * 1024];
    loop {
        checkpoint()?;
        let n = file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        a.update(&buffer[..n]);
        b.update(&buffer[..n]);
        #[cfg(test)]
        crate::test_points::at(path, "pack-hash-chunk");
        if let Some(hash) = &mut sha256 {
            hash.update(&buffer[..n]);
        }
    }
    Ok((
        format!("{:x}", a.finalize()),
        format!("{:x}", b.finalize()),
        size,
    ))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum PackOrigin {
    Modrinth {
        project_id: String,
        version_id: String,
        version_number: String,
    },
    Curseforge {
        project_id: u64,
        file_id: u64,
        version_number: String,
    },
}

impl PackOrigin {
    /// Only the platform's own manifest may carry its origin (a Modrinth index
    /// wins when both exist).
    pub(crate) fn matches_archive(&self, modrinth: bool, curse: bool) -> bool {
        match self {
            Self::Modrinth { .. } => modrinth,
            Self::Curseforge { .. } => curse && !modrinth,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LockedPackFile {
    pub(crate) path: String,
    pub(crate) sha1: String,
    pub(crate) sha512: String,
    pub(crate) size: u64,
    /// Set for files of a CurseForge manifest; Modrinth locks omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) project_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) file_id: Option<u64>,
    /// Used only to match the staged inventory; not part of the lock format.
    #[serde(skip)]
    pub(crate) sha256: String,
}
