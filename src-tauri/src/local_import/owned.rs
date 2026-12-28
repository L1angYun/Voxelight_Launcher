//! A replacement can have exactly the same bytes. Bind each copy to the file
//! created by this import and hold the checked handle through removal.

use crate::{
    content::reject_path_links,
    storage::{linked, retry_transient_io},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, ErrorKind, Read},
    path::Path,
};

#[cfg(windows)]
use std::mem::size_of_val;

// Device and file identifiers, creation time, then link count. A player
// linking the original back under the same name also changes this stamp.
pub(super) type Identity = [u64; 5];

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CopyStamp {
    pub identity: Identity,
    pub modified: std::time::SystemTime,
    pub sha256: String,
}

pub(super) enum Removal {
    Removed,
    Missing,
    Changed,
}

pub(super) fn open(path: &Path, create: bool, journal: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(create).create_new(create);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Request DELETE up front. Only the new journal needs to be renamed
        // while held. Do not share write access or follow a leaf reparse point.
        let access = 0x8000_0000 | 0x0001_0000 | if create { 0x4000_0000 } else { 0 };
        let share = if create && journal { 1 | 4 } else { 1 };
        options.access_mode(access).share_mode(share).custom_flags(0x0020_0000);
    }
    #[cfg(not(windows))]
    let _ = journal;
    retry_transient_io(|| options.open(path))
}

impl CopyStamp {
    pub(super) fn valid(&self) -> bool {
        self.identity[4] == 1 && self.sha256.len() == 64 && self.sha256.bytes().all(|c| c.is_ascii_hexdigit())
    }

    pub(super) fn check_source(&self, path: &Path) -> Result<(), String> {
        reject_path_links(path)?;
        let file = File::open(path).map_err(|e| e.to_string())?;
        if identity(&file).map_err(|e| e.to_string())? != self.identity {
            return Err("复制期间源资源发生变化，现有资源未覆盖".into());
        }
        Ok(())
    }

    pub(super) fn reclaim(&self, path: &Path) -> io::Result<Removal> {
        reject_path_links(path).map_err(io::Error::other)?;
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && !linked(&meta) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Removal::Missing),
            _ => return Err(ErrorKind::InvalidData.into()),
        }
        // An earlier open may have failed because a scanner held the file.
        // Check the actual handle returned after the last retry.
        let mut file = match open(path, false, false) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Removal::Missing),
            other => other?,
        };
        if identity(&file)? != self.identity || file.metadata()?.modified()? != self.modified {
            return Ok(Removal::Changed);
        }
        let mut hash = Sha256::new();
        let limit = 2 * 1024 * 1024 * 1024u64 + 1;
        if io::copy(&mut (&mut file).take(limit), &mut hash)? == limit
            || format!("{:x}", hash.finalize()) != self.sha256
        {
            return Ok(Removal::Changed);
        }
        remove(path, &file)?;
        Ok(Removal::Removed)
    }
}

#[cfg(windows)]
pub(super) fn identity(file: &File) -> io::Result<Identity> {
    use std::{
        ffi::c_void,
        os::windows::{fs::MetadataExt, io::AsRawHandle},
    };
    #[repr(C)]
    #[derive(Default)]
    struct StandardInfo {
        allocation: i64,
        size: i64,
        links: u32,
        pending: u8,
        directory: u8,
    }
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(handle: *mut c_void, class: i32, data: *mut c_void, size: u32) -> i32;
    }
    // FILE_ID_INFO is the volume serial followed by a 128-bit file id.
    const FILE_ID_INFO: i32 = 18;
    const FILE_STANDARD_INFO: i32 = 1;
    let mut id = [0u64; 3];
    let mut info = StandardInfo::default();
    let handle = file.as_raw_handle();
    // The open file and both correctly sized output buffers live for both calls.
    if unsafe {
        GetFileInformationByHandleEx(handle, FILE_ID_INFO, id.as_mut_ptr().cast(), size_of_val(&id) as u32) == 0
            || GetFileInformationByHandleEx(
                handle,
                FILE_STANDARD_INFO,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
            ) == 0
    } {
        return Err(io::Error::last_os_error());
    }
    let meta = file.metadata()?;
    if linked(&meta) || !meta.is_file() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok([id[0], id[1], id[2], meta.creation_time(), u64::from(info.links)])
}

#[cfg(windows)]
pub(super) fn remove(_path: &Path, file: &File) -> io::Result<()> {
    use std::{ffi::c_void, os::windows::io::AsRawHandle};
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn SetFileInformationByHandle(handle: *mut c_void, class: i32, data: *mut c_void, size: u32) -> i32;
    }
    const FILE_DISPOSITION_INFO: i32 = 4;
    let mut delete = 1i32;
    // Mark just this handle's file for deletion on close. A path-based retry
    // could delete an unrelated file installed under the same name.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FILE_DISPOSITION_INFO,
            (&raw mut delete).cast(),
            size_of_val(&delete) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
pub(super) fn identity(file: &File) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata()?;
    let birth = meta.created()?.duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?;
    Ok([meta.dev(), meta.ino(), birth.as_secs(), u64::from(birth.subsec_nanos()), meta.nlink()])
}

#[cfg(unix)]
pub(super) fn remove(path: &Path, file: &File) -> io::Result<()> {
    use crate::storage::publish_archive_file;
    // Move without replacement and verify the object actually moved, keeping
    // its original handle open so the inode cannot be reused during the move.
    let id = identity(file)?;
    let parked = path.with_file_name(format!(".launcher-import-{}.part", uuid::Uuid::new_v4()));
    publish_archive_file(path, &parked)?;
    let actual = fs::symlink_metadata(&parked).and_then(|meta| {
        if linked(&meta) || !meta.is_file() {
            return Err(ErrorKind::InvalidData.into());
        }
        identity(&File::open(&parked)?)
    });
    if !matches!(actual, Ok(current) if current == id) {
        publish_archive_file(&parked, path)?;
        return Err(ErrorKind::InvalidData.into());
    }
    if let Err(error) = fs::remove_file(&parked) {
        publish_archive_file(&parked, path)?;
        return Err(error);
    }
    Ok(())
}
