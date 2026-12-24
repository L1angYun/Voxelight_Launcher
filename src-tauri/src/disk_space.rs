//! How much room a drive has left.

use crate::{errors::adopt::SOURCE_NO_SPACE_PREFIX, game_folders::MIB};
use std::path::Path;

/// Free bytes the current user may write on the drive holding `directory`
/// (an existing folder), or `None` when it cannot be read. The archive write
/// then still fails safely and removes its partial file.
#[cfg(windows)]
pub(crate) fn available_space(directory: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available_to_caller: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
    let mut wide = directory.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.is_empty() || wide.contains(&0) {
        return None;
    }
    if wide.last() != Some(&u16::from(b'\\')) {
        wide.push(u16::from(b'\\'));
    }
    wide.push(0);
    let mut available = 0u64;
    // A live, terminated UTF-16 string and one writable output; the two
    // totals are optional and passed as null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

#[cfg(not(windows))]
pub(crate) fn available_space(_directory: &Path) -> Option<u64> {
    None
}

/// Left free on the game folder's drive, so an import never fills it.
pub(crate) const IMPORT_SPACE_RESERVE: u64 = 64 * MIB;

/// `available` is what the destination drive reports. A shortfall is refused
/// before anything is copied, and keeps a reserve free as the backup path does.
pub(crate) fn require_import_space(needed: u64, available: Option<u64>) -> Result<(), String> {
    let Some(available) = available else {
        return Ok(());
    };
    let needed = needed.saturating_add(IMPORT_SPACE_RESERVE);
    if needed > available {
        return Err(format!("{SOURCE_NO_SPACE_PREFIX}{needed}\t{available}"));
    }
    Ok(())
}
