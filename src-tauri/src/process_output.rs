use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::Mutex,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

#[cfg(any(windows, test))]
#[path = "scratch_owner.rs"]
pub(crate) mod scratch_owner;

#[cfg(windows)]
pub(crate) fn sweep_stale_scratch(data: &crate::models::Persisted) {
    scratch_owner::sweep_on_startup(data);
}

const MAX_LINE_BYTES: usize = 64 * 1024;
const LOG_SHARD_BYTES: u64 = 4 * 1024 * 1024;
const ACTIVE_LOGS: usize = 4;
static WRITE_LOG: Mutex<()> = Mutex::new(());

pub(crate) async fn next_process_line<R>(reader: &mut R) -> Result<Option<String>, String>
where
    R: AsyncBufRead + Unpin,
{
    next_process_line_with(reader, |bytes| String::from_utf8_lossy(bytes).into_owned()).await
}

pub(crate) fn ansi_code_page() -> u32 {
    #[cfg(windows)]
    unsafe { windows::Win32::Globalization::GetACP() }
    #[cfg(not(windows))]
    { 0 }
}

pub(crate) fn decode_output(bytes: &[u8], code_page: u32) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.into();
    }
    decode_code_page(bytes, code_page)
}

pub(crate) fn decode_code_page(bytes: &[u8], code_page: u32) -> String {
    #[cfg(windows)]
    {
        let mut wide = vec![0; bytes.len()];
        let count = unsafe {
            windows::Win32::Globalization::MultiByteToWideChar(code_page, Default::default(), bytes, Some(&mut wide))
        };
        if count > 0 {
            return String::from_utf16_lossy(&wide[..count as usize]);
        }
    }
    #[cfg(not(windows))]
    let _ = code_page;
    String::from_utf8_lossy(bytes).into_owned()
}

pub(crate) async fn next_process_line_with<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    decode: impl FnOnce(&[u8]) -> String,
) -> Result<Option<String>, String> {
    let mut bytes = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf().await.map_err(|error| error.to_string())?;
        if available.is_empty() {
            if !oversized && bytes.is_empty() {
                return Ok(None);
            }
            break;
        }
        let end = available.iter().position(|&byte| byte == b'\n');
        let count = end.unwrap_or(available.len());
        if !oversized && bytes.len() + count <= MAX_LINE_BYTES {
            bytes.extend_from_slice(&available[..count]);
        } else {
            // Redact complete records only. An arbitrary prefix can end
            // midway through a credential or another redaction delimiter.
            oversized = true;
            bytes.clear();
        }
        reader.consume(count + usize::from(end.is_some()));
        if end.is_some() {
            break;
        }
    }
    Ok(Some(if oversized {
        "子进程输出行超过 64 KiB，已省略".into()
    } else {
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        decode(&bytes)
    }))
}

pub(crate) fn append_log(directory: &Path, record: &str) -> io::Result<()> {
    append_logs(directory, &[record])
}

/// Share one lock and one append per shard, even when a batch straddles rotation.
pub(crate) fn append_logs(directory: &Path, records: &[impl AsRef<str>]) -> io::Result<()> {
    let _guard = WRITE_LOG
        .lock()
        .map_err(|_| io::Error::other("log lock poisoned"))?;
    append_limited(directory, records, LOG_SHARD_BYTES)
}

fn ordinary(path: &Path) -> io::Result<Option<u64>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(io::Error::other("redirected log file"));
                }
            }
            Ok(Some(metadata.len()))
        }
        Ok(_) => Err(io::Error::other("not an ordinary log file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn append_limited(directory: &Path, records: &[impl AsRef<str>], shard_limit: u64) -> io::Result<()> {
    crate::storage::checked_absolute(directory).map_err(io::Error::other)?;
    fs::create_dir_all(directory)?;
    let current = directory.join("launcher-current.log");
    let mut length = ordinary(&current)?.unwrap_or(0);
    let mut bytes = Vec::new();
    for record in records {
        let mut record = record.as_ref().as_bytes();
        if record.len() as u64 > shard_limit {
            record = "输出记录过大，已省略\n".as_bytes();
        }
        if record.len() as u64 > shard_limit {
            return Err(io::Error::other("bad log size limit"));
        }
        if length.saturating_add(record.len() as u64) > shard_limit {
            write_shard(&current, &bytes)?;
            bytes.clear();
            rotate(directory, &current)?;
            length = 0;
        }
        bytes.extend_from_slice(record);
        length += record.len() as u64;
    }
    write_shard(&current, &bytes)
}

fn rotate(directory: &Path, current: &Path) -> io::Result<()> {
    // Rotate only this format's owned names. Legacy dated logs and
    // unrelated files in the directory never enter this loop.
    let archive = |n| directory.join(format!("launcher-current.{n}.log"));
    let last = archive(ACTIVE_LOGS - 1);
    if ordinary(&last)?.is_some() {
        fs::remove_file(last)?;
    }
    for n in (1..ACTIVE_LOGS - 1).rev() {
        let previous = archive(n);
        if ordinary(&previous)?.is_some() {
            fs::rename(previous, archive(n + 1))?;
        }
    }
    fs::rename(current, archive(1))
}

fn write_shard(current: &Path, record: &[u8]) -> io::Result<()> {
    if record.is_empty() {
        return Ok(());
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(current)?
        .write_all(record)
}

#[cfg(windows)]
pub(crate) fn encode_args(content: &str, code_page: u32) -> Option<Vec<u8>> {
    use windows::core::{BOOL, PCSTR};
    use windows::Win32::Globalization::{WideCharToMultiByte, CP_UTF8, WC_NO_BEST_FIT_CHARS};
    if code_page == CP_UTF8 || content.is_empty() {
        return Some(content.as_bytes().to_vec());
    }
    let wide: Vec<u16> = content.encode_utf16().collect();
    let mut replaced = BOOL::default();
    // Java reads raw ANSI bytes. A best-fit conversion can silently change a path.
    let mut convert = |output: Option<&mut [u8]>| unsafe {
        WideCharToMultiByte(code_page, WC_NO_BEST_FIT_CHARS, &wide, output, PCSTR::null(), Some(&mut replaced))
    };
    let count = convert(None);
    if count <= 0 {
        return None;
    }
    let mut bytes = vec![0; count as usize];
    (convert(Some(&mut bytes)) == count && !replaced.as_bool()).then_some(bytes)
}

pub(crate) struct LaunchScratch {
    dir: crate::staging::StagingDirectory,
    in_use: bool,
}

impl LaunchScratch {
    pub(crate) fn create(game: &Path) -> Result<Self, String> {
        let root = crate::storage::runtime_temp_directory(game)?;
        let path = crate::storage::safe_join(&root, &format!("run-{}", uuid::Uuid::new_v4()))?;
        Ok(Self {
            dir: crate::staging::StagingDirectory::create(path)?,
            in_use: false,
        })
    }

    pub(crate) fn natives(&self) -> Result<std::path::PathBuf, String> {
        crate::storage::safe_join(self.dir.path(), "natives")
    }

    /// A folder beside this start's own one, which later starts use again.
    pub(crate) fn beside(&self, name: &str) -> Result<std::path::PathBuf, String> {
        let root = self.dir.path().parent().ok_or("启动临时目录无效")?;
        crate::storage::safe_join(root, name)
    }

    /// No other start of this game folder runs, or left its folder behind.
    pub(crate) fn alone(&self) -> bool {
        let Some(root) = self.dir.path().parent() else {
            return false;
        };
        fs::read_dir(root).is_ok_and(|mut entries| {
            entries.all(|entry| {
                entry.is_ok_and(|entry| {
                    entry.path() == self.dir.path()
                        || !entry
                            .file_name()
                            .to_str()
                            .is_some_and(|name| crate::staging::stage_token(name, "run-").is_some())
                })
            })
        })
    }

    pub(crate) fn java_temp(&self) -> Result<std::path::PathBuf, String> {
        let path = crate::storage::safe_join(self.dir.path(), "tmp")?;
        fs::create_dir(&path).map_err(|error| error.to_string())?;
        Ok(path)
    }

    pub(crate) fn write_args(&self, content: &str) -> Result<Option<std::path::PathBuf>, String> {
        #[cfg(windows)]
        let Some(bytes) = encode_args(content, unsafe { windows::Win32::Globalization::GetACP() }) else {
            return Ok(None);
        };
        #[cfg(not(windows))]
        let bytes = content.as_bytes();
        let path = crate::storage::safe_join(self.dir.path(), "launcher.args")?;
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .and_then(|mut file: File| file.write_all(&bytes))
            .map_err(|error| format!("写入 Java 参数文件失败：{error}"))?;
        Ok(Some(path))
    }

    #[cfg(windows)]
    pub(crate) fn record_owner(&self, child: &tokio::process::Child, pid: u32) -> io::Result<()> {
        scratch_owner::mark_child(self.dir.path(), child, pid)
    }

    pub(crate) fn started(&mut self) {
        self.in_use = true;
    }

    pub(crate) fn finished(&mut self) {
        self.in_use = false;
    }
}

impl Drop for LaunchScratch {
    fn drop(&mut self) {
        // An abandoned wait future does not imply that Java has stopped:
        // launcher exit, crash, or a failed wait must preserve its resources.
        if self.in_use {
            self.dir.preserve();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_directory() -> std::path::PathBuf {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/process-output-tests")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[cfg(windows)]
    #[test]
    fn java_argfile_uses_ansi_or_falls_back_without_replacement() {
        let path = r"versions\游戏\game.jar";
        assert_eq!(encode_args(path, 936).unwrap(), b"versions\\\xd3\xce\xcf\xb7\\game.jar");
        assert_eq!(encode_args(path, 1252), None);
        assert_eq!(encode_args("über", 1252).unwrap(), b"\xfcber");
        assert_eq!(encode_args("Ａ", 1252), None);
        assert_eq!(encode_args(path, 65001).unwrap(), path.as_bytes());
    }

    #[test]
    fn aurora_rotates_between_records_inside_a_batch() {
        let path = test_directory();
        let records = ["Aurora-1\n", "Aurora-2\n", "Aurora-3\n", "Aurora-4\n"];
        append_limited(&path, &["Aurora-0\n"], 18).unwrap();
        append_limited(&path, &records, 18).unwrap();
        assert_eq!(fs::read_to_string(path.join("launcher-current.2.log")).unwrap(), "Aurora-0\nAurora-1\n");
        assert_eq!(fs::read_to_string(path.join("launcher-current.1.log")).unwrap(), "Aurora-2\nAurora-3\n");
        assert_eq!(fs::read_to_string(path.join("launcher-current.log")).unwrap(), "Aurora-4\n");
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn m07_log_rotates_only_owned_shards_and_keeps_the_latest_record() {
        let path = test_directory();
        fs::write(path.join("launcher-2026-11-01.log"), "existing history").unwrap();
        for n in 0..12 {
            append_limited(&path, &[format!("record {n:02}\n")], 15).unwrap();
        }
        let current = path.join("launcher-current.log");
        assert_eq!(fs::read_to_string(current).unwrap(), "record 11\n");
        for n in 1..4 {
            let shard = fs::read_to_string(path.join(format!("launcher-current.{n}.log"))).unwrap();
            assert_eq!(shard, format!("record {:02}\n", 11 - n));
        }
        assert_eq!(crate::parts::file_count(&path), 5);
        assert_eq!(
            fs::read_to_string(path.join("launcher-2026-11-01.log")).unwrap(),
            "existing history"
        );
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn m07_launch_preparation_owns_only_its_scratch() {
        let path = test_directory();
        let base = crate::storage::runtime_temp_directory(&path).unwrap();
        fs::write(base.join("other-run"), "untouched").unwrap();
        let (args, temp, natives) = {
            let scratch = LaunchScratch::create(&path).unwrap();
            let args = scratch.write_args("harmless JVM metadata").unwrap().unwrap();
            let temp = scratch.java_temp().unwrap();
            let natives = scratch.natives().unwrap();
            fs::create_dir(&natives).unwrap();
            assert!(args.is_file() && temp.is_dir() && natives.is_dir());
            (args, temp, natives)
        };
        assert!(!args.exists() && !temp.exists() && !natives.exists());
        assert_eq!(
            fs::read_to_string(base.join("other-run")).unwrap(),
            "untouched"
        );
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn m07_uncertain_child_exit_keeps_resources_but_confirmed_exit_cleans() {
        let path = test_directory();
        let run_path = {
            let mut scratch = LaunchScratch::create(&path).unwrap();
            let args = scratch.write_args("launcher-owned JVM arguments").unwrap().unwrap();
            scratch.started();
            args
        };
        assert!(run_path.is_file());
        let finished_path = {
            let mut scratch = LaunchScratch::create(&path).unwrap();
            let args = scratch.write_args("launcher-owned JVM arguments").unwrap().unwrap();
            scratch.started();
            scratch.finished();
            args
        };
        assert!(!finished_path.exists());
        fs::remove_dir_all(path).unwrap();
    }
}
