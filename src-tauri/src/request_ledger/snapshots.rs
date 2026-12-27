//! Library replies outlive the command. Keep a compact copy for transport
//! replays, with a shared heap budget. Evicting an ID would repeat the scan.

use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::{self, Seek, Write},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
};

pub(super) struct Budget {
    pub(super) used: Arc<AtomicUsize>,
    pub(super) limit: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            used: Default::default(),
            limit: 4 * 1024 * 1024,
        }
    }
}

pub(super) enum Snapshot {
    Memory { data: Box<[u8]>, used: Arc<AtomicUsize> },
    File(Mutex<File>),
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if let Self::Memory { data, used } = self {
            used.fetch_sub(data.len(), Ordering::Relaxed);
        }
    }
}

impl Budget {
    pub(super) fn store(&self, directory: &Path, value: &impl Serialize) -> io::Result<Snapshot> {
        // JSON emits many small writes. Give the compressor a buffer of its own.
        let mut encoder = io::BufWriter::new(ZlibEncoder::new(Vec::new(), Compression::fast()));
        serde_json::to_writer(&mut encoder, value)?;
        let data = encoder.into_inner().map_err(|e| e.into_error())?.finish()?.into_boxed_slice();
        let mut used = self.used.load(Ordering::Relaxed);
        while data.len() <= self.limit - used {
            if let Err(actual) = self.used.compare_exchange_weak(
                used, used + data.len(), Ordering::Relaxed, Ordering::Relaxed,
            ) {
                used = actual;
                continue;
            }
            return Ok(Snapshot::Memory {
                data,
                used: self.used.clone(),
            });
        }

        // Keep overflow private to this launcher and remove it even on process
        // termination. Nothing on disk is ever reopened by name.
        let directory = crate::storage::checked_absolute(directory).map_err(io::Error::other)?;
        let path = directory.join(format!("replay-{}.tmp", uuid::Uuid::new_v4()));
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x04000000;
            const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
            options
                .share_mode(0)
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .attributes(FILE_ATTRIBUTE_TEMPORARY);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        #[cfg(not(windows))]
        std::fs::remove_file(path)?;
        file.write_all(&data)?;
        Ok(Snapshot::File(Mutex::new(file)))
    }
}

impl Snapshot {
    pub(super) fn read<T: DeserializeOwned>(&self) -> io::Result<T> {
        match self {
            Self::Memory { data, .. } => Ok(serde_json::from_reader(ZlibDecoder::new(&data[..]))?),
            Self::File(file) => {
                let mut file = file.lock().unwrap_or_else(|e| e.into_inner());
                file.rewind()?;
                Ok(serde_json::from_reader(ZlibDecoder::new(&mut *file))?)
            }
        }
    }
}
