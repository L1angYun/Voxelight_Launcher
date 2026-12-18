//! Per-user Windows DPAPI storage. No access/refresh token or service key belongs in state.json.
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

pub trait SecretBackend: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    /// The record exactly as stored, for putting it back with `restore`. It
    /// works for a record this Windows user cannot decrypt.
    fn stored(&self, key: &str) -> Result<Option<Vec<u8>>, String>;
    fn restore(&self, key: &str, stored: &[u8]) -> Result<(), String>;
    fn remove(&self, key: &str) -> Result<(), String>;
    /// The process-wide lock shared by every change to this data folder.
    fn mutation_lock(&self) -> Option<Arc<Mutex<()>>> {
        None
    }
}

/// One lock per data folder, shared by every `SecretStore` created for it.
fn folder_lock(data_dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();
    let key = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut locks = LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    locks.retain(|_, lock| lock.strong_count() != 0);
    let lock = Arc::new(Mutex::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

pub struct SecretStore {
    directory: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl SecretStore {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            directory: data_dir.join("secrets"),
            lock: folder_lock(&data_dir),
        }
    }
    fn path(&self, key: &str) -> Result<PathBuf, String> {
        if key.is_empty() || key.len() > 1024 {
            return Err("凭据键无效".into());
        }
        Ok(self.directory.join(file_name(key)))
    }
    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        <Self as SecretBackend>::get(self, key)
    }
    pub fn set(&self, key: &str, value: &str) -> Result<(), String> {
        <Self as SecretBackend>::set(self, key, value)
    }
    pub fn remove(&self, key: &str) -> Result<(), String> {
        <Self as SecretBackend>::remove(self, key)
    }

    fn read(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        match fs::read(self.path(key)?) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err("无法读取加密凭据，请检查用户数据目录权限".into()),
        }
    }

    fn write(&self, key: &str, encrypted: &[u8]) -> Result<(), String> {
        let path = self.path(key)?;
        fs::create_dir_all(&self.directory).map_err(|_| "无法创建凭据目录")?;
        let temporary = self.directory.join(format!("{}.tmp", uuid::Uuid::new_v4()));
        let result: Result<(), String> = (|| {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(|_| "无法创建凭据临时文件")?;
            file.write_all(encrypted).map_err(|_| "无法写入加密凭据")?;
            file.sync_all().map_err(|_| "无法同步加密凭据")?;
            drop(file);
            fs::rename(&temporary, path).map_err(|_| "无法保存加密凭据".to_owned())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

impl SecretBackend for SecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let _guard = self.lock.lock().map_err(|_| "凭据存储锁异常")?;
        let Some(ciphertext) = self.read(key)? else {
            return Ok(None);
        };
        let plain = unprotect(&ciphertext)?;
        String::from_utf8(plain)
            .map(Some)
            .map_err(|_| "解密凭据格式无效，请重新登录".into())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|_| "凭据存储锁异常")?;
        self.write(key, &protect(value.as_bytes())?)
    }
    fn stored(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        let _guard = self.lock.lock().map_err(|_| "凭据存储锁异常")?;
        self.read(key)
    }
    fn restore(&self, key: &str, stored: &[u8]) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|_| "凭据存储锁异常")?;
        self.write(key, stored)
    }
    fn remove(&self, key: &str) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|_| "凭据存储锁异常")?;
        let path = self.path(key)?;
        match crate::storage::retry_transient_io(|| fs::remove_file(&path)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("无法删除加密凭据".into()),
        }
    }
    fn mutation_lock(&self) -> Option<Arc<Mutex<()>>> {
        Some(self.lock.clone())
    }
}

/// The name of the file that holds `key` inside the secrets directory.
pub(crate) fn file_name(key: &str) -> String {
    format!("{:x}.dpapi", Sha256::digest(key.as_bytes()))
}

const ASIDE_PREFIX: &str = "secrets-reset-";

fn reset_folder_name(name: &str) -> bool {
    name.strip_prefix(ASIDE_PREFIX)
        .is_some_and(|id| id.len() == 36 && uuid::Uuid::parse_str(id).is_ok())
}

/// Secret files that a factory reset moved out of the secrets folder and has
/// not deleted yet. Moving can be undone, so a reset that cannot finish gives
/// every key back; only a committed one deletes them.
pub(crate) struct SetAside {
    secrets: PathBuf,
    folder: PathBuf,
}

impl SetAside {
    pub(crate) fn outstanding(data_dir: &Path) -> std::io::Result<Vec<Self>> {
        let mut folders = Vec::new();
        for entry in fs::read_dir(data_dir)? {
            let entry = entry?;
            if !reset_folder_name(&entry.file_name().to_string_lossy()) {
                continue;
            }
            let metadata = entry.metadata()?;
            if metadata.is_dir() && !crate::resources::linked(&metadata) {
                folders.push(Self { secrets: data_dir.join("secrets"), folder: entry.path() });
            }
        }
        Ok(folders)
    }

    /// Moves every secret file except those named in `keep`. A file that cannot
    /// be moved, not even after a scanner had time to let go of it, puts the ones
    /// already moved back and fails the whole step.
    pub(crate) fn take(
        data_dir: &Path,
        keep: &HashSet<std::ffi::OsString>,
    ) -> std::io::Result<Option<Self>> {
        let secrets = data_dir.join("secrets");
        let entries = match fs::read_dir(&secrets) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let names = entries
            .map(|entry| entry.map(|entry| entry.file_name()))
            .filter(|name| !name.as_ref().is_ok_and(|name| keep.contains(name)))
            .collect::<std::io::Result<Vec<_>>>()?;
        if names.is_empty() {
            return Ok(None);
        }
        let folder = data_dir.join(format!("{ASIDE_PREFIX}{}", uuid::Uuid::new_v4()));
        fs::create_dir(&folder)?;
        let aside = Self { secrets, folder };
        for name in names {
            let (from, to) = (aside.secrets.join(&name), aside.folder.join(&name));
            if let Err(error) = crate::storage::retry_transient_io(|| fs::rename(&from, &to)) {
                aside.restore();
                return Err(error);
            }
        }
        Ok(Some(aside))
    }

    pub(crate) fn name(&self) -> String {
        self.folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Puts the files back. One that was saved again meanwhile is newer and stays.
    pub(crate) fn restore(&self) {
        let _ = fs::create_dir_all(&self.secrets);
        for entry in fs::read_dir(&self.folder).into_iter().flatten().flatten() {
            let target = self.secrets.join(entry.file_name());
            let _ = crate::storage::retry_transient_io(|| {
                if target.exists() { fs::remove_file(entry.path()) } else { fs::rename(entry.path(), &target) }
            });
        }
        let _ = crate::storage::remove_emptied_dir(&self.folder);
    }

    /// True once nothing of the folder is left.
    pub(crate) fn discard(&self) -> bool {
        match crate::storage::retry_transient_io(|| fs::remove_dir_all(&self.folder)) {
            Ok(()) => true,
            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        }
    }
}

/// Finishes what an interrupted run left: a folder in `discarded` belongs to a
/// committed reset and is deleted; any other belongs to a reset that never
/// committed, so its keys go back. Returns the discarded folders that are gone.
/// Also drops the staging file of a credential that was never put in place.
pub(crate) fn recover(data_dir: &Path, discarded: &BTreeSet<String>) -> Vec<String> {
    let secrets = data_dir.join("secrets");
    for aside in SetAside::outstanding(data_dir).unwrap_or_default() {
        if discarded.contains(&aside.name()) {
            aside.discard();
        } else {
            aside.restore();
        }
    }
    // After the files are back, since a folder can hold such a staging file too.
    for entry in fs::read_dir(&secrets).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|extension| extension == "tmp") {
            let _ = crate::storage::retry_transient_io(|| fs::remove_file(&path));
        }
    }
    discarded
        .iter()
        .filter(|name| reset_folder_name(name) && matches!(data_dir.join(name).try_exists(), Ok(false)))
        .cloned()
        .collect()
}

pub fn load_service_secret(
    data_dir: &std::path::Path,
    key: &str,
) -> Result<Option<String>, String> {
    SecretStore::new(data_dir.to_owned()).get(&format!("service:{key}"))
}
pub fn save_service_secret(
    data_dir: &std::path::Path,
    key: &str,
    secret: &str,
) -> Result<(), String> {
    let store = SecretStore::new(data_dir.to_owned());
    if secret.is_empty() {
        store.remove(&format!("service:{key}"))
    } else {
        store.set(&format!("service:{key}"), secret)
    }
}

#[cfg(windows)]
#[repr(C)]
struct DataBlob {
    length: u32,
    data: *mut u8,
}

#[cfg(windows)]
#[link(name = "Crypt32")]
unsafe extern "system" {
    fn CryptProtectData(
        input: *const DataBlob,
        description: *const u16,
        entropy: *const DataBlob,
        reserved: *mut std::ffi::c_void,
        prompt: *const std::ffi::c_void,
        flags: u32,
        output: *mut DataBlob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const DataBlob,
        description: *mut *mut u16,
        entropy: *const DataBlob,
        reserved: *mut std::ffi::c_void,
        prompt: *const std::ffi::c_void,
        flags: u32,
        output: *mut DataBlob,
    ) -> i32;
}
#[cfg(windows)]
#[link(name = "Kernel32")]
unsafe extern "system" {
    fn LocalFree(memory: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
}

#[cfg(windows)]
fn crypt(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>, String> {
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("凭据内容过大".into());
    }
    let input = DataBlob {
        length: bytes.len() as u32,
        data: bytes.as_ptr() as *mut u8,
    };
    let mut output = DataBlob {
        length: 0,
        data: std::ptr::null_mut(),
    };
    // No LOCAL_MACHINE flag: the encrypted bytes are bound to this Windows user's DPAPI identity.
    let success = unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                1,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                1,
                &mut output,
            )
        }
    };
    if success == 0 {
        return Err("Windows 无法保护或解密凭据；请使用原 Windows 用户重新登录".into());
    }
    if output.data.is_null() {
        return Ok(Vec::new());
    }
    let result = unsafe {
        let result = std::slice::from_raw_parts(output.data, output.length as usize).to_vec();
        // Clear DPAPI-owned plaintext before returning its allocation to Windows.
        for index in 0..output.length as usize {
            std::ptr::write_volatile(output.data.add(index), 0);
        }
        LocalFree(output.data.cast());
        result
    };
    Ok(result)
}

#[cfg(windows)]
fn protect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    crypt(bytes, true)
}
#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    crypt(bytes, false)
}
#[cfg(not(windows))]
fn protect(_: &[u8]) -> Result<Vec<u8>, String> {
    Err("此构建尚未接入当前操作系统的系统凭据库，拒绝明文保存令牌".into())
}
#[cfg(not(windows))]
fn unprotect(_: &[u8]) -> Result<Vec<u8>, String> {
    Err("此构建尚未接入当前操作系统的系统凭据库".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn dpapi_roundtrip_and_tamper_detection() {
        let secret = b"test-refresh-token-not-for-state-json";
        let mut encrypted = protect(secret).unwrap();
        assert!(!encrypted
            .windows(secret.len())
            .any(|window| window == secret));
        assert_eq!(unprotect(&encrypted).unwrap(), secret);
        let last = encrypted.len() - 1;
        encrypted[last] ^= 1;
        assert!(unprotect(&encrypted).is_err());
    }
    #[test]
    fn store_overwrite_and_delete_do_not_write_plaintext() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/auth-tests")
            .join(format!("launcher-dpapi-{}", uuid::Uuid::new_v4()));
        let store = SecretStore::new(root.clone());
        store.set("account:test", "first-private-value").unwrap();
        store
            .set("account:test", "replacement-private-value")
            .unwrap();
        assert_eq!(
            store.get("account:test").unwrap().as_deref(),
            Some("replacement-private-value")
        );
        let ciphertext = fs::read(store.path("account:test").unwrap()).unwrap();
        assert!(!ciphertext
            .windows(25)
            .any(|s| s == b"replacement-private-value"));
        store.remove("account:test").unwrap();
        assert!(store.get("account:test").unwrap().is_none());
        remove_empty_dir(&root.join("secrets"));
        remove_empty_dir(&root);
    }

    #[cfg(windows)]
    #[test]
    fn secret_changes_for_one_data_folder_share_a_lock() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/auth-tests")
            .join(format!("launcher-lock-{}", uuid::Uuid::new_v4()));
        let store_a = SecretStore::new(root.clone());
        let held = store_a.lock.lock().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let second_root = root.clone();
        let writer = std::thread::spawn(move || {
            let store = SecretStore::new(second_root);
            started_tx.send(()).unwrap();
            store.set("service:curseforge-api-key", "from second store").unwrap();
            done_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let second_store_waited =
            done_rx.recv_timeout(std::time::Duration::from_millis(400)).is_err();
        drop(held);
        writer.join().unwrap();

        let held = store_a.lock.lock().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let service_root = root.clone();
        let writer = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            save_service_secret(&service_root, "curseforge-api-key", "from service save").unwrap();
            done_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        let service_save_waited =
            done_rx.recv_timeout(std::time::Duration::from_millis(400)).is_err();
        drop(held);
        writer.join().unwrap();

        assert_eq!(
            store_a.get("service:curseforge-api-key").unwrap().as_deref(),
            Some("from service save")
        );
        fs::remove_dir_all(&root).unwrap();
        assert!(second_store_waited, "a second store for the same data folder did not wait");
        assert!(service_save_waited, "save_service_secret did not share the data folder lock");
    }

    /// A scanner that holds a file for a moment must not cost a key or leave the
    /// reset's folder behind.
    #[cfg(windows)]
    #[test]
    fn a_reset_gives_back_a_file_that_a_scanner_holds_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        let data_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/auth-tests")
            .join(format!("launcher-aside-{}", uuid::Uuid::new_v4()));
        let secrets = data_dir.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        for name in ["first.dpapi", "second.dpapi"] {
            std::fs::write(secrets.join(name), name).unwrap();
        }
        let held = |path: std::path::PathBuf| {
            let file = std::fs::OpenOptions::new().read(true).share_mode(1).open(path).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(10));
                drop(file);
            })
        };
        let scanner = held(secrets.join("second.dpapi"));
        let aside = SetAside::take(&data_dir, &HashSet::new()).unwrap().unwrap();
        scanner.join().unwrap();
        let scanner = held(aside.folder.join("first.dpapi"));
        aside.restore();
        scanner.join().unwrap();
        for name in ["first.dpapi", "second.dpapi"] {
            assert_eq!(std::fs::read_to_string(secrets.join(name)).unwrap(), name);
        }
        assert!(!aside.folder.exists(), "the reset's own folder is gone");
        std::fs::remove_dir_all(&data_dir).unwrap();
    }

    /// Removes a directory that must be empty: nothing (no ciphertext, no
    /// temporary file) may be left behind. Windows keeps a deleted file listed
    /// while a scanner still holds it open, so an emptied directory can refuse
    /// removal for a moment; a file that was really left behind never goes away.
    fn remove_empty_dir(path: &std::path::Path) {
        for _ in 0..40 {
            match fs::remove_dir(path) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {
                    std::thread::sleep(std::time::Duration::from_millis(50))
                }
                Err(error) => panic!("cannot remove {}: {error}", path.display()),
            }
        }
        let left: Vec<_> = fs::read_dir(path)
            .map(|entries| entries.flatten().map(|entry| entry.file_name()).collect())
            .unwrap_or_default();
        panic!("{} still holds {left:?}", path.display());
    }
}
