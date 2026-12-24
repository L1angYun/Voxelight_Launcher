use crate::{
    errors::{expected, AppResult},
    minecraft,
    models::{Instance, ProgressEvent},
    storage::LauncherState,
};
use futures_util::{future::Either, pin_mut};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::watch;

#[cfg(test)]
use std::sync::atomic::AtomicUsize;

pub(crate) const CANCELLED: &str = "任务已取消，已校验文件保留供下次复用";
pub(crate) const RETRY_UNSUPPORTED: &str = "请回到对应资源、整合包或备份页面重新执行；已校验文件会复用";
pub(crate) const ALREADY_RETRIED: &str = "此任务已经重试过，请在新的任务上操作";
pub(crate) const BUSY: &str = "有任务正在下载或排队，请等待完成后再清理";
const STILL_ACTIVE: &str = "该任务仍在执行或排队";
/// Character previews are passive and never belong in download history. An
/// older build could record an empty `default-skin` row; such rows are dropped
/// once when the journal loads and are never written or published again.
const PREVIEW_TASK_KIND: &str = "default-skin";
/// Progress storms update the active job on every chunk/file, but the full task
/// history snapshot is only republished at this cadence (stage changes and
/// terminal mutations still publish immediately).
const PROGRESS_SNAPSHOT_INTERVAL: Duration = Duration::from_millis(250);

/// Only a preview row that tracked no files is disposable history. A row that
/// recorded files is real data and is kept as it is.
fn is_empty_preview_task(job: &DownloadJob) -> bool {
    job.kind == PREVIEW_TASK_KIND && job.completed == 0 && job.total == 0
}

/// What a task needs to run again from the Downloads page (U0256). Only the
/// ids and names the user chose. The envelope's folder is only a comparison
/// guard, never an install destination. A request for the
/// latest version records the version the first attempt resolved.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub(crate) enum RetryRequest {
    Install { version_id: String },
    Loader { loader: String, game_version: String, loader_version: String },
    ModrinthModpack { project_id: String, modpack_version_id: String, name: Option<String>, include_optional: bool },
    CurseforgeModpack { project_id: String, file_id: u64, name: Option<String>, include_optional: bool },
    /// Recorded now; its runner comes with the resource install refactor (C7).
    Resource { request: ResourceRequest },
}

/// The stored form: a version, so a payload from a newer build loads as "not
/// retryable" instead of failing the whole history.
const RETRY_VERSION: u32 = 1;
/// Resource payloads are version 2. Version-1 ones were recorded before
/// resources could be retried, and may hold a Create whose instance was made.
const RESOURCE_RETRY_VERSION: u32 = 2;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RetryEnvelope {
    v: u32,
    request: RetryRequest,
    #[serde(default, rename = "gameFolder", skip_serializing_if = "Option::is_none")]
    game_folder: Option<String>,
}

impl RetryRequest {
    fn version(&self) -> u32 {
        if matches!(self, Self::Resource { .. }) { RESOURCE_RETRY_VERSION } else { RETRY_VERSION }
    }

    fn digest(&self) -> [u8; 32] {
        Sha256::digest(self.stored().to_string().as_bytes()).into()
    }

    fn stored(&self) -> serde_json::Value {
        self.stored_in(None)
    }

    fn stored_in(&self, folder: Option<&str>) -> serde_json::Value {
        let game_folder = match self {
            // An explicit instance resolves its own registered directory, even after a switch.
            Self::Resource { request } if matches!(request.target, ResourceTarget::Existing { instance_id: Some(_), .. }) => None,
            _ => folder.map(str::to_owned),
        };
        serde_json::to_value(RetryEnvelope { v: self.version(), request: self.clone(), game_folder })
            .unwrap_or(serde_json::Value::Null)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackInstallation {
    game_folder: String,
    version: String,
    lock_sha256: String,
}

impl PackInstallation {
    fn check_at(&self, folder: &str) -> Option<(PathBuf, bool)> {
        crate::storage::validate_id(&self.version).ok()?;
        let root = crate::processes::configured_game_root(Path::new(folder)).ok()?;
        if !root.is_dir() {
            return None;
        }
        let directory = crate::storage::safe_join(&root, &format!("versions/{}", self.version)).ok()?;
        let installed = crate::modpacks::pack_update::installed_lock_matches(&directory, &self.lock_sha256)?;
        // Match the folder spelling reported by the scan after a case-only rename.
        // Case-sensitive directories can still contain both spellings.
        #[cfg(windows)]
        let directory = if installed {
            directory.with_file_name(directory.canonicalize().ok()?.file_name()?)
        } else {
            directory
        };
        Some((directory, installed))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadJob {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_target: Option<String>,
    // Older tasks only recorded the input, which may name a different instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_game_folder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pack_installation: Option<PackInstallation>,
    #[serde(skip)]
    pack_deferred: bool,
    pub status: String,
    // Only the live caller needs to distinguish queue refusal from cancellation after activation.
    #[serde(skip)]
    pub(crate) started: bool,
    pub stage: String,
    pub completed: usize,
    pub total: usize,
    pub bytes_completed: u64,
    pub bytes_total: u64,
    #[serde(default)]
    pub network_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_bytes: Option<u64>,
    pub message: String,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// The retry payload as stored ({"v":1,"request":…}), kept as raw JSON so
    /// an unknown shape never makes the history unreadable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<serde_json::Value>,
    /// The task this one retried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retried_from: Option<String>,
    /// Earlier attempts whose parts this task can resume even when a
    /// link in its retry chain disappears from history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited_parts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    superseded: Option<bool>,
    /// Computed for every snapshot from the payload and the history; a stored
    /// value is never trusted.
    #[serde(default)]
    pub retryable: bool,
    /// The error by code and parameters, for every language. Computed for a
    /// snapshot where the code is known, and never read back.
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub cause: Option<crate::errors::AppError>,
}

impl DownloadJob {
    fn reconcile_pack(&mut self, data: &crate::models::Persisted) {
        let Some(pack) = &self.pack_installation else { return };
        if self.status != "interrupted" || self.kind != "modpack" {
            return;
        }
        // Resolve only configured destinations. The journal may have been
        // copied from another profile, and the folder name alone can recur.
        self.pack_deferred = true;
        let Some(folder) = data.config.game_folder_roots().into_iter()
            .find(|folder| crate::models::same_game_folder_path(folder, &pack.game_folder)) else { return };
        let Some((directory, installed)) = pack.check_at(&folder) else { return };
        self.pack_deferred = false;
        if !installed {
            return;
        }
        if let Some(instance) = data.instances.iter()
            .find(|item| !item.hidden && item.folder_missing_since.is_none()
                && crate::instances::matches_version_folder(item, &folder, &pack.version)
                && item.isolated && Path::new(&item.game_directory) == directory)
        {
            self.result_instance_id = Some(instance.id.clone());
            self.result_game_folder = Some(instance.game_folder.clone());
            self.error = None;
            update_state(self, "completed", Some("complete"), "任务完成");
        } else {
            // Publication succeeded but registration was interrupted. Keep
            // the files for the folder scan, just like PACK_FILES_KEPT.
            self.pack_deferred = true;
            self.retry = None;
        }
    }

    fn retry_folder(&self) -> Option<&str> {
        self.retry.as_ref()?.get("gameFolder")?.as_str()
    }

    fn check_retry_folder(saved: &str, folder: Option<&str>) -> Result<(), String> {
        #[cfg(windows)]
        let matches = folder.is_some_and(|active| active.to_lowercase() == saved.to_lowercase());
        #[cfg(not(windows))]
        let matches = folder == Some(saved);
        if !matches {
            return Err(format!("{}{saved}", crate::errors::RETRY_OTHER_FOLDER_PREFIX));
        }
        Ok(())
    }

    /// The payload, if it is one this build understands.
    pub(crate) fn retry_request(&self) -> Option<RetryRequest> {
        let envelope: RetryEnvelope = serde_json::from_value(self.retry.clone()?).ok()?;
        (envelope.v == envelope.request.version()).then_some(envelope.request)
    }
}

/// Whether `job` can run again now, and with what. Live tasks, completed
/// ones, ones already retried and kinds without a runner cannot.
fn retry_plan(job: &DownloadJob, jobs: &[DownloadJob]) -> Result<RetryRequest, &'static str> {
    if matches!(job.status.as_str(), "running" | "paused" | "queued") {
        return Err(STILL_ACTIVE);
    }
    if !matches!(job.status.as_str(), "failed" | "interrupted" | "cancelled") {
        return Err(RETRY_UNSUPPORTED);
    }
    if job.superseded == Some(true) || jobs.iter().any(|other| other.retried_from.as_deref() == Some(job.id.as_str())) {
        return Err(ALREADY_RETRIED);
    }
    // Rows from before payloads were recorded: an install is retried by its target.
    let request = match job.retry_request() {
        Some(request) => request,
        None if job.retry.is_none() && job.kind == "install" => RetryRequest::Install { version_id: job.target.clone() },
        None => return Err(RETRY_UNSUPPORTED),
    };
    match &request {
        RetryRequest::Install { .. } | RetryRequest::Loader { .. } | RetryRequest::ModrinthModpack { .. } | RetryRequest::CurseforgeModpack { .. } => Ok(request),
        // A payload edited on disk is never offered.
        RetryRequest::Resource { request: resource } if crate::resources::validate_resource_request(resource).is_ok() => Ok(request),
        RetryRequest::Resource { .. } => Err(RETRY_UNSUPPORTED),
    }
}

/// Whether a kept row may still reopen the parts it used: a paused task
/// resumes in place, and an interrupted one through its retry.
fn resumes_parts(job: &DownloadJob, jobs: &[DownloadJob]) -> bool {
    match job.status.as_str() {
        "paused" => true,
        "interrupted" => retry_plan(job, jobs).is_ok(),
        _ => false,
    }
}

/// The rows a task was retried from, nearest first, then the cleared
/// attempts it and those rows inherited; bounded so a corrupt journal with a
/// cycle cannot loop.
fn retry_ancestors(id: &str, jobs: &[DownloadJob]) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = id;
    while chain.len() < jobs.len() {
        let Some(parent) = jobs.iter().find(|job| job.id == current).and_then(|job| job.retried_from.as_deref()) else {
            break;
        };
        if parent == id || chain.iter().any(|seen: &String| seen == parent) {
            break;
        }
        chain.push(parent.to_owned());
        current = parent;
    }
    let inherited: Vec<String> = std::iter::once(id)
        .chain(chain.iter().map(String::as_str))
        .filter_map(|row| jobs.iter().find(|job| job.id == row))
        .flat_map(|job| job.inherited_parts.iter().cloned())
        .collect();
    for attempt in inherited {
        if attempt != id && !chain.contains(&attempt) {
            chain.push(attempt);
        }
    }
    chain
}

/// The label of a resource task, the same for a first run and a retry.
fn resource_label(request: &ResourceRequest) -> &'static str {
    match (&request.source, &request.target) {
        (_, ResourceTarget::Create { .. }) => "创建实例并安装资源",
        (ResourceSource::Modrinth, _) => "安装 Modrinth 资源及必需前置",
        (ResourceSource::Curseforge, _) => "安装 CurseForge 资源",
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadSnapshot {
    revision: u64,
    tasks: Vec<DownloadJob>,
}

/// The ids of the new tasks queued by retrying every failed one, and how many
/// failed tasks could not be queued (not retryable, or already retried).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RetryFailedResult {
    pub ids: Vec<String>,
    pub skipped: usize,
}

/// How many history rows and how many bytes of kept part data a clear freed.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClearUnfinishedResult {
    pub tasks: usize,
    pub bytes: u64,
}

/// What `queue_failed_retries` queued, ready for `spawn_retry`.
pub(crate) struct QueuedRetries {
    pub(crate) queued: Vec<(String, RetryRequest)>,
    pub(crate) skipped: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RunSignal {
    Ready,
    Paused,
    Starting,
    Cancelled,
    Finished,
}

type TaskSignal = watch::Sender<RunSignal>;

/// A background check must follow its original task even if the queue advances.
#[derive(Clone, Default)]
pub(crate) struct TaskCancellation(Option<watch::Receiver<RunSignal>>);

impl TaskCancellation {
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.0.as_ref().is_some_and(|signal| matches!(*signal.borrow(), RunSignal::Cancelled | RunSignal::Finished)) {
            return Err(CANCELLED.into());
        }
        Ok(())
    }

    pub(crate) async fn during<F: Future>(self, future: F) -> Result<F::Output, String> {
        match self.0 {
            Some(signal) => race_cancellation(signal, future).await,
            None => Ok(future.await),
        }
    }
}

/// Session cancellation can run under launcher locks. Only wake the exact
/// reservations here. Their runners publish terminal states and do disk I/O.
/// Weak handles cannot retain a finished task or affect a subsequent retry.
#[derive(Default)]
pub(crate) struct TurnReservations {
    inner: Mutex<ReservationSignals>,
}

#[derive(Default)]
struct ReservationSignals {
    cancelled: bool,
    tasks: Vec<Weak<TaskSignal>>,
}

impl TurnReservations {
    pub(crate) fn track(&self, control: &DownloadControl, id: &str, deadline: Option<Instant>) {
        let signal = {
            let Ok(mut scheduler) = control.scheduler.lock() else { return };
            let Some(task) = scheduler.live.get_mut(id) else { return };
            task.check_at_spawn = true;
            // A detached retry can still be queued when the next turn starts.
            task.start_deadline = deadline;
            task.signal.clone()
        };
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.cancelled {
            drop(inner);
            Self::interrupt(&signal);
        } else {
            inner.tasks.retain(|task| task.strong_count() != 0);
            inner.tasks.push(Arc::downgrade(&signal));
        }
    }

    pub(crate) fn cancel(&self) {
        let tasks = {
            let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.cancelled = true;
            std::mem::take(&mut inner.tasks)
        };
        for signal in tasks.into_iter().filter_map(|task| task.upgrade()) {
            Self::interrupt(&signal);
        }
    }

    fn interrupt(signal: &TaskSignal) {
        signal.send_if_modified(|current| {
            if matches!(*current, RunSignal::Ready | RunSignal::Paused) {
                *current = RunSignal::Cancelled;
                true
            } else {
                false
            }
        });
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ResourceRequest {
    pub source: ResourceSource,
    pub project_id: String,
    pub resource_type: String,
    pub target: ResourceTarget,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ResourceSource {
    Modrinth,
    Curseforge,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(tag = "mode", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub(crate) enum ResourceTarget {
    Existing {
        version_id: String,
        instance_id: Option<String>,
        file_id: Option<u64>,
        #[serde(default)]
        resource_version_id: Option<String>,
    },
    Create {
        game_version: String,
        loader: String,
        loader_version: Option<String>,
        name: String,
        #[serde(default)]
        file_id: Option<u64>,
        #[serde(default)]
        resource_version_id: Option<String>,
    },
}

#[derive(PartialEq)]
enum Reservation {
    Launch { instance_id: Option<String> },
    Resource(ResourceRequest),
}

pub(crate) type RetrySnapshot = Vec<(String, [u8; 32])>;
pub(crate) type AdmissionCheck = Arc<dyn Fn() -> bool + Send + Sync>;

tokio::task_local! {
    // Only the future reserving this task may attach its admission check.
    pub(crate) static RESERVATION_OWNER: (AdmissionCheck, Option<Instant>, Box<dyn Fn(&DownloadControl, &str) + Send + Sync>);
}

struct PendingTask {
    network_bytes: u64,
    result_instance: Option<(String, String)>,
    admission: Option<AdmissionCheck>,
    start_deadline: Option<Instant>,
    signal: Arc<TaskSignal>,
    reservation: Option<Reservation>,
    claimed: bool,
    check_at_spawn: bool,
}

struct Scheduler {
    jobs: Vec<DownloadJob>,
    live: HashMap<String, PendingTask>,
    active: Option<String>,
    revision: u64,
    last_save: Instant,
    last_progress_emit: Option<Instant>,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            jobs: Vec::new(),
            live: HashMap::new(),
            active: None,
            revision: 0,
            last_save: Instant::now(),
            last_progress_emit: None,
        }
    }
}

type SnapshotEmitter = dyn Fn(DownloadSnapshot) + Send + Sync;

/// The download concurrency bounds: at least one transfer, never more than 16.
const CONNECTIONS_MIN: usize = 1;
const CONNECTIONS_MAX: usize = 16;

fn clamp_connections(limit: usize) -> usize {
    limit.clamp(CONNECTIONS_MIN, CONNECTIONS_MAX)
}

struct ConnectionsState {
    limit: usize,
    in_use: usize,
    waiting: usize,
}

/// How many file transfers may be in flight at once: the download
/// concurrency setting. A transfer holds a permit from its first request to
/// the end of its body.
pub(crate) struct Connections {
    state: Mutex<ConnectionsState>,
    notify: tokio::sync::Notify,
    /// The task whose transfers take these permits now (one runs at a time);
    /// parts record it, so a clear knows which task may resume each part.
    owner: Mutex<Option<String>>,
    #[cfg(test)]
    peak: AtomicUsize,
}

/// One transfer in flight; dropping it frees the connection.
pub(crate) struct ConnectionPermit<'a> {
    connections: &'a Connections,
}

/// Counts one waiter while it waits; cancelling the wait drops this guard too.
struct Waiting<'a> {
    connections: &'a Connections,
}

impl<'a> Waiting<'a> {
    fn new(connections: &'a Connections) -> Self {
        connections.lock().waiting += 1;
        Self { connections }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = self.connections.lock();
        state.waiting = state.waiting.saturating_sub(1);
    }
}

impl Connections {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            state: Mutex::new(ConnectionsState {
                limit: clamp_connections(limit),
                in_use: 0,
                waiting: 0,
            }),
            notify: tokio::sync::Notify::new(),
            owner: Mutex::new(None),
            #[cfg(test)]
            peak: AtomicUsize::new(0),
        }
    }

    /// The running task the transfers belong to, if any.
    pub(crate) fn owner(&self) -> Option<String> {
        self.owner.lock().unwrap_or_else(|error| error.into_inner()).clone()
    }

    fn set_owner(&self, owner: Option<&str>) {
        let mut current = self.owner.lock().unwrap_or_else(|error| error.into_inner());
        if current.as_deref() != owner {
            *current = owner.map(str::to_owned);
        }
    }

    pub(crate) fn set_limit(&self, limit: usize) {
        self.lock().limit = clamp_connections(limit);
        self.notify.notify_waiters();
    }

    #[cfg(test)]
    pub(crate) fn limit(&self) -> usize {
        self.lock().limit
    }

    #[cfg(test)]
    pub(crate) fn in_use(&self) -> usize {
        self.lock().in_use
    }

    /// Takes a permit if one is free; a spare must also leave waiting
    /// transfers their turn.
    fn take(&self, spare: bool) -> Option<ConnectionPermit<'_>> {
        {
            let mut state = self.lock();
            if state.in_use >= state.limit || (spare && state.waiting > 0) {
                return None;
            }
            state.in_use += 1;
            #[cfg(test)]
            self.peak.fetch_max(state.in_use, Ordering::Relaxed);
        }
        Some(ConnectionPermit { connections: self })
    }

    /// Waits for a free connection.
    pub(crate) async fn acquire(&self) -> ConnectionPermit<'_> {
        // Counted as waiting for the whole wait, so no spare slips in between.
        let waiting = Waiting::new(self);
        loop {
            // Register before checking so a permit freed in between wakes us.
            let notified = self.notify.notified();
            pin_mut!(notified);
            notified.as_mut().enable();
            if let Some(permit) = self.take(false) {
                drop(waiting);
                return permit;
            }
            notified.await;
        }
    }

    /// A spare connection for an extra segment: None when all are in use or
    /// any transfer is waiting for one (a waiting file goes first).
    pub(crate) fn try_acquire_spare(&self) -> Option<ConnectionPermit<'_>> {
        self.take(true)
    }

    /// The most permits held at once since the last reset (tests only).
    #[cfg(test)]
    pub(crate) fn peak(&self) -> usize {
        self.peak.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn reset_peak(&self) {
        self.peak.store(0, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ConnectionsState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }
}

impl Drop for ConnectionPermit<'_> {
    fn drop(&mut self) {
        {
            let mut state = self.connections.lock();
            state.in_use = state.in_use.saturating_sub(1);
        }
        self.connections.notify.notify_waiters();
    }
}

pub struct DownloadControl {
    scheduler: Mutex<Scheduler>,
    emitter: Mutex<Option<Arc<SnapshotEmitter>>>,
    #[cfg(test)]
    progress_stages: Mutex<Vec<String>>,
    limit_kib: watch::Sender<u64>,
    next_slot: tokio::sync::Mutex<Instant>,
    journal: Option<PathBuf>,
    retry_folder: Mutex<Option<String>>,
    /// Milliseconds without data before a transfer fails; 0 is the default.
    stall_ms: AtomicU64,
    connections: Connections,
}

impl Default for DownloadControl {
    fn default() -> Self {
        Self {
            scheduler: Mutex::new(Scheduler::default()),
            emitter: Mutex::new(None),
            #[cfg(test)]
            progress_stages: Mutex::new(Vec::new()),
            limit_kib: watch::channel(0).0,
            next_slot: tokio::sync::Mutex::new(Instant::now()),
            journal: None,
            retry_folder: Mutex::new(None),
            stall_ms: AtomicU64::new(0),
            connections: Connections::new(8),
        }
    }
}

fn update_state(job: &mut DownloadJob, status: &str, stage: Option<&str>, message: &str) {
    job.status = status.into();
    if let Some(stage) = stage {
        job.stage = stage.into();
    }
    job.message = message.into();
    job.updated_at = chrono::Utc::now().to_rfc3339();
}

fn snapshot_of(state: &Scheduler) -> DownloadSnapshot {
    let mut tasks: Vec<DownloadJob> = state
        .jobs
        .iter()
        .filter(|job| !is_empty_preview_task(job))
        .cloned()
        .collect();
    for task in &mut tasks {
        task.retryable = !task.pack_deferred && retry_plan(task, &state.jobs).is_ok();
        if let Some(serde_json::Value::Object(payload)) = &mut task.retry {
            payload.remove("gameFolder");
        }
        task.pack_installation = None;
        task.superseded = None; // The journal flag is private to the scheduler.
        task.inherited_parts.clear();
        task.cause = task.error.as_deref().map(crate::errors::expected).filter(|cause| cause.code != "internal.unexpected");
    }
    DownloadSnapshot { revision: state.revision, tasks }
}

/// A new task row, the same for every way a task is created.
struct NewJob<'a> {
    kind: &'a str,
    target: &'a str,
    label: &'a str,
    display_target: Option<&'a str>,
    reservation: Option<Reservation>,
    start_now: bool,
    retry: Option<RetryRequest>,
    retried_from: Option<String>,
}

fn insert_job(state: &mut Scheduler, id: &str, job: NewJob<'_>, folder: Option<&str>) -> Option<()> {
    if job.start_now && state.active.is_some() {
        return None;
    }
    if job.start_now {
        state.active = Some(id.to_owned());
    }
    let time = chrono::Utc::now().to_rfc3339();
    state.jobs.push(DownloadJob {
        id: id.to_owned(),
        kind: job.kind.into(),
        target: job.target.into(),
        label: job.label.into(),
        display_target: job.display_target.map(str::to_owned),
        result_instance_id: None,
        pack_installation: None,
        pack_deferred: false,
        result_game_folder: None,
        status: if job.start_now { "running" } else { "queued" }.into(),
        started: job.start_now,
        stage: "queued".into(),
        completed: 0,
        total: 0,
        bytes_completed: 0,
        bytes_total: 0,
        network_bytes: 0,
        remaining_bytes: None,
        message: if job.start_now { "正在准备" } else { "等待执行" }.into(),
        error: None,
        created_at: time.clone(),
        updated_at: time,
        retry: job.retry.as_ref().map(|request| request.stored_in(folder)),
        retried_from: job.retried_from,
        inherited_parts: Vec::new(),
        superseded: None,
        retryable: false,
        cause: None,
    });
    state.live.insert(
        id.to_owned(),
        PendingTask {
            network_bytes: 0,
            result_instance: None,
            admission: None,
            start_deadline: None,
            signal: Arc::new(watch::channel(RunSignal::Ready).0),
            reservation: job.reservation,
            claimed: false,
            check_at_spawn: false,
        },
    );
    if state.jobs.iter().filter(|job| job.kind != "resource-check").count() > 200 {
        if let Some(index) = state.jobs.iter().position(|job| !state.live.contains_key(&job.id)) {
            let evicted = state.jobs.remove(index);
            for child in state.jobs.iter_mut().filter(|job| job.retried_from.as_ref() == Some(&evicted.id)) {
                for owner in evicted.retried_from.iter().chain(&evicted.inherited_parts) {
                    if !child.inherited_parts.contains(owner) {
                        child.inherited_parts.push(owner.clone());
                    }
                }
            }
        }
    }
    Some(())
}

/// How a retried task is queued: its kind, target and labels.
fn retry_job(request: &RetryRequest) -> (&'static str, String, String, Option<String>) {
    match request {
        RetryRequest::Install { version_id } => ("install", version_id.clone(), format!("Minecraft {version_id}"), None),
        RetryRequest::Loader { loader, game_version, .. } => ("loader", game_version.clone(), format!("安装 {loader}"), None),
        RetryRequest::ModrinthModpack { project_id, name, .. } => (
            "modpack",
            project_id.clone(),
            "安装 Modrinth 整合包".into(),
            name.as_deref().map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned),
        ),
        RetryRequest::CurseforgeModpack { project_id, name, .. } => (
            "modpack",
            project_id.clone(),
            "安装 CurseForge 整合包".into(),
            name.as_deref().map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned),
        ),
        RetryRequest::Resource { request } => ("resource", request.project_id.clone(), resource_label(request).into(), None),
    }
}

// The caller holds the scheduler lock until the replace completes. A progress
// write cannot publish older bytes after a terminal transition.
fn write_journal(path: &Path, jobs: &[DownloadJob]) -> Result<(), String> {
    let kept: Vec<&DownloadJob> = jobs.iter().filter(|job| !is_empty_preview_task(job)).collect();
    let bytes = serde_json::to_vec_pretty(&kept).map_err(|error| error.to_string())?;
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .map_err(|error| error.to_string())?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|error| error.to_string())
}

impl DownloadControl {
    pub fn load(directory: PathBuf, limit: u64, data: &crate::models::Persisted) -> Result<Self, Box<dyn std::error::Error>> {
        let path = directory.join("download-jobs.json");
        let mut result = Self::default();
        result.journal = Some(path.clone());
        result.set_limit(limit);
        let state = result.scheduler.get_mut().unwrap();
        if path.exists() {
            let bytes = fs::read(&path)?;
            match serde_json::from_slice::<Vec<DownloadJob>>(&bytes) {
                Ok(mut jobs) => {
                    // Checks never resume after restart, even if the last journal saw one running.
                    jobs.retain(|job| job.kind != "resource-check" && !is_empty_preview_task(job));
                    // Older journals recorded only the child link, which history cleanup may remove.
                    let retried: std::collections::HashSet<_> = jobs.iter().filter_map(|job| job.retried_from.clone()).collect();
                    for job in &mut jobs {
                        if retried.contains(&job.id) {
                            job.superseded = Some(true);
                        }
                        if matches!(job.status.as_str(), "running" | "paused" | "queued") {
                            update_state(
                                job,
                                "interrupted",
                                Some("interrupted"),
                                "上次运行被中断，可重试继续复用已校验文件",
                            );
                        }
                        job.reconcile_pack(data);
                    }
                    state.jobs = jobs;
                }
                Err(_) => {
                    fs::copy(
                        &path,
                        directory.join(format!(
                            "download-jobs-corrupt-{}.json",
                            uuid::Uuid::new_v4()
                        )),
                    )?;
                }
            }
        }
        write_journal(&path, &state.jobs)?;
        Ok(result)
    }

    pub fn bind_events(&self, app: AppHandle) {
        self.set_emitter(move |snapshot| {
            let _ = app.emit("launcher://tasks", snapshot);
        });
    }

    pub(crate) fn set_emitter(&self, emit: impl Fn(DownloadSnapshot) + Send + Sync + 'static) {
        if let Ok(mut emitter) = self.emitter.lock() {
            *emitter = Some(Arc::new(emit));
        }
    }

    pub fn unbind_events(&self) {
        if let Ok(mut emitter) = self.emitter.lock() {
            *emitter = None;
        }
    }

    fn mutate<T>(
        &self,
        immediate_save: bool,
        edit: impl FnOnce(&mut Scheduler) -> Option<T>,
    ) -> Option<T> {
        let emitter = self.emitter.lock().ok().and_then(|emit| emit.clone());
        let (out, snapshot) = {
            let mut state = self.scheduler.lock().ok()?;
            let out = edit(&mut state)?;
            // Checks have no retry payload or owned parts. Discard them at every terminal transition.
            if immediate_save {
                let Scheduler { jobs, live, .. } = &mut *state;
                jobs.retain(|job| job.kind != "resource-check" || live.contains_key(&job.id));
            }
            // The active task only changes here, under the scheduler lock.
            self.connections.set_owner(state.active.as_deref());
            state.revision += 1;
            if immediate_save || state.last_save.elapsed() >= Duration::from_millis(750) {
                state.last_save = Instant::now();
                if let Some(path) = &self.journal {
                    if let Err(error) = write_journal(path, &state.jobs) {
                        eprintln!("[voxelight/downloads] cannot save task history: {error}");
                    }
                }
            }
            let snapshot = emitter.as_ref().map(|_| snapshot_of(&state));
            (out, snapshot)
        };
        if let (Some(snapshot), Some(emit)) = (snapshot, emitter) {
            emit(snapshot);
        }
        Some(out)
    }

    /// `mutate` for an edit that removes history rows (and only changes the
    /// rows): the journal is saved before anyone sees the edit, and an edit
    /// that cannot be saved is undone and reported, so nothing that depends
    /// on it (a snapshot, a part removed) happens.
    fn mutate_saved<T>(&self, edit: impl FnOnce(&mut Scheduler) -> Option<T>) -> Result<Option<T>, String> {
        let emitter = self.emitter.lock().ok().and_then(|emit| emit.clone());
        let (out, snapshot) = {
            let mut state = self.scheduler.lock().map_err(|_| "下载任务状态异常")?;
            let before = state.jobs.clone();
            let Some(out) = edit(&mut state) else { return Ok(None) };
            if let Some(path) = &self.journal {
                if let Err(error) = write_journal(path, &state.jobs) {
                    state.jobs = before;
                    return Err(format!("无法保存下载记录，历史未清除：{error}"));
                }
            }
            state.last_save = Instant::now();
            self.connections.set_owner(state.active.as_deref());
            state.revision += 1;
            let snapshot = emitter.as_ref().map(|_| snapshot_of(&state));
            (out, snapshot)
        };
        if let (Some(snapshot), Some(emit)) = (snapshot, emitter) {
            emit(snapshot);
        }
        Ok(Some(out))
    }

    /// Only a matching published lock can override a reused record's shared directory.
    pub(crate) fn deferred_pack_directories(&self, config: &crate::models::Config) -> std::collections::HashSet<PathBuf> {
        let packs: Vec<_> = self.scheduler.lock().unwrap_or_else(|e| e.into_inner()).jobs.iter()
            .filter(|job| job.pack_deferred)
            .filter_map(|job| job.pack_installation.clone())
            .collect();
        let folders = config.game_folder_roots();
        packs.into_iter().filter_map(|pack| {
            let folder = folders.iter().find(|folder| crate::models::same_game_folder_path(folder, &pack.game_folder))?;
            let (directory, installed) = pack.check_at(folder)?;
            installed.then_some(directory)
        }).collect()
    }

    pub(crate) fn refresh_deferred_packs(&self, data: &crate::models::Persisted) {
        self.mutate(true, |state| {
            let mut changed = false;
            for job in state.jobs.iter_mut().filter(|job| job.pack_deferred) {
                let had_retry = job.retry.is_some();
                job.reconcile_pack(data);
                changed |= !job.pack_deferred || (had_retry && job.retry.is_none());
            }
            changed.then_some(())
        });
    }

    pub fn snapshot(&self) -> DownloadSnapshot {
        self.scheduler
            .lock()
            .map(|state| snapshot_of(&state))
            .unwrap_or(DownloadSnapshot {
                revision: 0,
                tasks: Vec::new(),
            })
    }

    pub fn list(&self) -> Vec<DownloadJob> {
        self.snapshot().tasks
    }

    #[cfg(test)]
    pub(crate) fn take_progress_stages(&self) -> Vec<String> {
        self.progress_stages
            .lock()
            .map(|mut stages| std::mem::take(&mut *stages))
            .unwrap_or_default()
    }

    fn create_job(
        &self,
        kind: &str,
        target: &str,
        label: &str,
        display_target: Option<&str>,
        reservation: Option<Reservation>,
        start_now: bool,
    ) -> Result<String, String> {
        self.create(NewJob { kind, target, label, display_target, reservation, start_now, retry: None, retried_from: None })
    }

    pub(crate) fn set_retry_folder(&self, folder: &str) {
        *self.retry_folder.lock().unwrap_or_else(|error| error.into_inner()) = Some(folder.to_owned());
    }

    fn current_retry_folder(&self) -> Option<String> {
        let path = self.retry_folder.lock().unwrap_or_else(|error| error.into_inner()).clone()?;
        // Resolve the configured path afresh in case a junction was retargeted.
        Some(crate::processes::configured_game_root(Path::new(&path))
            .map(|root| root.to_string_lossy().into_owned()).unwrap_or(path))
    }

    fn create(&self, job: NewJob<'_>) -> Result<String, String> {
        let folder = job.retry.as_ref().and_then(|_| self.current_retry_folder());
        let id = uuid::Uuid::new_v4().to_string();
        // Immediate starts under the operation lock still need the same
        // session owner and admission deadline as a queued game launch.
        let track_owner = job.reservation.is_some() || matches!(job.kind, "server-start" | "loader");
        let mut refusal = "已有下载或启动准备任务运行";
        self.mutate(true, |state| {
            // Immediate starts bypass wait_for_turn and activate. Check under
            // the scheduler lock before publishing a running task.
            if track_owner && job.start_now {
                let deadline = RESERVATION_OWNER.try_with(|(_, deadline, _)| *deadline).ok().flatten();
                if deadline.is_some_and(|end| Instant::now() >= end) {
                    refusal = CANCELLED;
                    return None;
                }
            }
            insert_job(state, &id, job, folder.as_deref())?;
            if track_owner {
                state.live.get_mut(&id)?.admission = RESERVATION_OWNER.try_with(|(check, _, _)| check.clone()).ok();
            }
            Some(())
        }).ok_or(refusal)?;
        if track_owner {
            let _ = RESERVATION_OWNER.try_with(|(_, _, notify)| notify(self, &id));
        }
        Ok(id)
    }

    pub(crate) fn enqueue(&self, kind: &str, target: &str, label: &str) -> Result<String, String> {
        self.create_job(kind, target, label, None, None, false)
    }

    /// A queued task that records how to run it again.
    pub(crate) fn enqueue_recorded(&self, kind: &str, target: &str, label: &str, request: RetryRequest) -> Result<String, String> {
        self.create(NewJob { kind, target, label, display_target: None, reservation: None, start_now: false, retry: Some(request), retried_from: None })
    }

    /// A task that starts now and records how to run it again.
    pub(crate) fn begin_recorded(
        &self,
        kind: &str,
        target: &str,
        label: &str,
        display_target: Option<&str>,
        request: RetryRequest,
    ) -> Result<String, String> {
        self.create(NewJob { kind, target, label, display_target, reservation: None, start_now: true, retry: Some(request), retried_from: None })
    }

    /// The payload recorded for `id`, if this build can read it.
    pub(crate) fn retry_of(&self, id: &str) -> Option<RetryRequest> {
        let state = self.scheduler.lock().ok()?;
        state.jobs.iter().find(|job| job.id == id)?.retry_request()
    }

    /// Replaces (or clears) the payload, e.g. once "latest" is resolved, or when
    /// a failure kept files that a second run would duplicate.
    pub(crate) fn set_retry(&self, id: &str, request: Option<RetryRequest>) {
        self.mutate(true, |state| {
            let job = state.jobs.iter_mut().find(|job| job.id == id)?;
            job.retry = request.as_ref().map(|request| request.stored_in(job.retry_folder()));
            Some(())
        });
    }

    /// Checks that `id` can run again and queues the new task, in one step, so
    /// two clicks cannot both retry it.
    pub(crate) fn queue_retry(&self, id: &str) -> Result<(String, RetryRequest), String> {
        self.queue_retry_checked(id, None)
    }

    fn queue_retry_checked(
        &self,
        id: &str,
        approved: Option<([u8; 32], &AdmissionCheck)>,
    ) -> Result<(String, RetryRequest), String> {
        let new_id = uuid::Uuid::new_v4().to_string();
        let folder = self.current_retry_folder();
        let mut refusal = None;
        let request = self.mutate(true, |state| {
            let job = state.jobs.iter().find(|job| job.id == id);
            let plan = match job {
                Some(job) => retry_plan(job, &state.jobs),
                None => Err("任务不存在"),
            };
            let request = match plan {
                Ok(request) => request,
                Err(reason) => {
                    refusal = Some(reason.to_owned());
                    return None;
                }
            };
            if let Some((digest, _)) = approved {
                if !job.is_some_and(|job| job.status == "failed") || request.digest() != digest {
                    refusal = Some(RETRY_UNSUPPORTED.to_owned());
                    return None;
                }
            }
            if let Some(saved) = job?.retry_folder() {
                if let Err(error) = DownloadJob::check_retry_folder(saved, folder.as_deref()) {
                    refusal = Some(error);
                    return None;
                }
            }
            // Storage may have returned or the original install may have
            // reappeared since the interrupted task was offered for retry.
            if let Some(pack) = &job?.pack_installation {
                let configured = self.retry_folder.lock().ok()?.clone();
                let installed = configured.as_deref()
                    .filter(|path| crate::models::same_game_folder_path(path, &pack.game_folder))
                    .and_then(|path| pack.check_at(path))
                    .map(|(_, installed)| installed);
                if installed != Some(false) {
                    // Publish the refusal too. Otherwise a stale Retry button
                    // survives until restart, even after a matching receipt.
                    let row = state.jobs.iter_mut().find(|row| row.id == id)?;
                    if row.status == "interrupted" {
                        row.pack_deferred = true;
                    }
                    return Some(Err(RETRY_UNSUPPORTED.to_owned()));
                }
            }
            let (kind, target, label, display) = retry_job(&request);
            // A resource retry is claimed like a first run, with the identical request.
            let reservation = match &request {
                RetryRequest::Resource { request } => Some(Reservation::Resource(request.clone())),
                _ => None,
            };
            insert_job(state, &new_id, NewJob {
                kind,
                target: &target,
                label: &label,
                display_target: display.as_deref(),
                reservation,
                start_now: false,
                retry: Some(request.clone()),
                retried_from: Some(id.to_owned()),
            }, folder.as_deref())?;
            if let Some(parent) = state.jobs.iter_mut().find(|job| job.id == id) {
                parent.superseded = Some(true);
            }
            if let Some((_, check)) = approved {
                state.live.get_mut(&new_id)?.admission = Some(check.clone());
            }
            Some(Ok(request))
        });
        match (request, refusal) {
            (Some(result), _) => result.map(|request| (new_id, request)),
            (None, Some(reason)) => Err(reason),
            (None, None) => Err("下载任务状态异常".into()),
        }
    }

    pub(crate) fn failed_retry_snapshot(&self) -> (Vec<DownloadJob>, RetrySnapshot) {
        let jobs = self.list();
        jobs.iter()
            .filter(|job| job.status == "failed" && job.retryable)
            .filter_map(|job| {
                let request = retry_plan(job, &jobs).ok()?;
                Some((job.clone(), (job.id.clone(), request.digest())))
            })
            .unzip()
    }

    pub(crate) fn queue_approved_retries(
        &self,
        snapshot: RetrySnapshot,
        check: AdmissionCheck,
    ) -> (Vec<(String, RetryRequest)>, Vec<String>) {
        let mut skipped: Vec<_> = self.list().into_iter()
            .filter(|job| job.status == "failed" && !snapshot.iter().any(|(id, _)| *id == job.id))
            .map(|job| job.id)
            .collect();
        let mut queued = Vec::new();
        for (id, digest) in snapshot {
            match self.queue_retry_checked(&id, Some((digest, &check))) {
                Ok(task) => queued.push(task),
                Err(_) => skipped.push(id),
            }
        }
        (queued, skipped)
    }

    /// Retries every finished failed task that can still run, in history
    /// order, through `queue_retry` (so the already-retried and unsupported
    /// rules are the same as for one task). Every failed task that is not
    /// queued is counted as skipped.
    pub(crate) fn queue_failed_retries(&self) -> Result<QueuedRetries, String> {
        let failed: Vec<String> = self
            .scheduler
            .lock()
            .map_err(|_| "下载任务状态异常")?
            .jobs
            .iter()
            .filter(|job| job.status == "failed")
            .map(|job| job.id.clone())
            .collect();
        let mut queued = Vec::new();
        let mut skipped = 0;
        for id in failed {
            match self.queue_retry(&id) {
                Ok((new_id, request)) => queued.push((new_id, request)),
                Err(_) => skipped += 1,
            }
        }
        Ok(QueuedRetries { queued, skipped })
    }

    /// Removes every failed or cancelled finished task from the history, saves
    /// the journal and publishes the new snapshot. Refused while a task is
    /// running or queued. Then frees the parts no kept task can resume: each
    /// part records the tasks that used it, so a part is kept only while one
    /// of them is paused or interrupted and retryable (a row already retried,
    /// or one with no runner, never resumes). A part without that record is
    /// kept while any such task exists. Removal goes through the store's
    /// locks, so a part anything still holds is kept.
    pub(crate) fn clear_unfinished(&self, stores: &[crate::parts::PartStore]) -> Result<ClearUnfinishedResult, String> {
        self.clear_history(stores, false)
    }

    /// The history clear behind the Downloads page: failed and cancelled rows,
    /// and with `include_completed` the completed ones too. Paused and
    /// interrupted rows stay (they can resume), and the same refusal and part
    /// rules as `clear_unfinished` apply.
    pub(crate) fn clear_history(&self, stores: &[crate::parts::PartStore], include_completed: bool) -> Result<ClearUnfinishedResult, String> {
        self.clear_history_if(stores, include_completed, || true)
    }

    fn clear_history_if(
        &self,
        stores: &[crate::parts::PartStore],
        include_completed: bool,
        admit: impl FnOnce() -> bool,
    ) -> Result<ClearUnfinishedResult, String> {
        let mut refusal: Option<&'static str> = None;
        let mut resumable = std::collections::HashSet::new();
        let tasks = self.mutate_saved(|state| {
            if state.jobs.iter().any(|job| matches!(job.status.as_str(), "running" | "queued")) {
                refusal = Some(BUSY);
                return None;
            }
            if !admit() {
                refusal = Some(CANCELLED);
                return None;
            }
            let before = state.jobs.len();
            // Capture every owner before deleting links. Even a surviving
            // ancestor can become unreachable through a cancelled retry.
            let chains: Vec<_> = state.jobs.iter().enumerate()
                .filter(|(_, job)| resumes_parts(job, &state.jobs))
                .map(|(index, job)| (index, retry_ancestors(&job.id, &state.jobs)))
                .collect();
            for (index, chain) in chains {
                let job = &mut state.jobs[index];
                resumable.insert(job.id.clone());
                resumable.extend(chain.iter().cloned());
                job.inherited_parts = chain;
            }
            state.jobs.retain(|job| !(matches!(job.status.as_str(), "failed" | "cancelled") || include_completed && job.status == "completed"));
            Some(before - state.jobs.len())
        })?;
        match (tasks, refusal) {
            (Some(tasks), _) => {
                // Nothing was kept by an empty clear: leave every part alone.
                let bytes = if tasks == 0 { 0 } else { crate::parts::remove_unowned(stores, &resumable) };
                Ok(ClearUnfinishedResult { tasks, bytes })
            }
            (None, Some(reason)) => Err(reason.into()),
            (None, None) => Err("下载任务状态异常".into()),
        }
    }

    /// Whether a task runs, waits or is paused (a lock failure counts as yes).
    pub(crate) fn has_unfinished(&self) -> bool {
        self.scheduler
            .lock()
            .map(|state| state.jobs.iter().any(|job| matches!(job.status.as_str(), "running" | "queued" | "paused")))
            .unwrap_or(true)
    }

    /// Removes all finished task history when idle (used by factory reset).
    pub(crate) fn clear_all_history(&self, stores: &[crate::parts::PartStore]) -> Result<ClearUnfinishedResult, String> {
        let mut refusal: Option<&'static str> = None;
        let tasks = self.mutate_saved(|state| {
            if state.jobs.iter().any(|job| matches!(job.status.as_str(), "running" | "queued" | "paused")) {
                refusal = Some(BUSY);
                return None;
            }
            let before = state.jobs.len();
            state.jobs.clear();
            Some(before)
        })?;
        match (tasks, refusal) {
            (Some(tasks), _) => {
                let bytes = crate::parts::remove_unreferenced(stores);
                Ok(ClearUnfinishedResult { tasks, bytes })
            }
            (None, Some(reason)) => Err(reason.into()),
            (None, None) => Err("下载任务状态异常".into()),
        }
    }

    /// Runs a queued task when its turn comes: behind the operation lock,
    /// with cancel honoured while it waits, and its result recorded.
    pub(crate) async fn run_queued<T, F, Fut>(&self, operation: &tokio::sync::Mutex<()>, id: &str, run: F) -> Option<Result<T, String>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, String>>,
    {
        let Ok(_guard) = self.wait_for_turn(operation, id).await else {
            return None;
        };
        if !self.activate(id) {
            return None;
        }
        let result = run().await;
        self.finish(id, result.as_ref().err().map(String::as_str));
        Some(result)
    }

    pub fn reserve_launch(
        &self,
        version: &str,
        instance: Option<String>,
    ) -> Result<String, String> {
        self.create_job(
            "launch",
            version,
            &format!("启动 Minecraft {version}"),
            None,
            Some(Reservation::Launch { instance_id: instance }),
            false,
        )
    }

    pub fn claim_launch(
        &self,
        id: &str,
        version: &str,
        instance: Option<&str>,
    ) -> Result<(), String> {
        self.claim(id, "launch", version, &Reservation::Launch {
            instance_id: instance.map(str::to_owned),
        })
    }

    pub(crate) fn reserve_resource(&self, request: ResourceRequest) -> Result<String, String> {
        let label = resource_label(&request);
        let project_id = request.project_id.clone();
        let retry = RetryRequest::Resource { request: request.clone() };
        self.create(NewJob {
            kind: "resource",
            target: &project_id,
            label,
            display_target: None,
            reservation: Some(Reservation::Resource(request)),
            start_now: false,
            retry: Some(retry),
            retried_from: None,
        })
    }

    pub(crate) fn claim_resource(&self, id: &str, request: ResourceRequest) -> Result<(), String> {
        let project_id = request.project_id.clone();
        self.claim(id, "resource", &project_id, &Reservation::Resource(request))
    }

    fn claim(&self, id: &str, kind: &str, target: &str, reservation: &Reservation) -> Result<(), String> {
        let mut state = self.scheduler.lock().map_err(|_| "下载任务状态异常")?;
        let job = state
            .jobs
            .iter()
            .find(|job| job.id == id)
            .ok_or("任务不存在")?;
        if job.kind != kind || job.target != target {
            return Err("任务不存在".into());
        }
        if job.status == "cancelled" {
            return Err(CANCELLED.into());
        }
        let live = state.live.get_mut(id).ok_or("任务不存在")?;
        if live.reservation.as_ref() != Some(reservation) || live.claimed {
            return Err("任务不存在".into());
        }
        live.claimed = true;
        Ok(())
    }

    /// No task is running or waiting (a lock failure counts as busy).
    pub(crate) fn is_idle(&self) -> bool {
        self.scheduler
            .lock()
            .map(|state| state.live.is_empty() && state.active.is_none())
            .unwrap_or(false)
    }

    pub fn activate(&self, id: &str) -> bool {
        self.mutate(true, |state| {
            if state.active.is_some() {
                return None;
            }
            let job = state.jobs.iter_mut().find(|job| job.id == id)?;
            if job.status != "queued" {
                return None;
            }
            // Cancellation or expiry can win between receiving the lock and activation.
            let task = state.live.get(id)?;
            if *task.signal.borrow() == RunSignal::Cancelled
                || task.start_deadline.is_some_and(|deadline| Instant::now() >= deadline)
            {
                state.live.remove(id);
                update_state(job, "cancelled", Some("cancelled"), CANCELLED);
                return Some(false);
            }
            state.active = Some(id.into());
            job.started = true;
            update_state(job, "running", None, "正在准备");
            Some(true)
        })
        .unwrap_or(false)
    }

    pub fn begin(&self, kind: &str, target: &str, label: &str) -> Result<String, String> {
        self.create_job(kind, target, label, None, None, true)
    }

    pub(crate) fn begin_with_display(
        &self,
        kind: &str,
        target: &str,
        label: &str,
        display_target: &str,
    ) -> Result<String, String> {
        self.create_job(kind, target, label, Some(display_target), None, true)
    }

    /// A failed journal write must stop publication. Progress saves can be
    /// best effort, but this is the only link from Retry to the installed pack.
    pub(crate) fn prepare_pack_install(&self, instance: &Instance, lock_sha256: String) -> Result<String, String> {
        let mut state = self.scheduler.lock().map_err(|_| CANCELLED)?;
        let id = state.active.clone().ok_or(CANCELLED)?;
        let job = state.jobs.iter_mut().find(|job| job.id == id && job.kind == "modpack").ok_or(CANCELLED)?;
        job.pack_installation = Some(PackInstallation {
            game_folder: instance.game_folder.clone(),
            version: instance.version_id.clone(),
            lock_sha256,
        });
        if let Some(path) = &self.journal {
            write_journal(path, &state.jobs)?;
        }
        Ok(id)
    }

    // A queued install returns to its runner before the terminal snapshot is published.
    pub(crate) fn record_instance(&self, id: &str, instance: &Instance) {
        let Ok(mut state) = self.scheduler.lock() else { return };
        if let Some(task) = state.live.get_mut(id) {
            task.result_instance = Some((instance.id.clone(), instance.game_folder.clone()));
        }
    }

    pub(crate) fn finish_with_result(&self, id: &str, result: Result<&Instance, &String>) {
        if let Ok(instance) = result {
            self.record_instance(id, instance);
        }
        self.finish(id, result.err().map(String::as_str));
    }

    /// Returns true when cancellation took precedence over a failure.
    pub fn finish(&self, id: &str, error: Option<&str>) -> bool {
        self.mutate(true, |state| {
            let job = state.jobs.iter_mut().find(|job| job.id == id)?;
            let task = state.live.remove(id)?;
            job.network_bytes = task.network_bytes;
            // Session cancellation can also set this signal outside the scheduler.
            let previous = task.signal.send_replace(RunSignal::Finished);
            let cancelled = error.is_some() && previous == RunSignal::Cancelled;
            if let (None, Some((instance, folder))) = (error, task.result_instance) {
                job.result_instance_id = Some(instance);
                job.result_game_folder = (!folder.is_empty()).then_some(folder);
            }
            let (status, stage, message) = match error {
                None => ("completed", "complete", "任务完成"),
                Some(_) if cancelled => ("cancelled", "cancelled", CANCELLED),
                Some(error) => ("failed", "failed", error),
            };
            update_state(job, status, Some(stage), message);
            job.error = if cancelled && job.kind == "launch" {
                Some(CANCELLED.to_owned())
            } else {
                error.map(str::to_owned)
            };
            if state.active.as_deref() == Some(id) {
                state.active = None;
            }
            Some(cancelled)
        }).unwrap_or(false)
    }

    /// Stamp progress synchronously while on the source task's stack. Do not
    /// feed it back through app listeners that can run after the task changes.
    pub fn record_progress(&self, mut progress: ProgressEvent) -> Option<ProgressEvent> {
        let emitter = self.emitter.lock().ok().and_then(|emit| emit.clone());
        let (event, snapshot) = {
            let mut state = self.scheduler.lock().ok()?;
            let id = state.active.clone()?;
            {
                let task = state.live.get(&id)?;
                if *task.signal.borrow() == RunSignal::Cancelled {
                    return None;
                }
            }
            let network_bytes = state.live.get(&id)?.network_bytes;
            let job = state.jobs.iter_mut().find(|job| job.id == id)?;
            // A nested game install shows its amounts and speed under the stage of
            // the enclosing resource task, and cannot finish that task.
            if job.kind == "resource" && job.stage == "resource-loader" && !progress.stage.starts_with("resource-") {
                if progress.stage == "complete" {
                    return None;
                }
                progress.stage.clone_from(&job.stage);
            }
            let previous_stage = job.stage.clone();
            let previous_completed = job.completed;
            let resource_task = job.kind == "resource";
            job.network_bytes = network_bytes;
            // A retry can increase the remaining work without moving the bar back.
            job.remaining_bytes = (progress.stage == "resource-download")
                .then(|| progress.bytes_total.saturating_sub(progress.bytes_completed));
            if progress.stage == "resource-download"
                && job.stage == progress.stage && job.bytes_total == progress.bytes_total
            {
                progress.bytes_completed = progress.bytes_completed.max(job.bytes_completed);
            }
            progress.task_id.clone_from(&id);
            progress.operation.clone_from(&job.kind);
            job.stage.clone_from(&progress.stage);
            job.message.clone_from(&progress.message);
            job.completed = progress.completed;
            job.total = progress.total;
            job.bytes_completed = progress.bytes_completed;
            job.bytes_total = progress.bytes_total;
            job.updated_at = chrono::Utc::now().to_rfc3339();
            self.connections.set_owner(state.active.as_deref());
            state.revision += 1;
            if state.last_save.elapsed() >= Duration::from_millis(750) {
                state.last_save = Instant::now();
                if let Some(path) = &self.journal {
                    if let Err(error) = write_journal(path, &state.jobs) {
                        eprintln!("[voxelight/downloads] cannot save task history: {error}");
                    }
                }
            }
            let snapshot_due = previous_stage != progress.stage
                || (resource_task && progress.completed != previous_completed)
                || state.last_progress_emit.map_or(true, |at| at.elapsed() >= PROGRESS_SNAPSHOT_INTERVAL);
            let snapshot = if snapshot_due {
                state.last_progress_emit = Some(Instant::now());
                emitter.as_ref().map(|_| snapshot_of(&state))
            } else {
                None
            };
            #[cfg(test)]
            if let Ok(mut stages) = self.progress_stages.lock() {
                stages.push(progress.stage.clone());
            }
            (Some(progress), snapshot)
        };
        if let (Some(snapshot), Some(emit)) = (snapshot, emitter) {
            emit(snapshot);
        }
        event
    }

    pub fn set_paused(&self, id: &str, paused: bool) {
        self.mutate(true, |state| {
            if state.active.as_deref() != Some(id) {
                return None;
            }
            let live = state.live.get(id)?;
            let signal = &live.signal;
            let next = if paused {
                RunSignal::Paused
            } else {
                RunSignal::Ready
            };
            let job = state.jobs.iter_mut().find(|job| job.id == id)?;
            if !signal.send_if_modified(|previous| {
                if !matches!(*previous, RunSignal::Ready | RunSignal::Paused) || *previous == next {
                    return false;
                }
                *previous = next;
                true
            }) {
                return None;
            }
            job.status = if paused { "paused" } else { "running" }.into();
            job.updated_at = chrono::Utc::now().to_rfc3339();
            Some(())
        });
    }

    pub(crate) fn cancel_resource_checks(&self, target: &str) {
        // Signal the whole group under one lock so no waiter can activate between cancellations.
        let Ok(state) = self.scheduler.lock() else { return };
        for job in &state.jobs {
            if job.kind == "resource-check" && job.target == target {
                if let Some(task) = state.live.get(&job.id) {
                    TurnReservations::interrupt(&task.signal);
                }
            }
        }
    }

    pub fn cancel(&self, id: &str) {
        self.mutate(true, |state| {
            let job = state.jobs.iter_mut().find(|job| job.id == id)?;
            let live = state.live.get(id)?;
            let signal = &live.signal;
            let current = *signal.borrow();
            if current == RunSignal::Starting
                || (current == RunSignal::Cancelled && state.active.as_deref() == Some(id))
            {
                return None;
            }
            signal.send_replace(RunSignal::Cancelled);
            if state.active.as_deref() != Some(id) {
                update_state(job, "cancelled", Some("cancelled"), CANCELLED);
                state.live.remove(id);
            }
            Some(())
        });
    }

    fn active_signal(&self) -> Option<watch::Receiver<RunSignal>> {
        let state = self.scheduler.lock().ok()?;
        Some(state.live.get(state.active.as_ref()?)?.signal.subscribe())
    }

    pub async fn wait_for_turn<'a>(
        &self,
        operation: &'a tokio::sync::Mutex<()>,
        id: &str,
    ) -> Result<tokio::sync::MutexGuard<'a, ()>, String> {
        let (signal, admission, deadline, retry_folder) = {
            let state = self.scheduler.lock().map_err(|_| "下载任务状态异常")?;
            let pending = state.live.get(id).ok_or(CANCELLED)?;
            let folder = state.jobs.iter().find(|job| job.id == id).and_then(DownloadJob::retry_folder);
            (pending.signal.subscribe(), pending.admission.clone(), pending.start_deadline, folder.map(str::to_owned))
        };
        // Only bound the queue wait. Once activated, a task owns its cleanup and commit.
        let wait = race_cancellation(signal, operation.lock());
        let guard = match deadline {
            Some(end) => tokio::time::timeout_at(end.into(), wait).await.unwrap_or_else(|_| Err(CANCELLED.into())),
            None => wait.await,
        }.inspect_err(|_| {
            // A session stop signals the waiter without taking the scheduler.
            self.cancel(id);
        })?;
        // A ready lock may win the timeout poll even after the deadline.
        if admission.is_some_and(|check| !check()) || deadline.is_some_and(|end| Instant::now() >= end) {
            self.cancel(id);
            return Err(CANCELLED.into());
        }
        // A folder switch can win the operation lock while a recorded task waits.
        if let Some(saved) = retry_folder {
            if let Err(error) = DownloadJob::check_retry_folder(&saved, self.current_retry_folder().as_deref()) {
                self.finish(id, Some(&error));
                return Err(error);
            }
        }
        Ok(guard)
    }

    pub async fn checkpoint(&self) -> Result<(), String> {
        match self.active_signal() {
            Some(signal) => checkpoint(signal).await,
            None => Ok(()),
        }
    }

    /// Capture this task's signal before spawning a blocking scan. A worker
    /// that outlives its caller must never start following the next task.
    pub(crate) fn blocking_checkpoint(&self) -> impl Fn() -> Result<(), String> + Send + 'static {
        let signal = self.active_signal();
        move || match &signal {
            Some(signal) => tokio::runtime::Handle::current().block_on(checkpoint(signal.clone())),
            None => Ok(()),
        }
    }

    /// How long a transfer may go without data (crate::parts::STALL).
    pub(crate) fn stall_limit(&self) -> Duration {
        match self.stall_ms.load(Ordering::Relaxed) {
            0 => crate::parts::STALL,
            ms => Duration::from_millis(ms),
        }
    }

    pub(crate) async fn wait_for_stall(&self) {
        let limit = self.stall_limit();
        let Some(mut signal) = self.active_signal() else {
            return tokio::time::sleep(limit).await;
        };
        loop {
            let paused = *signal.borrow_and_update() == RunSignal::Paused;
            if paused {
                if signal.changed().await.is_err() {
                    return;
                }
            } else if !matches!(tokio::time::timeout(limit, signal.changed()).await, Ok(Ok(()))) {
                return;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_stall_limit(&self, limit: Duration) {
        self.stall_ms.store(limit.as_millis().max(1) as u64, Ordering::Relaxed);
    }

    pub(crate) fn task_cancellation(&self) -> TaskCancellation {
        TaskCancellation(self.active_signal())
    }

    pub async fn during_cancellable_io<F: Future>(&self, future: F) -> Result<F::Output, String> {
        self.task_cancellation().during(future).await
    }

    /// Recheck the Lumen owner outside the scheduler lock, including after
    /// any additional wait for the signed-in account. A launcher update can
    /// cancel sessions while it owns the configuration lock.
    pub(crate) fn check_spawn(&self, task_id: &str) -> Result<(), String> {
        let (admission, signal) = {
            let state = self.scheduler.lock().map_err(|_| CANCELLED)?;
            let task = state.live.get(task_id).ok_or(CANCELLED)?;
            if !task.check_at_spawn {
                return Ok(());
            }
            (task.admission.clone(), task.signal.clone())
        };
        if !admission.is_some_and(|check| check()) {
            signal.send_replace(RunSignal::Cancelled);
            return Err(CANCELLED.into());
        }
        Ok(())
    }

    /// Starts a helper process (an installer or a patcher) for the active task
    /// unless it was cancelled. The check and the start hold the task signal,
    /// so a cancel that returned first stops the start, and a later one waits
    /// for it and then ends the process through the task's cancellable wait.
    pub(crate) async fn spawn_unless_cancelled<T>(
        &self,
        spawn: impl FnOnce() -> std::io::Result<T>,
    ) -> Result<std::io::Result<T>, String> {
        let mut spawn = Some(spawn);
        loop {
            self.checkpoint().await?;
            let signal = {
                let state = self.scheduler.lock().map_err(|_| "下载任务状态异常")?;
                match state.active.as_ref().and_then(|id| state.live.get(id)) {
                    Some(task) => task.signal.clone(),
                    None => return Ok(spawn.take().ok_or(CANCELLED)?()),
                }
            };
            let (mut started, mut paused) = (None, false);
            signal.send_if_modified(|current| {
                match *current {
                    RunSignal::Ready | RunSignal::Starting => started = spawn.take().map(|spawn| spawn()),
                    RunSignal::Paused => paused = true,
                    RunSignal::Cancelled | RunSignal::Finished => {}
                }
                false
            });
            match started {
                Some(result) => return Ok(result),
                None if paused => continue,
                None => return Err(CANCELLED.into()),
            }
        }
    }

    /// Cancellation and starting the operating-system process have one ordering.
    /// If spawning won already, the normal Stop action owns that live game.
    pub async fn start_game<T>(
        &self,
        task_id: &str,
        start: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let mut start = Some(start);
        self.start_game_checked(task_id, |claim| {
            claim()?;
            start.take().ok_or(CANCELLED)?()
        }).await
    }

    /// Keep the task cancellable during final verification and account admission.
    /// Claim once, immediately before spawn. A pause repeats the checks on resume.
    pub(crate) async fn start_game_checked<T>(
        &self,
        task_id: &str,
        mut verify: impl FnMut(&mut dyn FnMut() -> Result<(), String>) -> Result<T, String>,
    ) -> Result<T, String> {
        loop {
            self.checkpoint().await?;
            self.check_spawn(task_id)?;
            let mut paused = false;
            let result = verify(&mut || {
                self.check_spawn(task_id)?;
                let state = self.scheduler.lock().map_err(|_| CANCELLED)?;
                if state.active.as_deref() != Some(task_id) {
                    return Err(CANCELLED.into());
                }
                let task = state.live.get(task_id).ok_or(CANCELLED)?;
                // Lumen can also cancel independently of the scheduler lock.
                if task.signal.send_if_modified(|current| {
                    paused = *current == RunSignal::Paused;
                    if *current != RunSignal::Ready {
                        return false;
                    }
                    *current = RunSignal::Starting;
                    true
                }) {
                    Ok(())
                } else {
                    Err(CANCELLED.into())
                }
            });
            if !paused {
                return result;
            }
        }
    }

    pub fn set_limit(&self, kib: u64) {
        self.limit_kib.send_if_modified(|limit| {
            let changed = *limit != kib;
            *limit = kib;
            changed
        });
    }

    pub(crate) fn connections(&self) -> &Connections {
        &self.connections
    }

    pub fn set_concurrency(&self, limit: usize) {
        self.connections.set_limit(limit);
    }

    /// Waits for a connection while the active task can still be cancelled.
    pub(crate) async fn connection(&self) -> Result<ConnectionPermit<'_>, String> {
        let permit = self.during_cancellable_io(self.connections.acquire()).await?;
        // A pause that began while waiting holds the request back.
        self.checkpoint().await?;
        Ok(permit)
    }

    #[cfg(test)]
    pub(crate) fn limit_for_test(&self) -> u64 {
        *self.limit_kib.borrow()
    }

    pub async fn throttle(&self, bytes: usize) -> Result<(), String> {
        // Only fresh response bytes pass through the foreground limiter.
        let signal = self.scheduler.lock().ok().and_then(|mut state| {
            let Scheduler { active, live, .. } = &mut *state;
            let task = live.get_mut(active.as_ref()?)?;
            task.network_bytes = task.network_bytes.saturating_add(bytes as u64);
            Some(task.signal.subscribe())
        });
        self.wait_for_bandwidth(bytes, signal).await
    }

    pub(crate) async fn throttle_preview(&self, bytes: usize) -> Result<(), String> {
        self.wait_for_bandwidth(bytes, None).await
    }

    async fn wait_for_bandwidth(
        &self,
        bytes: usize,
        signal: Option<watch::Receiver<RunSignal>>,
    ) -> Result<(), String> {
        let mut remaining = bytes;
        let mut limits = self.limit_kib.subscribe();
        loop {
            if let Some(signal) = &signal {
                checkpoint(signal.clone()).await?;
            }
            if remaining == 0 || *limits.borrow() == 0 {
                return Ok(());
            }
            // The FIFO lock covers just one slice. Dropping its future also releases the turn.
            let step = async {
                let mut slot = self.next_slot.lock().await;
                let limit = *limits.borrow_and_update();
                if limit == 0 {
                    return remaining;
                }
                let rate = limit.saturating_mul(1024);
                let count = (remaining as u64).min(rate / 4) as usize;
                let now = Instant::now();
                // A Windows timer can fire more than 15 ms late. Make up for it across
                // short chunks, without banking idle time.
                let start = if now.duration_since(*slot) <= Duration::from_millis(50) { *slot } else { now };
                let end = start + Duration::from_secs_f64(count as f64 / rate as f64);
                let delay = tokio::time::sleep_until(end.into());
                let changed = limits.changed();
                pin_mut!(delay, changed);
                match futures_util::future::select(delay, changed).await {
                    Either::Left(_) => {
                        *slot = end;
                        count
                    }
                    Either::Right(_) => {
                        *slot = Instant::now();
                        count.min((slot.duration_since(start).as_secs_f64() * rate as f64) as usize)
                    }
                }
            };
            remaining -= match &signal {
                Some(signal) => race_cancellation(signal.clone(), step).await?,
                None => step.await,
            };
        }
    }
}

async fn checkpoint(mut signal: watch::Receiver<RunSignal>) -> Result<(), String> {
    loop {
        let current = *signal.borrow_and_update();
        match current {
            RunSignal::Cancelled | RunSignal::Finished => return Err(CANCELLED.into()),
            RunSignal::Ready | RunSignal::Starting => return Ok(()),
            RunSignal::Paused => {
                signal.changed().await.map_err(|_| CANCELLED)?;
            }
        }
    }
}

async fn wait_cancelled(mut signal: watch::Receiver<RunSignal>) {
    let _ = signal
        .wait_for(|signal| matches!(signal, RunSignal::Cancelled | RunSignal::Finished))
        .await;
}

async fn race_cancellation<F: Future>(
    signal: watch::Receiver<RunSignal>,
    future: F,
) -> Result<F::Output, String> {
    let cancellation = wait_cancelled(signal);
    pin_mut!(cancellation, future);
    match futures_util::future::select(cancellation, future).await {
        Either::Left(_) => Err(CANCELLED.into()),
        Either::Right((output, _)) => Ok(output),
    }
}

#[tauri::command]
pub fn list_download_tasks(state: State<'_, Arc<LauncherState>>) -> DownloadSnapshot {
    state.control.snapshot()
}
#[tauri::command]
pub fn set_download_paused(
    state: State<'_, Arc<LauncherState>>,
    task_id: String,
    paused: bool,
) -> DownloadSnapshot {
    state.control.set_paused(&task_id, paused);
    state.control.snapshot()
}
#[tauri::command]
pub fn cancel_download_task(
    state: State<'_, Arc<LauncherState>>,
    task_id: String,
) -> DownloadSnapshot {
    state.control.cancel(&task_id);
    state.control.snapshot()
}
#[tauri::command]
pub async fn reserve_launch_task(
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    instance_id: Option<String>,
    request_id: Option<String>,
) -> AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            crate::storage::validate_id(&version_id)?;
            if let Some(id) = instance_id.as_deref() {
                crate::storage::validate_id(id)?;
            }
            let state = state.inner().clone();
            let task = tauri::async_runtime::spawn_blocking(move || {
                state.control.reserve_launch(&version_id, instance_id)
            });
            match task.await {
                Ok(result) => Ok(result?),
                Err(error) => Err(format!("启动任务预留失败：{error}").into()),
            }
        })
        .await
}

#[tauri::command]
pub async fn queue_install(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    version_id: String,
    request_id: Option<String>,
) -> Result<String, String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            crate::storage::validate_id(&version_id)?;
            let id = state.control.enqueue_recorded(
                "install",
                &version_id,
                &format!("Minecraft {version_id}"),
                RetryRequest::Install { version_id: version_id.clone() },
            )?;
            spawn_install(app, state.inner().clone(), id.clone(), version_id);
            Ok(id)
        })
        .await
}
fn spawn_install(app: AppHandle, state: Arc<LauncherState>, id: String, version: String) {
    tauri::async_runtime::spawn(async move {
        let result = state.control.run_queued(&state.operation, &id, || minecraft::install(&state, &app, &version)).await;
        if let Some(Err(error)) = result {
            minecraft::log(&app, &state, "error", error);
        }
    });
}

/// Starts the runner for a retried task; the task is already queued.
pub(crate) fn spawn_retry(app: AppHandle, state: Arc<LauncherState>, id: String, request: RetryRequest) {
    match request {
        RetryRequest::Install { version_id } => spawn_install(app, state, id, version_id),
        RetryRequest::Loader { loader, game_version, loader_version } => {
            tauri::async_runtime::spawn(crate::loaders::run_queued_loader(app, state, id, loader, game_version, loader_version));
        }
        RetryRequest::ModrinthModpack { project_id, modpack_version_id, name, include_optional } => {
            tauri::async_runtime::spawn(crate::modpacks::run_queued_modpack(
                app,
                state,
                id,
                project_id,
                modpack_version_id,
                name,
                include_optional,
            ));
        }
        RetryRequest::CurseforgeModpack { project_id, file_id, name, include_optional } => {
            tauri::async_runtime::spawn(crate::modpacks::run_queued_curseforge_modpack(
                app,
                state,
                id,
                project_id,
                file_id,
                name,
                include_optional,
            ));
        }
        RetryRequest::Resource { request } => {
            tauri::async_runtime::spawn(crate::resources::run_queued_resource(app, state, id, request));
        }
    }
}
#[tauri::command]
pub async fn retry_download_task(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    task_id: String,
    request_id: Option<String>,
) -> AppResult<String> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            // Queued behind the operation lock like any other queued task; a request
            // for "latest" reuses the version the first attempt resolved.
            let (id, request) = state.control.queue_retry(&task_id).map_err(expected)?;
            spawn_retry(app, state.inner().clone(), id.clone(), request);
            Ok(id)
        })
        .await
}

pub(crate) fn clear_unfinished_downloads_for_state(
    state: &LauncherState,
    admit: impl FnOnce() -> bool,
) -> Result<ClearUnfinishedResult, String> {
    let game_root = state
        .snapshot()
        .ok()
        .and_then(|snapshot| crate::processes::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
    let stores = crate::parts::startup_stores(&state.data_dir, game_root.as_deref());
    state.control.clear_history_if(&stores, false, admit)
}

/// Retries every failed task that can still run, in history order. The new
/// tasks wait for their turn exactly like single retries.
#[tauri::command]
pub async fn retry_failed_downloads(
    app: AppHandle,
    state: State<'_, Arc<LauncherState>>,
    request_id: Option<String>,
) -> AppResult<RetryFailedResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let plan = state.control.queue_failed_retries().map_err(expected)?;
            let ids = plan.queued.iter().map(|(id, _)| id.clone()).collect();
            for (id, request) in plan.queued {
                spawn_retry(app.clone(), state.inner().clone(), id, request);
            }
            Ok(RetryFailedResult { ids, skipped: plan.skipped })
        })
        .await
}

/// Clears every finished history row (completed, failed and cancelled) and
/// the part files only they kept. Paused and interrupted rows stay. Refused
/// while a download is running or queued.
#[tauri::command]
pub async fn clear_download_history(
    state: State<'_, Arc<LauncherState>>,
    request_id: Option<String>,
) -> AppResult<ClearUnfinishedResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let shared = state.inner().clone();
            tokio::task::spawn_blocking(move || {
                let game_root = shared
                    .snapshot()
                    .ok()
                    .and_then(|snapshot| crate::processes::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
                let stores = crate::parts::startup_stores(&shared.data_dir, game_root.as_deref());
                shared.control.clear_history(&stores, true)
            })
            .await
            .map_err(|error| expected(error.to_string()))?
            .map_err(expected)
        })
        .await
}

/// Clears failed and cancelled history rows and the part files they kept.
/// Refused while a download is running or queued.
#[tauri::command]
pub async fn clear_unfinished_downloads(
    state: State<'_, Arc<LauncherState>>,
    request_id: Option<String>,
) -> AppResult<ClearUnfinishedResult> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            let shared = state.inner().clone();
            tokio::task::spawn_blocking(move || {
                let game_root = shared
                    .snapshot()
                    .ok()
                    .and_then(|snapshot| crate::processes::configured_game_root(Path::new(&snapshot.config.game_directory)).ok());
                let stores = crate::parts::startup_stores(&shared.data_dir, game_root.as_deref());
                shared.control.clear_unfinished(&stores)
            })
            .await
            .map_err(|error| expected(error.to_string()))?
            .map_err(expected)
        })
        .await
}

#[cfg(test)]
mod tests;
