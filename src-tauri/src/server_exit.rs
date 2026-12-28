//! Noticing how a managed server ended.

use std::{fs, path::{Path, PathBuf}, time::Duration};
use tokio::{process::Child, sync::mpsc};

#[derive(Default, PartialEq)]
pub(crate) enum ExitPhase {
    #[default]
    Open,
    Reserved,
    Stopping,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChildExit {
    pub(crate) code: Option<i32>,
    pub(crate) success: bool,
}

pub(crate) enum ExitQuery {
    Exited(ChildExit),
    Running,
    Error(std::io::Error),
}

pub(crate) enum ExitOutcome {
    Exited(ChildExit),
    QueryFailed(std::io::Error),
}

pub(crate) struct ExitReport {
    pub(crate) status: &'static str,
    pub(crate) exit_code: Option<i32>,
    pub(crate) message: String,
}

/// The files published for this child. A later launch can reuse both names,
/// even with the same launcher PID and creation time in its reservation.
pub(crate) struct MonitoredRecord {
    pub(crate) path: PathBuf,
    pub(crate) bytes: Vec<u8>,
    pub(crate) pending: Option<crate::launch_files::FileStamp>,
}

impl MonitoredRecord {
    fn retire(&self) {
        // Recheck ownership on each retry. Never remove a replacement record
        // or use an unreadable marker as evidence that it belongs to us.
        #[cfg(any(windows, test))]
        let _ = crate::storage::retry_transient_io(|| {
            use crate::{launch_files::file_stamp, process_identity, process_output::scratch_owner::read_marker};
            if read_marker(&self.path, self.bytes.len() as u64)?.as_deref() != Some(self.bytes.as_slice()) {
                return Ok(());
            }
            if let Some(stamp) = &self.pending {
                let path = self.path.with_extension("pending");
                match read_marker(&path, 1024) {
                    Ok(Some(bytes)) => {
                        let owner = serde_json::from_slice::<process_identity::Identity>(&bytes).ok();
                        if owner.is_some() && owner == process_identity::current()
                            && file_stamp(&path, 1024).is_some_and(|now| stamp.unchanged(&now))
                        {
                            fs::remove_file(path)?;
                        }
                    }
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            fs::remove_file(&self.path)
        });
    }
}

/// Retires the process record only for a confirmed exit. A failed query keeps
/// the record so the still-running or unknown process stays visible.
pub(crate) fn finish_monitored_exit(outcome: &ExitOutcome, record: Option<&MonitoredRecord>) -> ExitReport {
    match outcome {
        ExitOutcome::Exited(exit) => {
            if let Some(record) = record {
                record.retire();
            }
            ExitReport {
                status: if exit.success { "stopped" } else { "error" },
                exit_code: exit.code,
                message: format!("服务端已退出，退出码 {:?}", exit.code),
            }
        }
        ExitOutcome::QueryFailed(error) => ExitReport {
            status: "error",
            exit_code: None,
            message: format!("无法读取服务端退出状态：{error}"),
        },
    }
}

pub(crate) fn query_child_exit(child: &mut Child) -> ExitQuery {
    match child.try_wait() {
        Ok(Some(status)) => ExitQuery::Exited(ChildExit {
            code: status.code(),
            success: status.success(),
        }),
        Ok(None) => ExitQuery::Running,
        Err(error) => ExitQuery::Error(error),
    }
}

pub(crate) struct FailedSpawn {
    pub(crate) error: String,
    pub(crate) child: Option<Child>,
    pub(crate) record: Option<PathBuf>,
}

impl FailedSpawn {
    pub(crate) fn error(error: impl Into<String>) -> Self {
        Self { error: error.into(), child: None, record: None }
    }
}

pub(crate) trait SpawnCleanupTarget {
    fn start_kill(&mut self) -> std::io::Result<()>;
    fn try_wait(&mut self) -> std::io::Result<Option<()>>;
}

pub(crate) fn cleanup_spawned_child(
    target: &mut impl SpawnCleanupTarget,
    record: Option<&Path>,
    timeout: Duration,
) -> Result<(), String> {
    if let Err(error) = target.start_kill() {
        return Err(format!("无法终止未完成启动的服务端进程：{error}"));
    }
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match target.try_wait() {
            Ok(Some(())) => break,
            Ok(None) if std::time::Instant::now() >= deadline => {
                return Err("等待未完成启动的服务端进程退出超时".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(error) => {
                return Err(format!("无法确认未完成启动的服务端进程退出状态：{error}"));
            }
        }
    }
    if let Some(path) = record {
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("无法删除未完成启动的服务端进程记录：{error}"));
            }
        }
    }
    Ok(())
}

pub(crate) const EXIT_POLL_INTERVAL: Duration = Duration::from_millis(100);
pub(crate) const EXIT_QUERY_RETRIES: u32 = 5;
pub(crate) const SPAWN_CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) async fn cleanup_failed_spawn_after_start(
    child: Option<Child>,
    record: Option<PathBuf>,
) -> Result<(), String> {
    let Some(mut child) = child else {
        return Ok(());
    };
    tokio::task::spawn_blocking(move || {
        cleanup_spawned_child(&mut child, record.as_deref(), SPAWN_CLEANUP_TIMEOUT)
    })
    .await
    .map_err(|_| "清理未完成启动的服务端进程的任务异常中断".to_owned())?
}

/// A batch of failed queries is worth reporting, but does not establish
/// that the server exited. Retain the child and keep servicing stop requests
/// until its handle confirms termination, even across canceled closes.
pub(crate) async fn wait_for_confirmed_exit<T>(
    state: &mut T,
    receiver: &mut mpsc::Receiver<()>,
    mut query: impl FnMut(&mut T) -> ExitQuery,
    mut on_stop: impl FnMut(&mut T) -> Result<(), String>,
    mut on_stop_error: impl FnMut(&mut T, String),
    on_query_error: impl FnOnce(&ExitOutcome),
) -> ExitOutcome {
    let mut report = Some(on_query_error);
    loop {
        let outcome = wait_for_child_exit(
            state, receiver, &mut query, &mut on_stop, &mut on_stop_error,
        ).await;
        if matches!(outcome, ExitOutcome::Exited(_)) {
            return outcome;
        }
        if let Some(report) = report.take() {
            report(&outcome);
        }
        tokio::time::sleep(EXIT_POLL_INTERVAL).await;
    }
}

pub(crate) async fn wait_for_child_exit<T>(
    state: &mut T,
    receiver: &mut mpsc::Receiver<()>,
    mut query: impl FnMut(&mut T) -> ExitQuery,
    mut on_stop: impl FnMut(&mut T) -> Result<(), String>,
    mut on_stop_error: impl FnMut(&mut T, String),
) -> ExitOutcome {
    let mut consecutive_errors = 0u32;
    loop {
        if receiver.try_recv().is_ok() {
            if let Err(error) = on_stop(state) {
                on_stop_error(state, error);
            }
        }
        match query(state) {
            ExitQuery::Exited(exit) => return ExitOutcome::Exited(exit),
            ExitQuery::Running => consecutive_errors = 0,
            ExitQuery::Error(error) => {
                consecutive_errors += 1;
                if consecutive_errors >= EXIT_QUERY_RETRIES {
                    return ExitOutcome::QueryFailed(error);
                }
            }
        }
        tokio::time::sleep(EXIT_POLL_INTERVAL).await;
    }
}
