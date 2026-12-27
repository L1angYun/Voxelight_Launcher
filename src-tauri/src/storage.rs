use crate::errors::instances::LINKS_REFUSED;
use sha2::{Digest, Sha256};
use std::{fs, io::{self, Read}, path::{Component, Path, PathBuf}};

pub(crate) fn explicit_data_directory(dedicated: Option<PathBuf>, legacy: Option<PathBuf>) -> Option<PathBuf> {
    dedicated
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| legacy.filter(|path| !path.as_os_str().is_empty()))
}

pub(crate) fn select_data_directory(
    dedicated: Option<PathBuf>,
    legacy: Option<PathBuf>,
    local: Option<PathBuf>,
) -> Result<PathBuf, String> {
    explicit_data_directory(dedicated, legacy)
        .or_else(|| local.map(|path| path.join("dev.voxelight.launcher")))
        .ok_or_else(|| "无法定位用户数据目录".into())
}

pub(crate) fn data_directory() -> Result<PathBuf, String> {
    select_data_directory(
        std::env::var_os("VOXELIGHT_LAUNCHER_DATA_DIR").map(PathBuf::from),
        std::env::var_os("MINECRAFT_LAUNCHER_DATA_DIR").map(PathBuf::from),
        dirs::data_local_dir(),
    )
}

fn windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || matches!(
            stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")),
            Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        )
}

/// Java and other child processes use ordinary DOS or UNC paths. Keep the
/// canonical form for identity checks, but do not put a verbatim path on a
/// command line or pass it as the child working directory.
pub(crate) fn to_process_path(path: &Path) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use std::path::{Component, Prefix};

        if let Some(Component::Prefix(prefix)) = path.components().next() {
            let units = path.as_os_str().encode_wide();
            let ordinary: Vec<u16> = match prefix.kind() {
                Prefix::VerbatimDisk(_) => units.skip(4).collect(),
                Prefix::VerbatimUNC(..) => [b'\\' as u16; 2].into_iter().chain(units.skip(8)).collect(),
                Prefix::Verbatim(_) | Prefix::DeviceNS(_) => {
                    return Err("不能将 Windows 设备路径用作启动器目录或进程参数。".into());
                }
                _ => return Ok(path.to_owned()),
            };
            // Ordinary Windows paths can reinterpret these names. Never
            // silently target a different file when removing verbatim syntax.
            let extended_tail = path.components().skip(1);
            if extended_tail.into_iter().any(|part| match part {
                Component::Normal(name) => {
                    name.encode_wide().last().is_some_and(|c| c == b'.' as u16 || c == b' ' as u16)
                        || name.encode_wide().any(|c| c == b'/' as u16)
                        || windows_device_name(&name.to_string_lossy())
                }
                Component::CurDir | Component::ParentDir => true,
                _ => false,
            }) {
                return Err("此 Windows 扩展路径无法安全转换为普通路径。".into());
            }
            return Ok(PathBuf::from(OsString::from_wide(&ordinary)));
        }
    }
    Ok(path.to_owned())
}

pub(crate) fn process_path_text(path: &Path) -> Result<String, String> {
    to_process_path(path)?.into_os_string().into_string()
        .map_err(|_| "Java 路径无法表示为文本。".into())
}

pub(crate) fn display_profile_path(directory: &Path) -> String {
    to_process_path(directory).as_deref().unwrap_or(directory).display().to_string()
}

/// Compare a stored path with a newly chosen one. Profiles written before the
/// verbatim prefix was stripped may still carry `\\?\C:\...`; that is the same
/// choice as `C:\...` and must not trigger a new permission prompt. Nothing
/// else is ignored: a folder can be case-sensitive, so another spelling is
/// another file and goes through the grant again.
pub(crate) fn same_profile_path(left: &str, right: &str) -> bool {
    display_profile_path(Path::new(left.trim())) == display_profile_path(Path::new(right.trim()))
}

pub(crate) fn same_optional_profile_path(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => same_profile_path(left, right),
        (None, None) => true,
        _ => false,
    }
}

/// Return the JSON body without a single optional byte-order mark at offset zero.
/// Use the original bytes for stamps and other comparisons against the file on disk.
pub(crate) fn json_body(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

pub fn valid_username(name: &str) -> bool {
    (3..=16).contains(&name.len()) && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

pub fn offline_uuid(username: &str) -> String {
    let mut bytes = md5::compute(format!("OfflinePlayer:{username}")).0;
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).simple().to_string()
}

pub(crate) const MAX_ID_BYTES: usize = 160;

pub fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > MAX_ID_BYTES
        || id == "."
        || id == ".."
        || id.ends_with(['.', ' '])
        || id
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || windows_device_name(id)
    {
        return Err("无效的版本或目录标识".into());
    }
    Ok(())
}

/// Antivirus scanners briefly open a file they have just inspected without
/// sharing delete. A rename or delete that collides with that handle is
/// transient; a real lock (the game holding instance files) stays for every
/// attempt. Retries are short and bounded, so a genuine lock still reports the
/// original error.
pub(crate) fn retry_transient_io<T>(action: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    retry_io(transient_io_error, action)
}

/// Removes a folder whose files were just deleted. Windows still lists a
/// deleted file while a scanner has it open, so the empty folder can refuse
/// for a moment; a folder that really holds something keeps refusing.
pub(crate) fn remove_emptied_dir(path: &Path) -> std::io::Result<()> {
    retry_io(
        |error| transient_io_error(error) || error.kind() == std::io::ErrorKind::DirectoryNotEmpty,
        || std::fs::remove_dir(path),
    )
}

#[cfg(all(test, windows))]
thread_local! {
    pub(crate) static ON_SHARING_VIOLATION: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    static TRANSIENT_LOCK: std::cell::Cell<Option<fs::File>> = const { std::cell::Cell::new(None) };
}

/// Keep a real Windows file lock until this thread hits a sharing violation.
/// Require a retry even on machines where a sleeping worker would run early.
#[cfg(all(test, windows))]
pub(crate) fn with_transient_lock<T>(file: fs::File, action: impl FnOnce() -> T) -> T {
    assert!(TRANSIENT_LOCK.replace(Some(file)).is_none());
    let result = action();
    assert!(TRANSIENT_LOCK.take().is_none(), "expected a sharing violation before retry");
    result
}

fn retry_io<T>(
    transient: impl Fn(&std::io::Error) -> bool,
    mut action: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    const ATTEMPTS: usize = 6;
    let mut wait = std::time::Duration::from_millis(2);
    for attempt in 1..=ATTEMPTS {
        match action() {
            Ok(value) => return Ok(value),
            Err(error) if attempt < ATTEMPTS && transient(&error) => {
                #[cfg(all(test, windows))]
                if error.raw_os_error() == Some(32) {
                    drop(TRANSIENT_LOCK.take());
                    let action = ON_SHARING_VIOLATION.take();
                    if let Some(action) = action { action(); }
                }
                std::thread::sleep(wait);
                wait = (wait * 2).min(std::time::Duration::from_millis(40));
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

fn transient_io_error(error: &std::io::Error) -> bool {
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(5 | 32 | 33)) {
        return true;
    }
    matches!(
        error.kind(),
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::WouldBlock
    )
}

/// Whether a relative path may be used below any root. Looks only at the text:
/// an archive has tens of thousands of names, and none of them is on disk yet.
pub(crate) fn safe_relative(relative: &str) -> Result<&Path, String> {
    if relative.contains('\\') || relative.contains(':') || relative.is_empty() {
        return Err("资源路径不安全".into());
    }
    let path = Path::new(relative);
    if path
        .components()
        .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err("资源路径越界".into());
    }
    for component in path.components() { validate_id(&component.as_os_str().to_string_lossy())?; }
    Ok(path)
}

pub fn safe_join(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let mut target = root.to_path_buf();
    for component in safe_relative(relative)?.components() {
        target.push(component);
        if let Ok(metadata) = fs::symlink_metadata(&target) {
            let mut is_link = metadata.file_type().is_symlink();
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                is_link |= metadata.file_attributes() & 0x400 != 0;
            }
            if is_link {
                return Err("拒绝通过符号链接或目录联接写入资源".into());
            }
        }
    }
    Ok(target)
}

pub fn runtime_temp_directory(root: &Path) -> Result<PathBuf, String> {
    let directory = safe_join(root, ".launcher-temp")?;
    fs::create_dir_all(&directory)
        .map_err(|error| format!("无法创建 Java 临时目录 {}：{error}", directory.display()))?;
    Ok(directory)
}

/// Function bodies as executable source for order assertions: line comments
/// are dropped, so a commented-out guard no longer satisfies the search.
#[cfg(test)]
pub(crate) fn executable_source(text: &str) -> String {
    text.lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What `list` still names after a moment. Windows lists a deleted file until a
/// scanner lets go of it, so a test looks again before it calls one left behind.
#[cfg(test)]
pub(crate) fn left_behind(list: impl Fn() -> Vec<String>) -> Vec<String> {
    for _ in 0..40 {
        if list().is_empty() {
            return Vec::new();
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    list()
}

#[cfg(test)]
pub(crate) fn test_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        // Fixtures use local URLs outside the release clients' allowlists.
        .redirect(crate::request_pacing::redirect_policy(|_, _| true, "too many redirects", "untrusted redirect"))
        .build()
        .expect("test HTTP client without proxy")
}

/// Normalize a validated game root even if the final version/instance directory
/// has not been created. Canonicalize the nearest existing ordinary ancestor.
pub(crate) fn canonical_game_directory(path: &Path) -> Result<PathBuf, String> {
    let checked = checked_absolute(path)?;
    canonical_existing_ancestor(&checked)
}

/// Only the configured root may follow junctions/symlinks. Descendants selected
/// by IDs or archive paths still go through checked_absolute / safe_join.
pub(crate) fn configured_game_root(path: &Path) -> Result<PathBuf, String> {
    validate_absolute_syntax(path)?;
    crate::storage::to_process_path(path)?;
    checked_absolute(&crate::storage::to_process_path(&canonical_existing_ancestor(path)?)?)
}

/// Inputs are absolute and expressed using the same prefix syntax. On Windows
/// the filesystem's canonical spelling takes precedence; fold ordinary ASCII
/// path case when comparing alternate persisted spellings.
pub(crate) fn directory_tail<'a>(child: &'a Path, parent: &Path) -> Option<&'a Path> {
    let mut child = child.components();
    for parent in parent.components() {
        let part = child.next()?;
        #[cfg(windows)]
        let equal = part.as_os_str().eq_ignore_ascii_case(parent.as_os_str());
        #[cfg(not(windows))]
        let equal = part == parent;
        if !equal { return None; }
    }
    Some(child.as_path())
}

pub(crate) fn canonical_existing_ancestor(path: &Path) -> Result<PathBuf, String> {
    let mut current = path;
    let mut missing = Vec::new();
    loop {
        match std::fs::metadata(current) {
            Ok(metadata) if metadata.is_dir() => {
                let mut identity = current.canonicalize().map_err(|e| format!("无法解析游戏目录：{e}"))?;
                for name in missing.into_iter().rev() {
                    identity.push(name);
                }
                return Ok(identity);
            }
            Ok(_) => return Err("游戏目录不是目录".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // A dangling link is not a missing directory that we may create.
                if std::fs::symlink_metadata(current).is_ok() {
                    return Err(format!("无法解析游戏目录：{error}"));
                }
                // Nothing above is left: the drive or the share itself is away.
                let (Some(name), Some(parent)) = (current.file_name(), current.parent()) else {
                    return Err(format!(
                        "{}{}", crate::errors::GAME_FOLDER_UNAVAILABLE_PREFIX, crate::errors::GAME_FOLDER_DRIVE_MISSING
                    ));
                };
                missing.push(name);
                current = parent;
            }
            Err(error) => return Err(format!("无法访问游戏目录：{error}")),
        }
    }
}

pub(crate) fn same_canonical_directory(path: &Path, active: &Path) -> bool {
    // RunningGame stores an ordinary path for display. Convert it back to
    // the identity form when comparing a process with an operation target.
    let active = active.canonicalize().unwrap_or_else(|_| active.to_path_buf());
    #[cfg(windows)]
    { path.to_string_lossy().eq_ignore_ascii_case(&active.to_string_lossy()) }
    #[cfg(not(windows))]
    { path == active }
}

pub(crate) fn linked(metadata: &fs::Metadata) -> bool {
    let is_link = metadata.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return is_link || metadata.file_attributes() & 0x400 != 0;
    }
    #[cfg(not(windows))]
    is_link
}

pub(crate) fn validate_absolute_syntax(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("文件或目录必须使用绝对路径".into());
    }
    for part in path.components() {
        if matches!(
            part,
            std::path::Component::ParentDir | std::path::Component::CurDir
        ) {
            return Err("路径不能包含 . 或 ..".into());
        }
    }
    Ok(())
}

/// Validate absolute user paths and reject links/junctions without following their targets.
pub(crate) fn checked_absolute(path: &Path) -> Result<PathBuf, String> {
    validate_absolute_syntax(path)?;
    for part in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(part) {
            let mut link = metadata.file_type().is_symlink();
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                link |= metadata.file_attributes() & 0x400 != 0;
            }
            if link {
                return Err(LINKS_REFUSED.into());
            }
        }
    }
    Ok(path.to_owned())
}

// Planned insertion in instances.rs, after checked_absolute.
// Use only with verified absolute siblings, within an operation lock.
#[cfg(windows)]
pub(crate) fn rename_owned_directory(source: &Path, target: &Path) -> std::io::Result<()> {
    #[link(name = "Kernel32")]
    unsafe extern "system" {
        fn MoveFileW(source: *const u16, target: *const u16) -> i32;
    }
    let (source, target) = (native_move_path(source)?, native_move_path(target)?);
    // Both arguments are live, terminated UTF-16 strings; MoveFileW neither
    // changes them nor replaces an occupied directory.
    if unsafe { MoveFileW(source.as_ptr(), target.as_ptr()) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub(crate) fn native_move_path(path: &Path) -> std::io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    // Windows extended-length paths preserve the existing long-path behavior.
    fn wide(path: &Path) -> std::io::Result<Vec<u16>> {
        let path_wire = path.as_os_str().encode_wide();
        let mut path = match path.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Verbatim(_) | Prefix::VerbatimUNC(..) | Prefix::VerbatimDisk(_) => {
                    path_wire.collect::<Vec<_>>()
                }
                Prefix::UNC(..) => r"\\?\UNC\"
                    .encode_utf16()
                    .chain(path_wire.skip(2))
                    .collect(),
                Prefix::Disk(_) => r"\\?\".encode_utf16().chain(path_wire).collect(),
                _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
            },
            _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
        };
        if path.contains(&0) {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        }
        path.push(0);
        Ok(path)
    }
    // Canonicalizing the already verified parent also converts slash spelling
    // consistently and handles UNC before accessing its leaf.
    let invalid = std::io::ErrorKind::InvalidInput;
    let parent = path.parent().ok_or(invalid)?;
    let name = path.file_name().ok_or(invalid)?;
    wide(&parent.canonicalize()?.join(name))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn rename_owned_directory(source: &Path, target: &Path) -> std::io::Result<()> {
    use std::{
        ffi::{c_char, c_int, c_uint, CString},
        os::unix::ffi::OsStrExt,
    };
    #[cfg(target_os = "linux")]
    unsafe extern "C" {
        fn renameat2(
            from_fd: c_int,
            from: *const c_char,
            to_fd: c_int,
            to: *const c_char,
            flags: c_uint,
        ) -> c_int;
    }
    #[cfg(target_os = "macos")]
    unsafe extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    let source = CString::new(source.as_os_str().as_bytes())
        .map_err(|_| std::io::ErrorKind::InvalidInput)?;
    let target = CString::new(target.as_os_str().as_bytes())
        .map_err(|_| std::io::ErrorKind::InvalidInput)?;
    // Absolute, checked strings; the platform primitive refuses an already
    // occupied target. No replace-based fallback on unsupported filesystems.
    #[cfg(target_os = "linux")]
    let result = unsafe { renameat2(-100, source.as_ptr(), -100, target.as_ptr(), 1) };
    #[cfg(target_os = "macos")]
    let result = unsafe { renamex_np(source.as_ptr(), target.as_ptr(), 4) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(crate) fn rename_owned_directory(_source: &Path, _target: &Path) -> std::io::Result<()> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// No replacement even if a file appeared after an earlier path check.
pub(crate) fn publish_archive_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    rename_owned_directory(source, destination)
}

pub(crate) const MAX_FOLDER_CHARS: usize = 64;
pub(crate) const MAX_FOLDER_BYTES: usize = crate::storage::MAX_ID_BYTES - ".json".len();

/// The folder name must also fit the matching profile filename.
pub(crate) fn validate_version_folder_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.contains(';') || name.len() > MAX_FOLDER_BYTES || name.chars().count() > MAX_FOLDER_CHARS {
        return Err(crate::errors::INSTANCE_FOLDER_NAME_INVALID.into());
    }
    validate_id(name).map_err(|_| crate::errors::INSTANCE_FOLDER_NAME_INVALID.to_owned())?;
    Ok(name.to_owned())
}

pub(crate) const VERSION_PROFILE_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const VERSION_PROFILE_TOO_LARGE: &str = "版本元数据大小超过 8 MiB";

pub(crate) fn read_local_profile(path: &Path, id: &str) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let file = fs::File::open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("缺少继承版本 {id}，请先安装原版")
        } else {
            format!("读取版本元数据失败：{error}")
        }
    })?;
    #[cfg(test)]
    note_profile_read(path);
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    let mut bytes = Vec::new();
    file.take(VERSION_PROFILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > VERSION_PROFILE_BYTES {
        return Err(VERSION_PROFILE_TOO_LARGE.into());
    }
    Ok(bytes)
}

#[cfg(test)]
thread_local! {
    static PROFILE_READ_LOG: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
pub(crate) fn note_profile_read(path: &Path) {
    PROFILE_READ_LOG.with(|log| log.borrow_mut().push(path.to_path_buf()));
}

#[cfg(test)]
pub(crate) fn reset_profile_reads() {
    PROFILE_READ_LOG.with(|log| log.borrow_mut().clear());
}

#[cfg(test)]
pub(crate) fn take_profile_reads() -> Vec<PathBuf> {
    PROFILE_READ_LOG.with(|log| std::mem::take(&mut *log.borrow_mut()))
}

pub(crate) fn sha256(path: &Path) -> Result<String, String> {
    sha256_with_checkpoint(path, || Ok(()))
}

pub(crate) fn sha256_with_checkpoint(
    path: &Path, checkpoint: impl Fn() -> Result<(), String>,
) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("无法读取实例文件：{e}"))?;
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 128 * 1024];
    loop {
        checkpoint()?;
        let count = file
            .read(&mut buffer)
            .map_err(|e| format!("读取实例文件失败：{e}"))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        #[cfg(test)]
        crate::test_points::at(path, "hash-chunk");
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests;
