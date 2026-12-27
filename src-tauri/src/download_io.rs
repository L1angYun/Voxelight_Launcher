use crate::{downloads::DownloadControl, request_pacing::{RETRY_BUDGET, wait_for_origin}};
use std::{fs, future::Future, io, path::{Path, PathBuf}};

pub(crate) async fn cancellable<F: Future>(
    control: Option<&DownloadControl>,
    pending: F,
) -> Result<F::Output, String> {
    match control {
        Some(control) => control.during_cancellable_io(pending).await,
        None => Ok(pending.await),
    }
}

pub(crate) async fn copy_controlled(
    control: &DownloadControl,
    source: &mut tokio::fs::File,
    target: &mut tokio::fs::File,
) -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buffer = vec![0; 128 * 1024];
    loop {
        control.checkpoint().await?;
        let n = source.read(&mut buffer).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        target.write_all(&buffer[..n]).await.map_err(|e| e.to_string())?;
    }
}

/// Owns exactly the temporary file this attempt created, including when a
/// fail-fast batch drops a future without polling its error-handling code.
pub(crate) struct DownloadPart {
    path: Option<PathBuf>,
    file: Option<tokio::fs::File>,
}

impl DownloadPart {
    pub(crate) fn create(path: PathBuf) -> io::Result<Self> {
        Self::create_inner(path, false)
    }

    pub(crate) fn create_locked(path: PathBuf) -> io::Result<Self> {
        Self::create_inner(path, true)
    }

    fn create_inner(path: PathBuf, lock: bool) -> io::Result<Self> {
        // Complete the create and adopt its ownership before the first await.
        // Async open can still create a file after its future is dropped.
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        if lock {
            if let Err(error) = file.lock() {
                drop(file);
                remove_part(&path);
                return Err(error);
            }
        }
        Ok(Self {
            path: Some(path),
            file: Some(tokio::fs::File::from_std(file)),
        })
    }

    pub(crate) fn file(&mut self) -> &mut tokio::fs::File {
        self.file
            .as_mut()
            .expect("download part stays open until publication")
    }

    pub(crate) fn publish(mut self, target: &Path) -> io::Result<()> {
        drop(self.file.take());
        fs::rename(
            self.path
                .as_ref()
                .expect("download part owns an unpublished path"),
            target,
        )?;
        self.path = None;
        Ok(())
    }
}

impl DownloadPart {
    /// Like `publish`, but never replaces an existing `target` (H08). On a
    /// conflict the part is still owned and removed on drop.
    pub(crate) fn publish_new(mut self, target: &Path) -> io::Result<()> {
        drop(self.file.take());
        crate::storage::publish_archive_file(
            self.path
                .as_ref()
                .expect("download part owns an unpublished path"),
            target,
        )?;
        self.path = None;
        Ok(())
    }
}

pub(crate) fn remove_part(path: &Path) {
    let _ = crate::storage::retry_transient_io(|| fs::remove_file(path));
}

impl Drop for DownloadPart {
    fn drop(&mut self) {
        drop(self.file.take());
        if let Some(path) = self.path.take() {
            remove_part(&path);
        }
    }
}

pub(crate) async fn wait_for_download(
    control: &crate::downloads::DownloadControl,
    origin: &str,
    limited: &str,
) -> Result<(), String> {
    control.during_cancellable_io(wait_for_origin(origin, RETRY_BUDGET))
        .await?.map_err(|_| limited.to_owned())
}
