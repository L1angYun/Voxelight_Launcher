//! What a launch leaves behind for the next look at it: the patched library it
//! used and the state of the log files around it.

use crate::storage::safe_join;
use serde::Serialize;
use std::{io::{self, Read, Seek}, path::Path, time::SystemTime};

pub(crate) fn source_url() -> String {
    concat!(env!("CARGO_PKG_REPOSITORY"), "/tree/main/third-party/lwjgl").to_owned()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct PatchedLwjgl {
    pub version: String,
    pub sha256: String,
}

impl PatchedLwjgl {
    pub(crate) fn disclosure(&self) -> String {
        format!(
            "Using Voxelight patched lwjgl.dll (LWJGL {}, SHA-256 {}). Source: {}",
            self.version, self.sha256, crate::launch_files::source_url(),
        )
    }

    // The saved hash belongs to that launch, even after an update changes the
    // bundle. Ignore malformed metadata without discarding a whole game record.
    pub(crate) fn deserialize_optional<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Self>, D::Error> {
        let value = serde::Deserialize::deserialize(deserializer)?;
        Ok(serde_json::from_value::<Self>(value).ok().filter(|build| {
            build.version.split('.').count() == 3
                && build.version.split('.').all(|s| !s.is_empty() && s.len() <= 3 && s.bytes().all(|c| c.is_ascii_digit()))
                && build.sha256.len() == 64
                && build.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        }))
    }
}

#[derive(Clone, Debug, Default, Serialize, serde::Deserialize)]
pub(crate) struct SessionFiles {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) directory: Option<String>,
    pub(crate) before: Option<LaunchFiles>,
    pub(crate) after: Option<LaunchFiles>,
}

#[derive(Clone, Debug, Default, Serialize, serde::Deserialize)]
pub(crate) struct LaunchFiles {
    pub latest: Option<FileStamp>,
    reports: Option<std::collections::BTreeMap<String, FileStamp>>,
}

pub(crate) const ROUNDING: std::time::Duration = std::time::Duration::from_secs(2);

pub(crate) fn native_crash_file(name: &str) -> bool {
    name.starts_with("hs_err_pid") && name.ends_with(".log")
}

impl LaunchFiles {
    pub(crate) fn capture(directory: &Path, now: SystemTime) -> Self {
        Self { latest: latest_stamp(directory), reports: Self::reports(directory, now) }
    }

    /// The game's crash reports, and the files Java writes beside them when it crashes itself.
    fn reports(directory: &Path, now: SystemTime) -> Option<std::collections::BTreeMap<String, FileStamp>> {
        let mut reports = std::collections::BTreeMap::new();
        for (folder, report) in [
            (safe_join(directory, "crash-reports").ok()?, (|name| name.ends_with(".txt")) as fn(&str) -> bool),
            (directory.to_owned(), native_crash_file),
        ] {
            let entries = match std::fs::read_dir(folder) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            for entry in entries {
                let entry = entry.ok()?;
                // Older files cannot overlap the launch, even with coarse timestamps.
                if report(&entry.file_name().to_string_lossy()) && entry.file_type().ok()?.is_file()
                    && entry.metadata().ok()?.modified().ok()? >= now - ROUNDING
                {
                    reports.insert(entry.file_name().into_string().ok()?, file_stamp(&entry.path(), DIAGNOSTIC_TAIL_BYTES)?);
                }
            }
        }
        Some(reports)
    }

    pub(crate) fn unchanged(&self, path: &Path, log: bool) -> Option<bool> {
        let old = if log {
            self.latest.as_ref()
        } else {
            self.reports.as_ref()?.get(path.file_name()?.to_str()?)
        };
        let limit = if log { GAME_LOG_TAIL_BYTES } else { DIAGNOSTIC_TAIL_BYTES };
        Some(old.is_some_and(|stamp| file_stamp(path, limit).is_some_and(|now| stamp.unchanged(&now))))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub(crate) struct FileStamp {
    modified: chrono::DateTime<chrono::Utc>,
    created: Option<chrono::DateTime<chrono::Utc>>,
    pub(crate) size: u64,
    pub(crate) tail: Option<String>,
}

impl FileStamp {
    pub(crate) fn unchanged(&self, other: &Self) -> bool {
        // A sharing lock can prevent sampling one tail. Losing or regaining
        // read access alone does not establish that the file was rewritten.
        self.modified == other.modified && self.created == other.created && self.size == other.size
            && self.tail.as_ref().zip(other.tail.as_ref()).is_none_or(|(a, b)| a == b)
    }
}

pub(crate) fn tail_hash(file: &mut std::fs::File, end: u64, limit: u64) -> Option<String> {
    // Include the byte that tells read_tail_lines whether its first line is complete.
    let count = end.min(limit + 1);
    file.seek(io::SeekFrom::Start(end - count)).ok()?;
    let mut bytes = vec![0; count as usize];
    file.read_exact(&mut bytes).ok()?;
    Some(crate::storage::sha256_bytes(&bytes))
}

pub(crate) fn file_stamp(path: &Path, limit: u64) -> Option<FileStamp> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || crate::storage::linked(&metadata) {
        return None;
    }
    // A replacement on a coarse filesystem can even have the same size and timestamps.
    let size = metadata.len();
    let tail = std::fs::File::open(path).ok().and_then(|mut file| tail_hash(&mut file, size, limit));
    Some(FileStamp {
        modified: metadata.modified().ok()?.into(),
        created: metadata.created().ok().map(Into::into),
        size,
        tail,
    })
}

pub(crate) fn latest_stamp(root: &Path) -> Option<FileStamp> {
    file_stamp(&safe_join(root, "logs/latest.log").ok()?, GAME_LOG_TAIL_BYTES)
}

pub(crate) const DIAGNOSTIC_TAIL_BYTES: u64 = 256 * 1024;

pub(crate) const GAME_LOG_TAIL_BYTES: u64 = 2 * 1024 * 1024;
