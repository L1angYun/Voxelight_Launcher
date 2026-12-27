//! A folder that is filled first and moved into place when it is complete.

use uuid::Uuid;
use crate::storage::{checked_absolute, rename_owned_directory};
use std::{fs, path::{Path, PathBuf}};


pub(crate) fn set_directory_time(path: &Path, time: std::time::SystemTime) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.access_mode(0x100).custom_flags(0x02000000); // FILE_WRITE_ATTRIBUTES on a directory
    }
    options.open(path)?.set_modified(time)
}

#[cfg(test)]
pub(crate) fn age_directory(path: &Path, age: std::time::Duration) {
    set_directory_time(path, std::time::SystemTime::now() - age).unwrap();
}

#[cfg(test)]
pub(crate) fn make_directory_old(path: &Path) {
    age_directory(path, std::time::Duration::from_secs(25 * 3600));
}

// Own only a directory we created exclusively. Recursive removal on Drop skips
// a replaced root link and never guesses ownership of old leftover directories.
pub(crate) struct StagingDirectory(PathBuf, bool, Option<fs::File>);

pub(crate) fn stage_lock_options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0x1 | 0x2); // No unlink while a handle is open.
    }
    options
}

impl StagingDirectory {
    pub(crate) fn create(path: PathBuf) -> Result<Self, String> {
        Self::create_inner(path, false)
    }

    /// A sibling lock stays out of the inventory and can remain open through
    /// the final directory rename on Windows.
    pub(crate) fn create_locked(path: PathBuf) -> Result<Self, String> {
        Self::create_inner(path, true)
    }

    fn create_inner(path: PathBuf, locked: bool) -> Result<Self, String> {
        checked_absolute(&path)?;
        let parent = path.parent().ok_or("暂存目录无效")?;
        fs::create_dir_all(parent).map_err(|e| format!("无法创建暂存父目录：{e}"))?;
        let lock = if locked {
            let file = stage_lock_options().create_new(true).open(path.with_extension("lock"))
                .map_err(|e| format!("无法创建独立暂存目录：{e}"))?;
            file.try_lock().map_err(|e| format!("无法创建独立暂存目录：{e}"))?;
            Some(file)
        } else {
            None
        };
        if let Err(e) = fs::create_dir(&path) {
            if lock.is_some() {
                drop(lock);
                let _ = fs::remove_file(path.with_extension("lock"));
            }
            return Err(format!("无法创建独立暂存目录：{e}"));
        }
        Ok(Self(path, true, lock))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// The sibling lock, open while this stage is locked.
    pub(crate) fn lock_file(&mut self) -> Option<&mut fs::File> {
        self.2.as_mut()
    }

    /// What a crash does: the lock is free while the folder stays.
    #[cfg(test)]
    pub(crate) fn unlock(&mut self) {
        drop(self.2.take());
    }

    pub(crate) fn preserve(&mut self) {
        self.1 = false;
    }

    /// Transfer cleanup responsibility to the new name until the caller commits.
    pub(crate) fn publish_owned(mut self, target: PathBuf) -> std::io::Result<Self> {
        self.publish(&target)?;
        Ok(Self(target, true, None))
    }

    /// Publishing does not imply that this guard still owns the old name. If
    /// the final move fails, preserve the finished recovery copy at that name.
    pub(crate) fn publish(&mut self, target: &Path) -> std::io::Result<()> {
        self.preserve();
        rename_owned_directory(self.path(), target)
    }
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        if checked_absolute(&self.0).is_err() {
            return;
        }
        if self.1 {
            let _ = fs::remove_dir_all(&self.0);
        }
        if self.2.is_some() && matches!(self.0.try_exists(), Ok(false)) {
            drop(self.2.take());
            let _ = fs::remove_file(self.0.with_extension("lock"));
        }
    }
}

pub(crate) fn stage_token(name: &str, prefix: &str) -> Option<Uuid> {
    let suffix = name.strip_prefix(prefix)?;
    let token = Uuid::parse_str(suffix).ok()?;
    (suffix == token.to_string()).then_some(token)
}

pub(crate) fn old_stage(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age > std::time::Duration::from_secs(24 * 60 * 60))
}
