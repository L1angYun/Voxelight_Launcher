//! The receipt a modpack leaves in the instance it installed.

use crate::storage::safe_join;
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path};


pub(crate) const LOCK: &str = ".launcher-pack.json";
pub(crate) const MAX_LOCK_BYTES: u64 = 16 * 1024 * 1024;

// None means the receipt could not be checked. Only an absent destination
// or a readable, different lock establishes that this installation is gone.
pub(crate) fn installed_lock_matches(directory: &Path, expected: &str) -> Option<bool> {
    if !directory.try_exists().ok()? {
        return Some(false);
    }
    let bytes = lock_bytes(directory).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)) == expected)
}

pub(crate) fn lock_bytes(directory: &Path) -> Result<Vec<u8>, &'static str> {
    let path = safe_join(directory, LOCK).map_err(|_| "invalidLock")?;
    let file = fs::File::open(&path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "noLock",
        _ => "invalidLock",
    })?;
    if !file.metadata().is_ok_and(|stat| stat.is_file()) {
        return Err("invalidLock");
    }
    let mut bytes = Vec::new();
    file.take(MAX_LOCK_BYTES + 1).read_to_end(&mut bytes).map_err(|_| "invalidLock")?;
    if bytes.len() as u64 > MAX_LOCK_BYTES {
        return Err("invalidLock");
    }
    Ok(bytes)
}
