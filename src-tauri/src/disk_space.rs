//! How much room a drive has left.

use crate::{
    errors::{adopt::SOURCE_NO_SPACE_PREFIX, instances::{BACKUP_NO_SPACE_AVAILABLE, BACKUP_NO_SPACE_NEEDED, BACKUP_NO_SPACE_PREFIX}},
    game_folders::MIB,
};
use std::{cell::Cell, fs::File, io::{self, ErrorKind, Seek, SeekFrom, Write}, path::Path};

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

/// Nobody knows beforehand how small an archive gets, so no estimate refuses one. Writing it stops
/// instead before the drive in `folder` is full.
pub(crate) struct ArchiveSpace<'a> {
    folder: &'a Path,
    free_space: &'a dyn Fn(&Path) -> Option<u64>,
    full: Cell<bool>,
}

pub(crate) struct ArchiveFile<'a> {
    file: File,
    space: &'a ArchiveSpace<'a>,
    unchecked: u64,
}

impl<'a> ArchiveSpace<'a> {
    /// What an archive writes between two looks at the drive. One smaller than this always gets its try.
    pub(crate) const STEP: u64 = 8 * MIB;

    pub(crate) fn new(folder: &'a Path, free_space: &'a dyn Fn(&Path) -> Option<u64>) -> Self {
        Self { folder, free_space, full: Cell::new(false) }
    }

    pub(crate) fn file(&'a self, file: File) -> ArchiveFile<'a> {
        ArchiveFile { file, space: self, unchecked: 0 }
    }

    /// Says what was missing when the drive ended the archive. `content` is the size of the files
    /// in it, and the unfinished archive is gone by now.
    pub(crate) fn explain<E: From<String>>(&self, content: u64, error: E) -> E {
        if !self.full.get() {
            return error;
        }
        let needed = content.saturating_add(IMPORT_SPACE_RESERVE).div_ceil(MIB);
        let available = (self.free_space)(self.folder).unwrap_or(0) / MIB;
        format!("{BACKUP_NO_SPACE_PREFIX}{BACKUP_NO_SPACE_NEEDED}{needed}{BACKUP_NO_SPACE_AVAILABLE}{available} MB").into()
    }
}

impl ArchiveFile<'_> {
    pub(crate) fn sync_all(&self) -> io::Result<()> {
        self.file.sync_all()
    }
}

impl Write for ArchiveFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.unchecked >= ArchiveSpace::STEP {
            self.unchecked = 0;
            if (self.space.free_space)(self.space.folder).is_some_and(|free| free < IMPORT_SPACE_RESERVE) {
                self.space.full.set(true);
                return Err(ErrorKind::StorageFull.into());
            }
        }
        let written = self.file.write(bytes).inspect_err(|error| {
            if error.kind() == ErrorKind::StorageFull {
                self.space.full.set(true);
            }
        })?;
        self.unchecked += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for ArchiveFile<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}
