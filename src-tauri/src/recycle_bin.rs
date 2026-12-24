//! Moving a folder to the Windows recycle bin, and whether that drive has one.

use std::path::{Path, PathBuf};

#[cfg(test)]
pub(crate) type RecycleHook = Box<dyn FnMut(&Path, Option<isize>) -> Result<(), String>>;

#[cfg(test)]
pub(crate) fn set_recycle_hook(hook: Option<RecycleHook>) {
    RECYCLE_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
pub(crate) fn set_recycle_support_hook(
    hook: Option<Box<dyn FnMut(&Path) -> Result<(), String>>>,
) {
    RECYCLE_SUPPORT_HOOK.with(|slot| *slot.borrow_mut() = hook);
}

#[cfg(test)]
pub(crate) fn set_drive_type_hook(kind: Option<u32>) {
    DRIVE_TYPE_HOOK.with(|slot| slot.set(kind));
}

/// Stable reasons a Recycle Bin delete is refused or failed. They travel as
/// codes and the interface translates them; no reason text is built here.
pub(crate) const RECYCLE_NETWORK_SHARE: &str = "networkShare";
pub(crate) const RECYCLE_NO_BIN: &str = "noRecycleBin";
pub(crate) const RECYCLE_UNKNOWN_DRIVE: &str = "unknownDrive";
pub(crate) const RECYCLE_PATH_TOO_LONG: &str = "pathTooLong";
pub(crate) const RECYCLE_UNSUPPORTED_PATH: &str = "unsupportedPath";
#[cfg(any(not(windows), target_pointer_width = "32"))]
pub(crate) const RECYCLE_UNSUPPORTED_SYSTEM: &str = "unsupportedSystem";
pub(crate) const RECYCLE_SHELL_ERROR: &str = "shellError";
pub(crate) const RECYCLE_ABORTED: &str = "aborted";

#[cfg(windows)]
pub(crate) const DRIVE_NO_ROOT_DIR: u32 = 1;
#[cfg(windows)]
pub(crate) const DRIVE_REMOVABLE: u32 = 2;
#[cfg(windows)]
pub(crate) const DRIVE_FIXED: u32 = 3;
#[cfg(windows)]
pub(crate) const DRIVE_REMOTE: u32 = 4;

/// Only a fixed local drive has a Recycle Bin the shell moves folders into.
/// Removable media, optical drives and RAM disks have none: the shell would
/// ask whether to delete permanently, from a dialog shown while the delete
/// holds the operation lock. Refuse those before any delete instead.
#[cfg(windows)]
pub(crate) fn recycle_drive_verdict(kind: u32) -> Result<(), &'static str> {
    match kind {
        DRIVE_FIXED => Ok(()),
        DRIVE_REMOTE => Err(RECYCLE_NETWORK_SHARE),
        DRIVE_REMOVABLE => Err(RECYCLE_NO_BIN),
        0 | DRIVE_NO_ROOT_DIR => Err(RECYCLE_UNKNOWN_DRIVE),
        _ => Err(RECYCLE_NO_BIN),
    }
}

pub(crate) fn recycle_supported(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    {
        let hook = RECYCLE_SUPPORT_HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(mut hook) = hook {
            let result = hook(path);
            RECYCLE_SUPPORT_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
            return result;
        }
    }
    #[cfg(all(windows, target_pointer_width = "32"))]
    {
        let _ = path;
        return Err(RECYCLE_UNSUPPORTED_SYSTEM.into());
    }
    #[cfg(all(windows, not(target_pointer_width = "32")))]
    {
        #[link(name = "Kernel32")]
        unsafe extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let text = path.to_string_lossy();
        if text.starts_with(r"\\") && !text.starts_with(r"\\?\") {
            return Err(RECYCLE_NETWORK_SHARE.into());
        }
        let root = match path.components().next() {
            Some(std::path::Component::Prefix(prefix)) => match prefix.kind() {
                std::path::Prefix::Disk(letter) => {
                    format!("{}:\\", char::from(letter))
                }
                std::path::Prefix::VerbatimDisk(letter) => {
                    format!("{}:\\", char::from(letter))
                }
                std::path::Prefix::UNC(_, _) | std::path::Prefix::VerbatimUNC(_, _) => {
                    return Err(RECYCLE_NETWORK_SHARE.into())
                }
                _ => return Err(RECYCLE_UNKNOWN_DRIVE.into()),
            },
            _ => return Err(RECYCLE_UNKNOWN_DRIVE.into()),
        };
        #[cfg(test)]
        if let Some(kind) = DRIVE_TYPE_HOOK.with(std::cell::Cell::get) {
            return recycle_drive_verdict(kind).map_err(str::to_owned);
        }
        let mut wide: Vec<u16> = root.encode_utf16().collect();
        wide.push(0);
        let kind = unsafe { GetDriveTypeW(wide.as_ptr()) };
        recycle_drive_verdict(kind).map_err(str::to_owned)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err(RECYCLE_UNSUPPORTED_SYSTEM.into())
    }
}

/// The path handed to the shell: a plain DOS path, double-NUL terminated.
/// `SHFileOperationW` parses `pFrom` through the shell namespace, which does
/// not understand `\\?\` paths (send2trash and the trash crate strip the
/// prefix for the same reason), and it never takes a path of `MAX_PATH` or
/// more. A path the shell cannot take is refused with a reason code before
/// anything is deleted, so the interface offers the confirmed permanent delete.
#[cfg(windows)]
pub(crate) fn recycle_shell_path(path: &Path) -> Result<Vec<u16>, &'static str> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, Prefix};
    const MAX_PATH: usize = 260;
    // Both spellings go through to_process_path, which refuses names the
    // shell's plain-path parsing would read as a different file (trailing dots
    // or spaces, device names, "." and "..") instead of rewriting them.
    let verbatim = match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) => {
                let units: Vec<u16> = r"\\?\"
                    .encode_utf16()
                    .chain(path.as_os_str().encode_wide().map(|unit| {
                        if unit == u16::from(b'/') {
                            u16::from(b'\\')
                        } else {
                            unit
                        }
                    }))
                    .collect();
                PathBuf::from(std::ffi::OsString::from_wide(&units))
            }
            Prefix::VerbatimDisk(_) => path.to_path_buf(),
            Prefix::UNC(..) | Prefix::VerbatimUNC(..) => return Err(RECYCLE_NETWORK_SHARE),
            _ => return Err(RECYCLE_UNSUPPORTED_PATH),
        },
        _ => return Err(RECYCLE_UNSUPPORTED_PATH),
    };
    let plain = crate::storage::to_process_path(&verbatim).map_err(|_| RECYCLE_UNSUPPORTED_PATH)?;
    let disk = matches!(
        plain.components().next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_))
    );
    if !disk
        || !plain.has_root()
        || plain
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return Err(RECYCLE_UNSUPPORTED_PATH);
    }
    let mut wide: Vec<u16> = plain
        .as_os_str()
        .encode_wide()
        .map(|unit| if unit == u16::from(b'/') { u16::from(b'\\') } else { unit })
        .collect();
    while wide.len() > 3 && wide.last() == Some(&u16::from(b'\\')) {
        wide.pop();
    }
    if wide.contains(&0) {
        return Err(RECYCLE_UNSUPPORTED_PATH);
    }
    // MAX_PATH includes the terminating NUL.
    if wide.len() >= MAX_PATH {
        return Err(RECYCLE_PATH_TOO_LONG);
    }
    // SHFileOperation expects a list; keep the double NUL even for one path.
    wide.extend([0, 0]);
    Ok(wide)
}

#[cfg(all(windows, not(target_pointer_width = "32")))]
pub(crate) fn recycle_flags() -> u16 {
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_NOERRORUI: u16 = 0x0400;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_WANTNUKEWARNING: u16 = 0x4000;
    // WANTNUKEWARNING asks before anything is destroyed instead of recycled;
    // NOERRORUI keeps error dialogs from blocking the delete thread.
    FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_ALLOWUNDO | FOF_WANTNUKEWARNING
}

/// Move a directory to the Windows Recycle Bin. Paths that cannot be recycled
/// are refused with a coded reason before any delete; the interface then offers
/// the separately confirmed permanent delete. `owner` is the launcher window
/// that owns any dialog the shell still shows.
pub(crate) fn recycle_path(path: &Path, owner: Option<isize>) -> Result<(), String> {
    #[cfg(test)]
    {
        let hook = RECYCLE_HOOK.with(|slot| slot.borrow_mut().take());
        if let Some(mut hook) = hook {
            let result = hook(path, owner);
            RECYCLE_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
            return result;
        }
    }
    let unavailable =
        |reason: &str| format!("{}{reason}", crate::errors::INSTANCE_RECYCLE_UNAVAILABLE_PREFIX);
    recycle_supported(path).map_err(|reason| unavailable(&reason))?;
    #[cfg(all(windows, not(target_pointer_width = "32")))]
    {
        #[repr(C)]
        #[allow(non_snake_case)]
        struct ShFileOpStructW {
            hwnd: *mut std::ffi::c_void,
            wFunc: u32,
            pFrom: *const u16,
            pTo: *const u16,
            fFlags: u16,
            fAnyOperationsAborted: i32,
            hNameMappings: *mut std::ffi::c_void,
            lpszProgressTitle: *const u16,
        }
        #[link(name = "Shell32")]
        unsafe extern "system" {
            fn SHFileOperationW(operation: *mut ShFileOpStructW) -> i32;
        }
        const FO_DELETE: u32 = 3;
        let from = recycle_shell_path(path).map_err(unavailable)?;
        let mut operation = ShFileOpStructW {
            hwnd: owner.map_or(std::ptr::null_mut(), |hwnd| hwnd as *mut std::ffi::c_void),
            wFunc: FO_DELETE,
            pFrom: from.as_ptr(),
            pTo: std::ptr::null(),
            fFlags: recycle_flags(),
            fAnyOperationsAborted: 0,
            hNameMappings: std::ptr::null_mut(),
            lpszProgressTitle: std::ptr::null(),
        };
        // The source list is live and double-null terminated for the call.
        let result = unsafe { SHFileOperationW(&mut operation) };
        let failed =
            |reason: String| format!("{}{reason}", crate::errors::INSTANCE_RECYCLE_FAILED_PREFIX);
        if result != 0 {
            return Err(failed(format!("{RECYCLE_SHELL_ERROR}:0x{result:X}")));
        }
        if operation.fAnyOperationsAborted != 0 {
            return Err(failed(RECYCLE_ABORTED.to_owned()));
        }
        Ok(())
    }
    #[cfg(any(not(windows), target_pointer_width = "32"))]
    {
        let _ = owner;
        Err(unavailable(RECYCLE_UNSUPPORTED_SYSTEM))
    }
}

#[cfg(test)]
thread_local! {
    static RECYCLE_HOOK: std::cell::RefCell<Option<RecycleHook>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    static RECYCLE_SUPPORT_HOOK: std::cell::RefCell<Option<Box<dyn FnMut(&Path) -> Result<(), String>>>> =
        const { std::cell::RefCell::new(None) };
}

// A test can report a drive type, so the real support check runs for a
// removable or network drive the test machine does not have.
#[cfg(test)]
thread_local! {
    static DRIVE_TYPE_HOOK: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}
