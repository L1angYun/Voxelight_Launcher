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
mod tests {
    use super::*;
    use crate::parts::{Algo, PartKey, PartStore};
    use futures_util::FutureExt;
    use std::sync::{atomic::AtomicBool, mpsc};

    #[test]
    fn paused_transfer_does_not_spend_its_stall_budget() {
        let control = DownloadControl::default();
        let task = control.begin("resource", "fixture", "Fixture").unwrap();
        control.set_stall_limit(Duration::from_millis(100));
        tauri::async_runtime::block_on(async {
            let (sent, received) = tokio::sync::oneshot::channel();
            let pause = async {
                control.set_paused(&task, true);
                tokio::time::sleep(Duration::from_millis(200)).await;
                control.set_paused(&task, false);
                let _ = sent.send(());
            };
            let (result, _) = futures_util::future::join(
                crate::parts::within_stall(&&control, received), pause,
            ).await;
            result.unwrap().unwrap();
            let stalled = crate::parts::within_stall(&&control, std::future::pending::<()>()).await;
            assert_eq!(stalled.unwrap_err(), crate::parts::STALLED);
        });
        control.finish(&task, None);
    }

    #[test]
    fn m04_cancellation_cannot_disappear_between_queued_and_running() {
        let control = Arc::new(DownloadControl::default());
        let (running, observed) = mpsc::channel();
        let (released, resume_publish) = mpsc::channel();
        let resume_publish = Mutex::new(resume_publish);
        let first_publication = AtomicBool::new(true);
        control.set_emitter(move |snapshot| {
            if snapshot
                .tasks
                .last()
                .is_some_and(|task| task.status == "running")
                && first_publication.swap(false, Ordering::Relaxed)
            {
                running.send(()).unwrap();
                resume_publish.lock().unwrap().recv().unwrap();
            }
        });
        let task = control.enqueue("install", "fixture", "Fixture").unwrap();
        let preparation = {
            let control = control.clone();
            let task = task.clone();
            std::thread::spawn(move || control.activate(&task))
        };
        observed.recv_timeout(Duration::from_secs(3)).unwrap();
        // Running became observable while activation's publication was still in flight.
        // Cancellation must target that exact task even in this gap.
        control.cancel(&task);
        released.send(()).unwrap();
        assert!(preparation.join().unwrap());
        assert_eq!(
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(control.checkpoint())
                .unwrap_err(),
            CANCELLED
        );
        control.finish(&task, Some(CANCELLED));
        assert_eq!(control.list()[0].status, "cancelled");
    }

    #[test]
    fn m04_late_old_journal_write_cannot_replace_a_terminal_snapshot() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/m04-probes")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&directory).unwrap();
        let control = Arc::new(DownloadControl::load(directory.clone(), 0, &Default::default()).unwrap());
        let task = control.begin("install", "fixture", "Fixture").unwrap();

        // Hold an in-flight progress mutation until a terminal writer attempts to
        // proceed. The terminal mutation cannot overtake the progress journal write.
        let (entered, observe_edit) = mpsc::channel();
        let (release, allow_edit) = mpsc::channel();
        let early = {
            let control = control.clone();
            std::thread::spawn(move || {
                control.mutate(true, |state| {
                    let job = &mut state.jobs[0];
                    job.completed = 1;
                    entered.send(()).unwrap();
                    allow_edit.recv_timeout(Duration::from_secs(3)).unwrap();
                    Some(())
                })
            })
        };
        observe_edit.recv_timeout(Duration::from_secs(3)).unwrap();
        let (attempt, attempted) = mpsc::channel();
        let terminal = {
            let (control, task) = (control.clone(), task.clone());
            std::thread::spawn(move || {
                attempt.send(()).unwrap();
                control.finish(&task, None);
            })
        };
        attempted.recv_timeout(Duration::from_secs(3)).unwrap();
        release.send(()).unwrap();
        assert!(early.join().unwrap().is_some());
        terminal.join().unwrap();

        let bytes = fs::read(directory.join("download-jobs.json")).unwrap();
        let mut disk = serde_json::from_slice::<Vec<DownloadJob>>(&bytes).unwrap();
        let disk = disk.pop().unwrap();
        assert_eq!(disk.id, task);
        assert_eq!(disk.completed, 1);
        assert_eq!(disk.status, "completed");
        assert_eq!(control.list()[0].status, "completed");
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn m01_every_terminal_result_publishes_a_new_revision_without_later_progress() {
        let control = DownloadControl::default();
        let (sender, events) = mpsc::channel();
        control.set_emitter(move |snapshot| sender.send(snapshot).unwrap());
        let first = control.enqueue("install", "one", "fixture").unwrap();
        let first_priority = events.recv().unwrap();
        assert_eq!(first_priority.tasks[0].status, "queued");
        assert!(control.activate(&first));
        let running = events.recv().unwrap();
        assert_eq!(running.tasks[0].status, "running");
        assert!(running.revision > first_priority.revision);
        control.finish(&first, None);
        let complete = events.recv().unwrap();
        assert_eq!(complete.tasks[0].status, "completed");
        assert!(complete.revision > running.revision);
        assert_eq!(control.snapshot().revision, complete.revision);

        let another = control.begin("resource", "two", "fixture").unwrap();
        let active = events.recv().unwrap();
        control.finish(&another, Some("fixture failure"));
        let fail = events.recv().unwrap();
        assert_eq!(fail.tasks[1].status, "failed");
        assert!(fail.revision > active.revision);

        let last = control.enqueue("launch", "three", "fixture").unwrap();
        let queued = events.recv().unwrap();
        control.cancel(&last);
        let cancelled = events.recv().unwrap();
        assert_eq!(cancelled.tasks[2].status, "cancelled");
        assert!(cancelled.revision > queued.revision);
        control.finish(&last, None);
        assert!(
            events.try_recv().is_err(),
            "a stale finish cannot replace a terminal state"
        );
    }

    #[test]
    fn finishing_an_old_task_preserves_the_active_tasks_pause_and_cancellation() {
        let control = DownloadControl::default();
        let old = control.begin("install", "old", "Old").unwrap();
        control.finish(&old, None);
        let active = control.begin("launch", "fixture", "Active").unwrap();
        control.set_paused(&active, true);
        control.finish(&old, None);
        control.set_paused(&old, false);
        control.cancel(&old);
        assert_eq!(
            *control.active_signal().unwrap().borrow(),
            RunSignal::Paused
        );
        control.cancel(&active);
        control.finish(&old, None);
        assert_eq!(
            *control.active_signal().unwrap().borrow(),
            RunSignal::Cancelled
        );
        control.finish(&active, Some(CANCELLED));
        assert!(control.active_signal().is_none());
        assert_eq!(control.list()[1].status, "cancelled");
    }

    #[test]
    fn paused_operation_cancels_promptly_and_next_job_can_run() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            let task = control.begin("install", "test", "Test").unwrap();
            control.set_paused(&task, true);
            let waiter = control.checkpoint();
            tokio::pin!(waiter);
            assert!(tokio::time::timeout(Duration::from_millis(20), &mut waiter)
                .await
                .is_err());
            control.cancel(&task);
            assert_eq!(waiter.await.unwrap_err(), CANCELLED);
            control.finish(&task, Some(CANCELLED));
            let next = control.begin("install", "next", "Next").unwrap();
            assert!(control.checkpoint().await.is_ok());
            control.finish(&next, None);
        });
    }

    #[test]
    fn cancelling_during_final_verification_prevents_java_spawn() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            let task = control.begin("launch", "test", "Test").unwrap();
            let result = control.start_game_checked(&task, |claim| {
                // The last classpath entry makes us fall back to stock.
                control.cancel(&task);
                claim()?;
                Ok("spawned")
            }).await;
            assert_eq!(result.unwrap_err(), CANCELLED);
        });
    }

    #[test]
    fn a_pause_during_verification_rechecks_before_claiming_spawn() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            let task = control.begin("launch", "test", "Test").unwrap();
            let mut checks = 0;
            let start = control.start_game_checked(&task, |claim| {
                checks += 1;
                if checks == 1 {
                    control.set_paused(&task, true);
                }
                claim()?;
                Ok(checks)
            });
            tokio::pin!(start);
            assert!(futures_util::FutureExt::now_or_never(&mut start).is_none());
            control.set_paused(&task, false);
            assert_eq!(start.await.unwrap(), 2);
            control.cancel(&task);
            assert!(control.checkpoint().await.is_ok());
        });
    }

    #[test]
    fn a_helper_process_starts_only_while_its_task_runs_and_in_one_order_with_cancel() {
        use std::sync::atomic::AtomicUsize;
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = Arc::new(DownloadControl::default());
            let starts = AtomicUsize::new(0);
            let start = || {
                starts.fetch_add(1, Ordering::SeqCst);
                Ok(())
            };
            // A cancel that returned before the start wins.
            let task = control.begin("install", "test", "Test").unwrap();
            control.cancel(&task);
            assert_eq!(control.spawn_unless_cancelled(start).await.unwrap_err(), CANCELLED);
            assert_eq!(starts.load(Ordering::SeqCst), 0);
            control.finish(&task, Some(CANCELLED));

            // A paused task starts once it is resumed.
            let task = control.begin("install", "next", "Next").unwrap();
            control.set_paused(&task, true);
            let waiter = control.spawn_unless_cancelled(start);
            tokio::pin!(waiter);
            assert!(tokio::time::timeout(Duration::from_millis(20), &mut waiter).await.is_err());
            control.set_paused(&task, false);
            assert!(waiter.await.unwrap().is_ok());
            assert_eq!(starts.load(Ordering::SeqCst), 1);

            // A cancel that comes during the start waits for it, so the task's
            // cancellable wait sees the process and ends it.
            let (inside, entered) = std::sync::mpsc::channel();
            let canceller = {
                let (control, task) = (control.clone(), task.clone());
                std::thread::spawn(move || {
                    entered.recv().unwrap();
                    control.cancel(&task);
                    std::time::Instant::now()
                })
            };
            let finished = control.spawn_unless_cancelled(|| {
                inside.send(()).unwrap();
                std::thread::sleep(Duration::from_millis(100));
                Ok(std::time::Instant::now())
            }).await.unwrap().unwrap();
            assert!(canceller.join().unwrap() >= finished);
            assert_eq!(control.checkpoint().await.unwrap_err(), CANCELLED);
            control.finish(&task, Some(CANCELLED));
        });
    }

    #[test]
    fn progress_is_stamped_at_source_and_stale_pause_or_cancel_does_not_touch_the_next_job() {
        let control = DownloadControl::default();
        let first = control.begin("install", "same", "Fixture").unwrap();
        let progress = control
            .record_progress(ProgressEvent {
                task_id: String::new(),
                operation: String::new(),
                version_id: "same".into(),
                stage: "download".into(),
                completed: 1,
                total: 2,
                bytes_completed: 100,
                bytes_total: 200,
                message: "fixture".into(),
            })
            .unwrap();
        control.finish(&first, None);
        let next = control.begin("launch", "same", "Fixture").unwrap();
        control.cancel(&first);
        control.set_paused(&first, true);
        assert_eq!(progress.operation, "install");
        assert_eq!(progress.task_id, first);
        let next_row = control
            .list()
            .into_iter()
            .find(|job| job.id == next)
            .unwrap();
        assert_eq!(next_row.status, "running");
        assert_eq!(next_row.completed, 0);
        assert_eq!(*control.active_signal().unwrap().borrow(), RunSignal::Ready);
    }

    #[test]
    fn progress_bursts_publish_one_task_snapshot_but_every_progress_event() {
        let control = DownloadControl::default();
        let (sender, events) = mpsc::channel();
        control.set_emitter(move |snapshot| {
            let _ = sender.send(snapshot);
        });
        let task = control.begin("install", "fixture", "Fixture").unwrap();
        let _started = events.recv_timeout(Duration::from_secs(1)).unwrap();
        for completed in 1..=100u64 {
            let event = control
                .record_progress(ProgressEvent {
                    task_id: String::new(),
                    operation: String::new(),
                    version_id: "fixture".into(),
                    stage: "download".into(),
                    completed: completed as usize,
                    total: 100,
                    bytes_completed: completed,
                    bytes_total: 100,
                    message: format!("fixture {completed}"),
                })
                .expect("progress is stamped");
            assert_eq!(event.task_id, task);
            assert_eq!(event.operation, "install");
            assert_eq!(event.completed, completed as usize);
        }
        let mut snapshots = Vec::new();
        while let Ok(snapshot) = events.try_recv() {
            snapshots.push(snapshot);
        }
        assert!(
            snapshots.len() <= 1,
            "a burst of progress folds into one task snapshot, got {}",
            snapshots.len()
        );
        assert_eq!(control.snapshot().tasks[0].completed, 100);

        let done = control
            .record_progress(ProgressEvent {
                task_id: String::new(),
                operation: String::new(),
                version_id: "fixture".into(),
                stage: "complete".into(),
                completed: 100,
                total: 100,
                bytes_completed: 100,
                bytes_total: 100,
                message: "fixture done".into(),
            })
            .unwrap();
        assert_eq!(done.stage, "complete");
        let stage_change = events
            .recv_timeout(Duration::from_secs(1))
            .expect("a stage change publishes immediately");
        assert_eq!(stage_change.tasks[0].stage, "complete");
        assert_eq!(stage_change.tasks[0].completed, 100);
        control.finish(&task, None);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(1)).unwrap().tasks[0].status,
            "completed"
        );
    }

    #[test]
    fn reserve_launch_task_runs_its_journal_write_off_the_ui_thread() {
        let source = include_str!("downloads.rs");
        let (_, rest) = source.split_once("pub async fn reserve_launch_task(").expect(
            "reserve_launch_task must be async so Tauri does not run it on the UI thread",
        );
        let body = &rest[..rest.find("#[tauri::command]").unwrap_or(rest.len())];
        assert!(
            body.contains("spawn_blocking"),
            "the launch reservation journal write must run on the blocking pool"
        );
    }

    #[test]
    fn concurrent_bandwidth_slices_share_the_limit_and_observe_a_raise() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            control.set_limit(1);
            let start = Instant::now();
            let foreground = async { control.throttle(512).await.unwrap(); start.elapsed() };
            let preview = async { control.throttle_preview(512).await.unwrap(); start.elapsed() };
            let (a, b) = futures_util::future::join(foreground, preview).await;
            assert!(a.min(b) >= Duration::from_millis(700), "both tasks get a slice before either finishes");
            assert!((0.91..=1.11).contains(&a.max(b).as_secs_f64()));
            let raised = control.throttle(1024);
            pin_mut!(raised);
            assert!(futures_util::poll!(&mut raised).is_pending());
            control.set_limit(1024);
            tokio::time::timeout(Duration::from_millis(150), raised).await.unwrap().unwrap();
        });
    }

    #[test]
    fn a_high_limit_is_reached_with_small_chunks() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            // Each chunk is worth 1.6 ms, far less than a Windows timer tick.
            let control = DownloadControl::default();
            control.set_limit(10 * 1024);
            let start = Instant::now();
            let connection = || async { for _ in 0..64 { control.throttle(16 * 1024).await.unwrap(); } };
            futures_util::future::join4(connection(), connection(), connection(), connection()).await;
            let seconds = start.elapsed().as_secs_f64();
            assert!((0.3..0.8).contains(&seconds), "4 MiB at 10 MiB/s took {seconds} s");
        });
    }

    #[test]
    fn cancelling_a_large_reservation_does_not_delay_preview_or_the_next_download() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            control.set_limit(1);
            let id = control.begin("install", "fixture", "Fixture").unwrap();
            let large = control.throttle(1024 * 1024);
            pin_mut!(large);
            assert!(futures_util::poll!(&mut large).is_pending());
            let preview = control.throttle_preview(1024);
            pin_mut!(preview);
            assert!(futures_util::poll!(&mut preview).is_pending());
            control.cancel(&id);
            assert_eq!(large.await.unwrap_err(), CANCELLED);
            control.finish(&id, Some(CANCELLED));
            control.set_limit(1024);
            tokio::time::timeout(Duration::from_millis(500), async {
                preview.await.unwrap();
                control.throttle(1024).await.unwrap();
            }).await.unwrap();
        });
    }

    #[test]
    fn passive_preview_preserves_foreground_cancellation_and_reserves_the_same_quota() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            control.set_limit(1000);
            let pending = control.begin("install", "fixture", "Fixture only").unwrap();
            control.cancel(&pending);
            let before = *control.next_slot.lock().await;
            control.throttle_preview(1024).await.unwrap();
            let preview_slot = *control.next_slot.lock().await;
            assert!(preview_slot >= before + Duration::from_millis(1));
            assert!(control.checkpoint().await.is_err());
            assert_eq!(control.list().len(), 1);
            control.finish(&pending, Some(CANCELLED));
            let next = control.begin("install", "another", "Fixture only").unwrap();
            control.throttle(1024).await.unwrap();
            assert!(*control.next_slot.lock().await >= preview_slot + Duration::from_millis(1));
            control.finish(&next, None);
        });
    }

    struct Journal(PathBuf);

    impl Journal {
        fn new(rows: serde_json::Value) -> Self {
            let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/u0256-probes").join(uuid::Uuid::new_v4().to_string());
            fs::create_dir_all(&directory).unwrap();
            if !rows.is_null() {
                fs::write(directory.join("download-jobs.json"), serde_json::to_vec(&rows).unwrap()).unwrap();
            }
            Self(directory)
        }
        fn load(&self) -> DownloadControl {
            DownloadControl::load(self.0.clone(), 0, &Default::default()).unwrap()
        }
        fn corrupt_copies(&self) -> usize {
            fs::read_dir(&self.0).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("download-jobs-corrupt-")).count()
        }
    }

    impl Drop for Journal {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn row(id: &str, kind: &str, target: &str, status: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "kind": kind, "target": target, "label": "Fixture", "status": status, "stage": status,
            "completed": 0, "total": 0, "bytesCompleted": 0, "bytesTotal": 0, "message": "", "error": null,
            "createdAt": "2026-11-20T00:00:00Z", "updatedAt": "2026-11-20T00:00:00Z"
        })
    }

    fn job(control: &DownloadControl, id: &str) -> DownloadJob {
        control.list().into_iter().find(|job| job.id == id).unwrap()
    }

    fn code(error: String) -> String {
        crate::errors::expected(error).code
    }

    #[test]
    fn u0256_an_old_journal_loads_and_only_legacy_installs_are_retryable() {
        let journal = Journal::new(serde_json::json!([
            row("old-install", "install", "1.20.1", "failed"),
            row("old-resource", "resource", "AANobbMI", "failed"),
            row("old-loader", "loader", "1.20.1", "failed"),
            row("old-running", "install", "1.21", "running"),
        ]));
        let control = journal.load();
        assert_eq!(journal.corrupt_copies(), 0, "the history is kept");
        assert!(job(&control, "old-install").retryable, "an old install row retries by its target");
        assert!(!job(&control, "old-resource").retryable, "no payload, no runner");
        assert!(!job(&control, "old-loader").retryable, "an old loader row never recorded its loader");
        let interrupted = job(&control, "old-running");
        assert_eq!(interrupted.status, "interrupted");
        assert!(interrupted.retryable);
    }

    #[test]
    fn empty_character_preview_history_is_migrated_once_without_touching_other_rows() {
        let mut with_file = row("preview-file", PREVIEW_TASK_KIND, "alex", "completed");
        with_file["completed"] = serde_json::json!(1);
        with_file["total"] = serde_json::json!(1);
        with_file["bytesCompleted"] = serde_json::json!(64);
        with_file["bytesTotal"] = serde_json::json!(64);
        let mut planned = row("preview-planned", PREVIEW_TASK_KIND, "steve", "failed");
        planned["total"] = serde_json::json!(2);
        let journal = Journal::new(serde_json::json!([
            row("preview-empty", PREVIEW_TASK_KIND, "steve", "completed"),
            row("preview-interrupted", PREVIEW_TASK_KIND, "alex", "running"),
            with_file,
            planned,
            row("install", "install", "1.20.1", "completed"),
        ]));

        let control = journal.load();
        let ids = |control: &DownloadControl| control.list().into_iter().map(|job| job.id).collect::<Vec<_>>();
        assert_eq!(ids(&control), ["preview-file", "preview-planned", "install"]);
        assert_eq!((job(&control, "preview-file").completed, job(&control, "preview-file").total), (1, 1));
        assert_eq!(job(&control, "preview-planned").total, 2);
        assert_eq!(job(&control, "install").status, "completed");

        // The migration is persisted, so the next start and the frontend never
        // see the empty preview rows again.
        let saved: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
        assert_eq!(saved.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["preview-file", "preview-planned", "install"]);
        let reloaded = journal.load();
        assert_eq!(ids(&reloaded), ["preview-file", "preview-planned", "install"]);

        // A new character preview is passive: it may run, but it never becomes
        // a journal row or a history entry, even before the next start.
        let preview = control.enqueue(PREVIEW_TASK_KIND, "steve", "角色预览").unwrap();
        assert_eq!(ids(&control), ["preview-file", "preview-planned", "install"]);
        let saved: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
        assert!(!saved.iter().any(|job| job.id == preview));
        let reloaded = journal.load();
        assert_eq!(ids(&reloaded), ["preview-file", "preview-planned", "install"]);
    }

    #[test]
    fn u0256_an_unknown_payload_loads_as_not_retryable_without_losing_history() {
        let mut future = row("future", "loader", "1.20.1", "failed");
        future["retry"] = serde_json::json!({"v": 99, "request": {"kind": "teleport"}});
        let mut odd = row("odd", "install", "1.20.1", "failed");
        odd["retry"] = serde_json::json!({"v": 1, "request": {"kind": "install", "versionId": "1.20.1", "extra": true}});
        // Readable fields under a newer version may mean something else there.
        let mut newer = row("newer", "install", "1.20.1", "failed");
        newer["retry"] = serde_json::json!({"v": 2, "request": {"kind": "install", "versionId": "1.20.1"}});
        // A resource payload from before resources could be retried may hold a
        // Create whose instance was made: it is not offered.
        let mut legacy = row("legacy", "resource", "fixture-project", "interrupted");
        legacy["retry"] = serde_json::json!({"v": 1, "request": {"kind": "resource", "request": {
            "source": "modrinth", "projectId": "fixture-project", "resourceType": "mod",
            "target": {"mode": "create", "gameVersion": "1.21.1", "loader": "fabric", "loaderVersion": null, "name": "Fixture"}
        }}});
        let journal = Journal::new(serde_json::json!([future, odd, newer, legacy, row("kept", "install", "1.19", "completed")]));
        let control = journal.load();
        assert_eq!(journal.corrupt_copies(), 0);
        assert_eq!(control.list().len(), 5);
        assert!(!job(&control, "future").retryable);
        assert!(!job(&control, "newer").retryable, "a newer payload version is not read as this one");
        assert!(!job(&control, "legacy").retryable, "a version-1 resource payload is not offered");
        assert_eq!(job(&control, "legacy").retry_request(), None);
        assert!(!job(&control, "odd").retryable, "a payload this build cannot read is never guessed at");
        assert!(!job(&control, "kept").retryable, "completed tasks are not retried");
        assert_eq!(code(control.queue_retry("future").unwrap_err()), "download.retryUnsupported");
    }

    #[test]
    fn u0256_payloads_survive_a_restart_and_an_interrupted_task_retries_with_them() {
        let journal = Journal::new(serde_json::Value::Null);
        let request = RetryRequest::Loader { loader: "fabric".into(), game_version: "1.20.1".into(), loader_version: "0.15.11".into() };
        let task = {
            let control = journal.load();
            control.enqueue_recorded("loader", "1.20.1", "安装 fabric", request.clone()).unwrap()
        };
        let control = journal.load();
        let row = job(&control, &task);
        assert_eq!(row.status, "interrupted");
        assert_eq!(row.retry_request(), Some(request.clone()));
        assert!(row.retryable);
        let on_disk = fs::read_to_string(journal.0.join("download-jobs.json")).unwrap();
        assert!(on_disk.contains("\"v\": 1") && on_disk.contains("\"loaderVersion\": \"0.15.11\""), "{on_disk}");
        let (retried, planned) = control.queue_retry(&task).unwrap();
        assert_eq!(planned, request);
        let new_row = job(&control, &retried);
        assert_eq!((new_row.kind.as_str(), new_row.status.as_str(), new_row.retried_from.as_deref()), ("loader", "queued", Some(task.as_str())));
        assert_eq!(new_row.retry_request(), Some(request));
        let old = job(&control, &task);
        assert_eq!((old.status.as_str(), old.retryable), ("interrupted", false), "the old row stays, and is not retried twice");
        assert_eq!(code(control.queue_retry(&task).unwrap_err()), "download.alreadyRetried");
        control.cancel(&retried);
    }

    #[test]
    fn u0256_retry_refuses_live_missing_and_unsupported_tasks() {
        let journal = Journal::new(serde_json::Value::Null);
        let control = journal.load();
        let running = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
        assert_eq!(code(control.queue_retry(&running).unwrap_err()), "download.active");
        assert!(!job(&control, &running).retryable);
        control.set_paused(&running, true);
        assert_eq!(code(control.queue_retry(&running).unwrap_err()), "download.active");
        control.finish(&running, None);
        assert_eq!(code(control.queue_retry(&running).unwrap_err()), "download.retryUnsupported", "a completed task is not retried");
        assert_eq!(code(control.queue_retry("missing").unwrap_err()), "download.notFound");
        // Kinds without a runner: no payload, or a resource payload before its runner exists.
        for kind in ["export", "backup", "restore", "clone", "world-import", "server-start", "launch", "modpack"] {
            let task = control.begin(kind, "fixture", "Fixture").unwrap();
            control.finish(&task, Some("failed"));
            assert!(!job(&control, &task).retryable, "{kind}");
            assert_eq!(code(control.queue_retry(&task).unwrap_err()), "download.retryUnsupported", "{kind}");
        }
        // A resource runs again through its own reservation, claimed only with the identical request.
        let request = ResourceRequest {
            source: ResourceSource::Modrinth,
            project_id: "AANobbMI".into(),
            resource_type: "mod".into(),
            target: ResourceTarget::Existing { version_id: "1.20.1".into(), instance_id: None, file_id: None, resource_version_id: Some("abc".into()) },
        };
        let resource = control.reserve_resource(request.clone()).unwrap();
        control.finish(&resource, Some("failed"));
        assert!(job(&control, &resource).retryable);
        let (retried, planned) = control.queue_retry(&resource).unwrap();
        assert_eq!(planned, RetryRequest::Resource { request: request.clone() });
        let row = job(&control, &retried);
        assert_eq!((row.kind.as_str(), row.label.as_str()), ("resource", "安装 Modrinth 资源及必需前置"));
        let other = ResourceRequest { project_id: "BBNobbMI".into(), ..request.clone() };
        assert!(control.claim_resource(&retried, other).is_err());
        control.claim_resource(&retried, request.clone()).unwrap();
        assert!(control.claim_resource(&retried, request.clone()).is_err(), "a claim is single-use");
        control.cancel(&retried);
        // A payload edited on disk into one the install would refuse is never offered.
        let edited = control.reserve_resource(ResourceRequest { project_id: "../escape".into(), ..request }).unwrap();
        control.finish(&edited, Some("failed"));
        assert!(!job(&control, &edited).retryable);
        assert_eq!(code(control.queue_retry(&edited).unwrap_err()), "download.retryUnsupported");
    }

    #[test]
    fn u0256_a_resolved_version_replaces_latest_and_a_kept_failure_clears_the_payload() {
        let journal = Journal::new(serde_json::Value::Null);
        let control = journal.load();
        let latest = RetryRequest::Loader { loader: "fabric".into(), game_version: "1.20.1".into(), loader_version: "latest".into() };
        let task = control.begin_recorded("loader", "1.20.1", "安装 fabric", None, latest).unwrap();
        let resolved = RetryRequest::Loader { loader: "fabric".into(), game_version: "1.20.1".into(), loader_version: "0.15.11".into() };
        control.set_retry(&task, Some(resolved.clone()));
        control.finish(&task, Some("network"));
        let (_, planned) = control.queue_retry(&task).unwrap();
        assert_eq!(planned, resolved, "the retry repeats exactly what the first attempt chose");
        let pack = control.begin_recorded("modpack", "pack", "安装 Modrinth 整合包", Some("My pack"), RetryRequest::ModrinthModpack {
            project_id: "pack".into(), modpack_version_id: "v1".into(), name: Some("My pack".into()), include_optional: false,
        }).unwrap();
        control.set_retry(&pack, None);
        control.finish(&pack, Some("kept"));
        assert!(!job(&control, &pack).retryable);
    }

    #[test]
    fn a_published_pack_is_linked_when_the_startup_scan_registers_it() {
        check_published_pack(None, "Pack");
    }

    #[test]
    fn a_published_pack_reclaims_the_isolated_directory_of_a_missing_shared_record() {
        check_published_pack(Some(Instance {
            folder_missing_since: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        }), "Pack");
    }

    #[test]
    fn a_new_pack_revives_a_reused_hidden_record() {
        check_published_pack(Some(Instance { hidden: true, ..Default::default() }), "Pack");
    }

    #[test]
    fn a_published_pack_does_not_complete_against_a_visible_shared_record() {
        check_published_pack(Some(Instance::default()), "Pack");
    }

    #[cfg(windows)]
    #[test]
    fn a_published_pack_recovers_after_a_case_only_rename() {
        check_published_pack(Some(Instance {
            folder_missing_since: Some(chrono::Utc::now().to_rfc3339()),
            ..Default::default()
        }), "pack");
    }

    fn check_published_pack(previous: Option<Instance>, recorded_version: &str) {
        let journal = Journal::new(serde_json::Value::Null);
        let game = journal.0.join("game");
        let mut data = crate::models::Persisted::default();
        data.config.game_directory = game.display().to_string();
        let pack = Instance { version_id: recorded_version.into(), game_folder: data.config.game_directory.clone(), ..Default::default() };
        let revived = previous.is_some();
        let has_child = previous.as_ref().is_some_and(|record| record.hidden);
        if let Some(record) = previous {
            data.instances.push(Instance {
                id: "old".into(), kind: "version".into(), version_id: pack.version_id.clone(),
                game_folder: pack.game_folder.clone(), game_directory: pack.game_folder.clone(),
                isolated: false, ..record
            });
            if has_child {
                data.instances.push(Instance {
                    id: "child".into(), kind: "managed".into(), version_id: "Fabric".into(),
                    game_folder: pack.game_folder.clone(), derived_from: Some(pack.version_id.clone()),
                    ..Default::default()
                });
            }
        }
        let control = journal.load();
        let task = control.begin_recorded("modpack", "pack", "Pack", None, RetryRequest::ModrinthModpack {
            project_id: "pack".into(), modpack_version_id: "v1".into(), name: None, include_optional: false,
        }).unwrap();
        control.prepare_pack_install(&pack, format!("{:x}", Sha256::digest(b"{}"))).unwrap();
        let folder = game.join("versions/Pack");
        fs::create_dir_all(folder.join("mods")).unwrap();
        if recorded_version != "Pack" && !game.join("versions").join(recorded_version).try_exists().unwrap() {
            return; // Distinct names in a case-sensitive directory.
        }
        fs::write(folder.join(".launcher-pack.json"), b"{}").unwrap();
        fs::write(folder.join("Pack.json"), br#"{"id":"Pack","mainClass":"net.minecraft.client.main.Main"}"#).unwrap();
        drop(control); // Interrupted before instance registration.

        let restored = DownloadControl::load(journal.0.clone(), 0, &data).unwrap();
        let pending = job(&restored, &task);
        assert_eq!(pending.status, "interrupted");
        assert!(!pending.retryable && pending.result_instance_id.is_none());
        let mut state = LauncherState::test_fixture(journal.0.clone(), data, crate::storage::test_client());
        state.control = restored;
        crate::instances::sync_version_instances(&state).unwrap();
        let mut saved = state.snapshot().unwrap();
        let scanned = saved.instances.remove(0);
        if has_child {
            assert!(!scanned.hidden, "a child of the old loader hid the new pack");
            assert_eq!(saved.instances[0].derived_from, None);
        }
        assert_eq!(scanned.version_id, "Pack");
        if revived {
            assert_eq!(scanned.id, "old");
        }
        let play = minecraft::game_directory(&saved.config, "Pack", Some(&scanned)).unwrap();
        assert_eq!(play.canonicalize().unwrap(), folder.canonicalize().unwrap());
        assert!(scanned.isolated && scanned.folder_missing_since.is_none());
        let result = job(&state.control, &task);
        assert_eq!(result.status, "completed");
        assert_eq!(result.result_instance_id, Some(scanned.id));
        assert_eq!(result.result_game_folder, Some(scanned.game_folder));
        assert!(!result.retryable);
        assert_eq!(job(&journal.load(), &task).status, "completed");
        state.update(|data| {
            data.instances[0].hidden = true;
            Ok(())
        }).unwrap();
        crate::instances::sync_version_instances(&state).unwrap();
        assert!(state.snapshot().unwrap().instances[0].hidden);
    }

    #[test]
    fn queued_pack_result_survives_reopening_history() {
        let journal = Journal::new(serde_json::Value::Null);
        let control = journal.load();
        let request = RetryRequest::ModrinthModpack {
            project_id: "pack".into(), modpack_version_id: "v1".into(), name: None, include_optional: false,
        };
        let id = control.enqueue_recorded("modpack", "pack", "Pack", request).unwrap();
        let operation = tokio::sync::Mutex::new(());
        let pack = Instance { id: "new".into(), game_folder: "A".into(), ..Default::default() };
        tokio::runtime::Runtime::new().unwrap().block_on(control.run_queued(&operation, &id, || async {
            control.record_instance(&id, &pack);
            assert!(job(&control, &id).result_instance_id.is_none());
            Ok(())
        })).unwrap().unwrap();
        let row = job(&journal.load(), &id);
        assert_eq!(row.result_instance_id.as_deref(), Some("new"));
        assert_eq!(row.result_game_folder.as_deref(), Some("A"));
    }

    #[test]
    fn u0256_a_queued_retry_waits_for_the_operation_lock_and_honours_cancel() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let journal = Journal::new(serde_json::Value::Null);
            let control = journal.load();
            let operation = tokio::sync::Mutex::new(());
            let request = RetryRequest::Install { version_id: "1.20.1".into() };
            let first = control.enqueue_recorded("install", "1.20.1", "Minecraft 1.20.1", request).unwrap();
            control.cancel(&first);
            let (retried, _) = control.queue_retry(&first).unwrap();

            // Behind the lock: the runner does not start until the lock is free.
            let held = operation.lock().await;
            let ran = std::sync::atomic::AtomicBool::new(false);
            let inside = std::sync::Mutex::new(None);
            let run = control.run_queued(&operation, &retried, || async {
                ran.store(true, std::sync::atomic::Ordering::SeqCst);
                // While it runs, the lock is held and the task shows as running.
                *inside.lock().unwrap() = Some((operation.try_lock().is_err(), job(&control, &retried).status));
                Err::<(), String>("synthetic failure".into())
            });
            tokio::pin!(run);
            assert!(tokio::time::timeout(Duration::from_millis(100), &mut run).await.is_err());
            assert!(!ran.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(job(&control, &retried).status, "queued");
            drop(held);
            assert_eq!(run.await, Some(Err("synthetic failure".into())));
            assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(inside.lock().unwrap().take(), Some((true, "running".to_owned())));
            assert!(operation.try_lock().is_ok(), "the lock is released afterwards");
            let row = job(&control, &retried);
            assert_eq!((row.status.as_str(), row.retryable), ("failed", true));

            // Cancelled while waiting: the runner never starts.
            let (again, _) = control.queue_retry(&retried).unwrap();
            let held = operation.lock().await;
            let never = control.run_queued(&operation, &again, || async {
                if true {
                    panic!("a cancelled task never runs");
                }
                Ok::<(), String>(())
            });
            tokio::pin!(never);
            assert!(tokio::time::timeout(Duration::from_millis(50), &mut never).await.is_err());
            control.cancel(&again);
            assert_eq!(never.await, None);
            drop(held);
            assert_eq!(job(&control, &again).status, "cancelled");
        });
    }

    #[test]
    fn u0256_two_retries_of_one_task_queue_only_one() {
        let journal = Journal::new(serde_json::Value::Null);
        let control = Arc::new(journal.load());
        let task = control.enqueue_recorded("install", "1.20.1", "Minecraft 1.20.1", RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
        control.cancel(&task);
        let start = Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8).map(|_| {
            let control = control.clone();
            let task = task.clone();
            let start = start.clone();
            std::thread::spawn(move || {
                start.wait();
                control.queue_retry(&task).is_ok()
            })
        }).collect();
        let queued = threads.into_iter().map(|thread| thread.join().unwrap()).filter(|ok| *ok).count();
        assert_eq!(queued, 1);
        assert_eq!(control.list().iter().filter(|job| job.retried_from.as_deref() == Some(task.as_str())).count(), 1);
    }

    fn retry_row(id: &str, kind: &str, target: &str, status: &str, retry: serde_json::Value) -> serde_json::Value {
        let mut row = row(id, kind, target, status);
        row["retry"] = retry;
        row
    }

    fn payload(kind: &str) -> serde_json::Value {
        match kind {
            "install" => serde_json::json!({"v": 1, "request": {"kind": "install", "versionId": "1.20.1"}}),
            "loader" => serde_json::json!({"v": 1, "request": {"kind": "loader", "loader": "fabric", "gameVersion": "1.20.1", "loaderVersion": "0.15.11"}}),
            _ => unreachable!(),
        }
    }

    #[test]
    fn recorded_retry_keeps_legacy_payloads_and_the_folder_stays_in_the_journal() {
        let journal = Journal::new(serde_json::json!([
            retry_row("old", "install", "1.20.1", "failed", payload("install"))
        ]));
        let control = journal.load();
        let game = journal.0.join("Game");
        control.set_retry_folder(&game.to_string_lossy());
        let (id, _) = control.queue_retry("old").unwrap();
        control.finish(&id, Some("failed"));
        assert_eq!(job(&control, &id).retry, Some(payload("install")));
        let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
        let saved = disk.iter().find(|item| item.id == id).unwrap().retry_folder().unwrap();
        assert_eq!(Path::new(saved), game);
        control.set_retry_folder(&journal.0.join("game").to_string_lossy());
        assert_eq!(control.queue_retry(&id).is_ok(), cfg!(windows));
    }

    #[test]
    fn retry_all_queues_only_failed_retryable_not_yet_retried_tasks_in_history_order() {
        let mut retried = row("retry-queued", "install", "1.20.1", "queued");
        retried["retriedFrom"] = serde_json::json!("failed-already");
        let journal = Journal::new(serde_json::json!([
            row("completed", "install", "1.20.1", "completed"),
            retry_row("failed-install", "install", "1.20.1", "failed", payload("install")),
            retry_row("cancelled", "loader", "1.20.1", "cancelled", payload("loader")),
            retry_row("failed-loader", "loader", "1.20.1", "failed", payload("loader")),
            retry_row("interrupted", "install", "1.20.1", "interrupted", payload("install")),
            row("failed-export", "export", "fixture", "failed"),
            retry_row("failed-already", "install", "1.20.1", "failed", payload("install")),
            retried,
            retry_row("failed-after", "install", "1.20.1", "failed", payload("install")),
        ]));
        let control = journal.load();
        let plan = control.queue_failed_retries().unwrap();
        assert_eq!(plan.skipped, 2, "a non-retryable and an already retried failed task are counted");
        assert_eq!(plan.queued.len(), 3);
        let new_ids: Vec<String> = plan.queued.iter().map(|(id, _)| id.clone()).collect();
        assert_eq!(new_ids, control.list().iter().filter(|job| job.status == "queued").map(|job| job.id.clone()).collect::<Vec<_>>());
        let listed = control.list();
        let retried_from: Vec<&str> = listed
            .iter()
            .filter(|job| job.status == "queued" && job.retried_from.is_some())
            .filter_map(|job| job.retried_from.as_deref())
            .collect();
        assert_eq!(retried_from, ["failed-install", "failed-loader", "failed-after"], "history order");
        for (new_id, request) in &plan.queued {
            let row = job(&control, new_id);
            assert_eq!(row.status, "queued");
            assert_eq!(row.retry_request().as_ref(), Some(request));
        }
        assert_eq!(job(&control, "cancelled").status, "cancelled", "cancelled tasks are not retried");
        assert_eq!(job(&control, "completed").status, "completed", "completed tasks are not retried");
        assert_eq!(job(&control, "interrupted").status, "interrupted", "interrupted tasks are not retried");
        assert_eq!(job(&control, "failed-export").status, "failed");
        assert_eq!(job(&control, "failed-already").status, "failed");
        assert_eq!(job(&control, "retry-queued").retried_from.as_deref(), Some("failed-already"));

        // The saved journal holds the same queued retries, in the same order.
        let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
        let disk_retried: Vec<&str> = disk
            .iter()
            .filter(|job| job.status == "queued")
            .filter_map(|job| job.retried_from.as_deref())
            .collect();
        assert_eq!(disk_retried, ["failed-install", "failed-loader", "failed-after"]);
        assert_eq!(disk.len(), control.list().len());
    }

    fn kept_part(store: &PartStore, seed: u64, bytes: usize) -> PartKey {
        owned_part(store, seed, bytes, &[])
    }

    /// A part of `bytes` that the tasks in `owners` used, as their transfers
    /// record it; with no owners it has no record (a part from an older build).
    fn owned_part(store: &PartStore, seed: u64, bytes: usize, owners: &[&str]) -> PartKey {
        let key = PartKey::new(Algo::Sha1, &format!("{seed:040x}"), bytes as u64).unwrap();
        let mut part = store.open(&key, bytes as u64).unwrap().unwrap();
        for owner in owners {
            part.note_owner(owner);
        }
        part.append(&vec![0x5a; bytes]).unwrap();
        drop(part);
        key
    }

    fn gone(store: &PartStore, key: &PartKey) -> bool {
        ["part", "json", "owners"].iter().all(|extension| !key.file(store.root(), extension).exists())
    }

    #[test]
    fn clearing_a_retry_never_revives_an_interrupted_modpack_even_after_restart() {
        let request = RetryRequest::ModrinthModpack {
            project_id: "pack".into(), modpack_version_id: "release".into(), name: None, include_optional: false,
        };
        for legacy in [false, true] {
            let parent = retry_row("original", "modpack", "pack", "interrupted", request.stored());
            let mut rows = vec![parent];
            if legacy {
                let mut child = row("retried", "modpack", "pack", "completed");
                child["retriedFrom"] = serde_json::json!("original");
                rows.push(child);
            }
            let journal = Journal::new(serde_json::json!(rows));
            let control = journal.load();
            if !legacy {
                let (child, _) = control.queue_retry("original").unwrap();
                control.finish(&child, None);
            }
            assert!(!job(&control, "original").retryable);
            assert_eq!(control.clear_history(&[], true).unwrap().tasks, 1);
            for control in [control, journal.load()] {
                assert!(!job(&control, "original").retryable);
                assert_eq!(control.queue_retry("original").unwrap_err(), ALREADY_RETRIED);
                assert!(serde_json::to_value(control.snapshot()).unwrap()["tasks"][0].get("superseded").is_none());
            }
        }
    }

    #[test]
    fn clearing_the_history_also_removes_completed_rows_but_keeps_resumable_ones() {
        let journal = Journal::new(serde_json::json!([
            row("completed", "install", "1.20.1", "completed"),
            row("failed-1", "install", "1.20.1", "failed"),
            row("interrupted", "install", "1.20.1", "interrupted"),
            row("cancelled-1", "loader", "1.20.1", "cancelled"),
        ]));
        let control = journal.load();
        let paused = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
        control.set_paused(&paused, true);
        let store = PartStore::new(journal.0.join("parts"));
        let result = control.clear_history(std::slice::from_ref(&store), true).unwrap();
        assert_eq!(result.tasks, 3, "completed, failed and cancelled rows are cleared");
        let listed = control.list();
        let remaining: Vec<&str> = listed.iter().map(|job| job.id.as_str()).collect();
        assert_eq!(remaining, ["interrupted", paused.as_str()], "rows that can resume stay");
        let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
        assert_eq!(disk.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["interrupted", paused.as_str()]);
    }

    #[test]
    fn clear_removes_only_failed_and_cancelled_tasks_and_the_parts_only_they_used() {
        let journal = Journal::new(serde_json::json!([
            row("completed", "install", "1.20.1", "completed"),
            row("failed-1", "install", "1.20.1", "failed"),
            row("interrupted", "install", "1.20.1", "interrupted"),
            row("cancelled-1", "loader", "1.20.1", "cancelled"),
            row("failed-2", "install", "1.20.1", "failed"),
        ]));
        let control = journal.load();
        let paused = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
        control.set_paused(&paused, true);
        assert_eq!(job(&control, &paused).status, "paused");

        let store = PartStore::new(journal.0.join("parts"));
        let failed = owned_part(&store, 1, 24, &["failed-1"]);
        let cancelled = owned_part(&store, 2, 16, &["cancelled-1"]);
        let interrupted = owned_part(&store, 3, 20, &["interrupted"]);
        let shared = owned_part(&store, 6, 8, &["failed-2", "interrupted"]);
        let unrecorded = kept_part(&store, 7, 4);
        let paused_owned = owned_part(&store, 8, 10, &[paused.as_str()]);
        let paused_part = {
            let key = PartKey::new(Algo::Sha1, &format!("{:040x}", 4), 12).unwrap();
            let mut part = store.open(&key, 12).unwrap().unwrap();
            part.append(&[0x5a; 12]).unwrap();
            (key, part)
        };
        fs::write(store.root().join("notes.part"), b"keep").unwrap();

        let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
        assert_eq!(result.tasks, 3);
        assert_eq!(result.bytes, 40, "only the parts no kept task can resume are freed and counted");
        let listed = control.list();
        let remaining: Vec<&str> = listed.iter().map(|job| job.id.as_str()).collect();
        assert_eq!(remaining, ["completed", "interrupted", paused.as_str()], "kept rows keep their order");
        assert_eq!(job(&control, &paused).status, "paused");

        for key in [&failed, &cancelled] {
            assert!(gone(&store, key), "a part only a removed task used is removed with its records");
        }
        assert!(interrupted.file(store.root(), "part").is_file(), "an interrupted task resumes its part");
        assert!(shared.file(store.root(), "part").is_file(), "a part a resumable task also used stays");
        assert!(unrecorded.file(store.root(), "part").is_file(), "a part without a record may be needed");
        assert!(paused_owned.file(store.root(), "part").is_file(), "a paused task resumes its part");
        let (paused_key, paused_part) = paused_part;
        assert!(paused_key.file(store.root(), "part").is_file(), "a part a paused task holds stays");
        assert_eq!(paused_part.done(), 12);
        assert!(store.root().join("notes.part").is_file(), "foreign files are never touched");
        drop(paused_part);

        // The journal on disk matches the published history.
        let disk: Vec<DownloadJob> = serde_json::from_slice(&fs::read(journal.0.join("download-jobs.json")).unwrap()).unwrap();
        assert_eq!(disk.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["completed", "interrupted", paused.as_str()]);
        assert_eq!(disk.iter().map(|job| job.status.as_str()).collect::<Vec<_>>(), ["completed", "interrupted", "paused"]);

        // Clearing nothing leaves an unlocked part alone.
        let untouched = owned_part(&store, 5, 6, &["completed"]);
        let empty = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
        assert_eq!((empty.tasks, empty.bytes), (0, 0));
        assert!(untouched.file(store.root(), "part").is_file());
    }

    #[test]
    fn clear_keeps_an_interrupted_tasks_verified_part_for_retry() {
        let journal = Journal::new(serde_json::json!([
            retry_row("failed", "install", "1.20.1", "failed", payload("install")),
            retry_row("interrupted", "install", "1.20.1", "interrupted", payload("install")),
        ]));
        let control = journal.load();
        let store = PartStore::new(journal.0.join("parts"));
        let interrupted = owned_part(&store, 11, 32, &["interrupted"]);
        let failed = owned_part(&store, 12, 16, &["failed"]);

        let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
        assert_eq!((result.tasks, result.bytes), (1, 16));
        assert_eq!(job(&control, "interrupted").status, "interrupted");
        assert!(gone(&store, &failed), "the failed task's part is freed");
        let reopened = store.open(&interrupted, 32).unwrap().expect("the interrupted part is still free");
        assert_eq!(reopened.done(), 32, "retry resumes the verified bytes");
    }

    #[test]
    fn clear_frees_parts_when_no_kept_task_can_resume_them() {
        // An interrupted row whose retry already completed, and one with no
        // runner, can never resume: they must not keep anything.
        let mut retry_done = row("retry-done", "install", "1.20.1", "completed");
        retry_done["retriedFrom"] = serde_json::json!("retried");
        let journal = Journal::new(serde_json::json!([
            row("completed", "install", "1.20.1", "completed"),
            row("retried", "install", "1.20.1", "interrupted"),
            retry_done,
            row("backup", "world-backup", "Survival", "interrupted"),
            row("failed-1", "install", "1.20.1", "failed"),
            row("cancelled-1", "loader", "1.20.1", "cancelled"),
        ]));
        let control = journal.load();
        assert!(!job(&control, "retried").retryable && !job(&control, "backup").retryable);
        let store = PartStore::new(journal.0.join("parts"));
        let failed = owned_part(&store, 21, 24, &["failed-1"]);
        let cancelled = owned_part(&store, 22, 16, &["cancelled-1"]);
        let retried = owned_part(&store, 24, 10, &["retried", "retry-done"]);
        let unrecorded = kept_part(&store, 25, 6);
        let held = {
            let key = PartKey::new(Algo::Sha1, &format!("{:040x}", 23), 12).unwrap();
            let mut part = store.open(&key, 12).unwrap().unwrap();
            part.append(&[0x5a; 12]).unwrap();
            (key, part)
        };

        let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
        assert_eq!(result.tasks, 2);
        assert_eq!(result.bytes, 56, "only removed, unlocked part files are counted");
        assert_eq!(
            control.list().iter().map(|job| job.id.as_str()).collect::<Vec<_>>(),
            ["completed", "retried", "retry-done", "backup"]
        );
        for key in [&failed, &cancelled, &retried, &unrecorded] {
            assert!(gone(&store, key));
        }
        let (held_key, held_part) = held;
        assert!(held_key.file(store.root(), "part").is_file(), "a lock still protects its part");
        assert_eq!(held_part.done(), 12);
    }

    #[test]
    fn clear_keeps_parts_recorded_by_the_attempt_a_paused_retry_came_from() {
        // Interrupted "first" was retried as "second", which paused before it
        // reached the second file: that file's part names only "first".
        let mut second = row("second", "install", "1.20.1", "paused");
        second["retriedFrom"] = serde_json::json!("first");
        let journal = Journal::new(serde_json::json!([
            row("first", "install", "1.20.1", "interrupted"),
            second,
            row("failed-1", "install", "1.20.1", "failed"),
        ]));
        let control = journal.load();
        let store = PartStore::new(journal.0.join("parts"));
        let earlier = owned_part(&store, 31, 9, &["first"]);
        let failed = owned_part(&store, 32, 7, &["failed-1"]);

        let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
        assert_eq!(result.tasks, 1);
        assert!(!gone(&store, &earlier), "the paused retry still resumes its earlier attempt's part");
        assert!(gone(&store, &failed));
    }

    #[test]
    fn retry_ancestors_stop_at_a_cycle() {
        let mut a = row("a", "install", "1.20.1", "interrupted");
        a["retriedFrom"] = serde_json::json!("b");
        let mut b = row("b", "install", "1.20.1", "interrupted");
        b["retriedFrom"] = serde_json::json!("a");
        let journal = Journal::new(serde_json::json!([a, b]));
        let control = journal.load();
        let jobs = control.list();
        assert_eq!(super::retry_ancestors("a", &jobs), vec!["b".to_owned()]);
    }

    #[test]
    fn clear_keeps_a_paused_tasks_parts_even_without_their_lock() {
        let journal = Journal::new(serde_json::json!([row("failed-1", "install", "1.20.1", "failed")]));
        let control = journal.load();
        let paused = control.begin_recorded("install", "1.20.1", "Minecraft 1.20.1", None, RetryRequest::Install { version_id: "1.20.1".into() }).unwrap();
        control.set_paused(&paused, true);
        let store = PartStore::new(journal.0.join("parts"));
        let paused_owned = owned_part(&store, 31, 20, &[paused.as_str()]);
        let unrecorded = kept_part(&store, 32, 8);
        let failed = owned_part(&store, 33, 12, &["failed-1"]);

        let result = control.clear_unfinished(std::slice::from_ref(&store)).unwrap();
        assert_eq!((result.tasks, result.bytes), (1, 12));
        assert!(gone(&store, &failed));
        assert!(paused_owned.file(store.root(), "part").is_file(), "the paused task resumes this part");
        assert!(unrecorded.file(store.root(), "part").is_file(), "a part without a record may be the paused task's");
        control.finish(&paused, Some(CANCELLED));
    }

    #[test]
    fn aurora_checks_never_displace_download_history() {
        let rows: Vec<_> = (0..200).map(|i| row(&format!("aurora-{i}"), "install", "1.21", "failed")).collect();
        let journal = Journal::new(serde_json::json!(rows));
        let control = journal.load();
        for error in [None, Some("Aurora"), Some(CANCELLED)] {
            let id = control.begin("resource-check", "Aurora", "Aurora").unwrap();
            assert_eq!(control.list().len(), 201);
            if error == Some(CANCELLED) { control.cancel(&id); }
            control.finish(&id, error);
            assert_eq!(control.list().len(), 200);
            assert!(control.list().iter().all(|job| job.kind == "install"));
        }
        let queued = control.enqueue("resource-check", "Aurora", "Aurora").unwrap();
        control.cancel(&queued);
        assert!(control.list().iter().all(|job| job.kind == "install"));
    }

    #[test]
    fn aurora_removes_old_and_interrupted_checks_on_load() {
        let journal = Journal::new(serde_json::json!([
            row("a", "resource-check", "Aurora", "failed"),
            row("b", "resource-check", "Aurora", "completed"),
            row("c", "resource-check", "Aurora", "running"),
            row("d", "install", "Aurora", "failed"),
        ]));
        assert_eq!(journal.load().list().len(), 1);
    }

    #[test]
    fn a_retry_keeps_earlier_owners_when_history_reaches_its_limit() {
        let mut parent = retry_row("b", "install", "1.20.1", "cancelled", payload("install"));
        parent["retriedFrom"] = serde_json::json!("a");
        let mut rows = vec![parent];
        rows.extend((1..200).map(|i| row(&format!("failed-{i}"), "install", "1.20.1", "failed")));
        let journal = Journal::new(serde_json::json!(rows));
        let control = journal.load();
        let store = PartStore::new(journal.0.join("parts"));
        let first = owned_part(&store, 53, 9, &["a"]);
        control.queue_retry("b").unwrap();
        drop(control);
        let control = journal.load();
        assert_eq!(control.clear_unfinished(std::slice::from_ref(&store)).unwrap().tasks, 199);
        assert!(!gone(&store, &first));
    }

    #[test]
    fn clear_keeps_the_part_of_every_attempt_an_interrupted_retry_came_from() {
        for (status, removed) in [("failed", 2), ("interrupted", 1)] {
            check_retry_parts_after_clear(status, removed);
        }
    }

    fn check_retry_parts_after_clear(first_status: &str, removed: usize) {
        // "a" stopped after writing bytes; its retry "b" was cancelled before
        // it opened the part; b's retry "c" was interrupted by a shutdown.
        let mut b = retry_row("b", "install", "1.20.1", "cancelled", payload("install"));
        b["retriedFrom"] = serde_json::json!("a");
        let mut c = retry_row("c", "install", "1.20.1", "interrupted", payload("install"));
        c["retriedFrom"] = serde_json::json!("b");
        let journal = Journal::new(serde_json::json!([retry_row("a", "install", "1.20.1", first_status, payload("install")), b, c]));
        let control = journal.load();
        let store = PartStore::new(journal.0.join("parts"));
        let first = owned_part(&store, 51, 9, &["a"]);
        assert_eq!(control.clear_unfinished(std::slice::from_ref(&store)).unwrap().tasks, removed);
        assert!(!gone(&store, &first), "c resumes the part a wrote");

        // After a restart a later clear still keeps it: c carries what it inherited.
        let path = journal.0.join("download-jobs.json");
        let mut rows: Vec<serde_json::Value> = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        rows.push(row("failed-later", "install", "1.20.1", "failed"));
        fs::write(&path, serde_json::to_vec(&rows).unwrap()).unwrap();
        let control = journal.load();
        let later = owned_part(&store, 52, 7, &["failed-later"]);
        assert_eq!(control.clear_unfinished(std::slice::from_ref(&store)).unwrap().tasks, 1);
        assert!(gone(&store, &later));
        assert!(!gone(&store, &first), "c still resumes the part a wrote");
    }

    #[test]
    fn a_history_clear_that_cannot_be_saved_changes_nothing() {
        let journal = Journal::new(serde_json::json!([
            row("failed-1", "install", "1.20.1", "failed"),
            row("completed", "install", "1.20.1", "completed"),
        ]));
        let control = journal.load();
        let store = PartStore::new(journal.0.join("parts"));
        let failed = owned_part(&store, 41, 24, &["failed-1"]);
        let published = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = published.clone();
        control.set_emitter(move |_| {
            seen.fetch_add(1, Ordering::SeqCst);
        });
        // A folder where the journal is written: saving it fails.
        let path = journal.0.join("download-jobs.json");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();

        assert!(control.clear_unfinished(std::slice::from_ref(&store)).is_err());
        assert!(control.clear_history(std::slice::from_ref(&store), true).is_err());
        assert!(control.clear_all_history(std::slice::from_ref(&store)).is_err());
        let listed = control.list();
        assert_eq!(listed.iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["failed-1", "completed"], "the history is unchanged");
        assert_eq!(published.load(Ordering::SeqCst), 0, "no snapshot without the rows removed");
        assert!(!gone(&store, &failed), "the parts stay with the rows that kept them");

        // Once the journal can be saved again, the same clear goes through.
        fs::remove_dir(&path).unwrap();
        assert_eq!(control.clear_unfinished(std::slice::from_ref(&store)).unwrap().tasks, 1);
        assert!(gone(&store, &failed));
        assert_eq!(journal.load().list().iter().map(|job| job.id.as_str()).collect::<Vec<_>>(), ["completed"]);
    }

    #[test]
    fn the_running_task_is_the_owner_its_transfers_record() {
        let control = DownloadControl::default();
        assert_eq!(control.connections().owner(), None);
        let queued = control.enqueue("install", "1.20.1", "Minecraft 1.20.1").unwrap();
        assert_eq!(control.connections().owner(), None, "a queued task transfers nothing yet");
        assert!(control.activate(&queued));
        assert_eq!(control.connections().owner().as_deref(), Some(queued.as_str()));
        control.finish(&queued, None);
        assert_eq!(control.connections().owner(), None);
        let begun = control.begin("install", "1.20.1", "Minecraft 1.20.1").unwrap();
        assert_eq!(control.connections().owner().as_deref(), Some(begun.as_str()));
        control.set_paused(&begun, true);
        assert_eq!(control.connections().owner().as_deref(), Some(begun.as_str()), "a paused task still owns its parts");
        control.finish(&begun, Some(CANCELLED));
        assert_eq!(control.connections().owner(), None);
    }

    #[test]
    fn clear_refuses_while_a_download_is_running_or_queued() {
        let journal = Journal::new(serde_json::Value::Null);
        let control = journal.load();
        let running = control.begin("install", "1.20.1", "Minecraft 1.20.1").unwrap();
        assert_eq!(code(control.clear_unfinished(&[]).unwrap_err()), "download.busy");
        assert_eq!(control.list().len(), 1, "the refused clear changes nothing");
        control.finish(&running, None);
        let queued = control.enqueue("install", "1.20.1", "Minecraft 1.20.1").unwrap();
        assert_eq!(code(control.clear_unfinished(&[]).unwrap_err()), "download.busy");
        assert_eq!(control.list().len(), 2);
        control.cancel(&queued);
    }

    #[test]
    fn u0256_a_retry_hands_each_payload_value_to_the_parameter_of_its_name() {
        fn list(source: &str, opening: &str) -> Vec<String> {
            let (_, rest) = source.split_once(opening).unwrap();
            let (items, _) = rest.split_once(')').unwrap();
            items.split(',').map(|item| item.split(':').next().unwrap().trim().to_owned()).filter(|item| !item.is_empty()).collect()
        }
        let downloads = include_str!("downloads.rs");
        let (_, spawn) = downloads.split_once("fn spawn_retry(").unwrap();
        let (spawn, _) = spawn.split_once("\n}").unwrap();
        for (call, source, signature) in [
            ("crate::loaders::run_queued_loader(", include_str!("loaders.rs"), "pub(crate) async fn run_queued_loader("),
            ("crate::modpacks::run_queued_modpack(", include_str!("modpacks.rs"), "pub(crate) async fn run_queued_modpack("),
            ("crate::modpacks::run_queued_curseforge_modpack(", include_str!("modpacks.rs"), "pub(crate) async fn run_queued_curseforge_modpack("),
        ] {
            let (arguments, parameters) = (list(spawn, call), list(source, signature));
            assert_eq!(arguments[..3], ["app", "state", "id"], "{call}");
            assert_eq!(parameters[..3], ["app", "state", "task"], "{signature}");
            assert_eq!(arguments[3..], parameters[3..], "{call}");
        }
    }

    #[test]
    fn u0256_a_replaced_payload_is_saved_at_once() {
        let journal = Journal::new(serde_json::Value::Null);
        let control = journal.load();
        let create = ResourceRequest {
            source: ResourceSource::Modrinth,
            project_id: "fixture-project".into(),
            resource_type: "mod".into(),
            target: ResourceTarget::Create {
                game_version: "1.21.1".into(), loader: "fabric".into(), loader_version: None,
                name: "Fixture".into(), file_id: None, resource_version_id: Some("newer".into()),
            },
        };
        let task = control.reserve_resource(create.clone()).unwrap();
        let existing = ResourceRequest {
            target: ResourceTarget::Existing {
                version_id: "fabric-test".into(), instance_id: Some("instance".into()), file_id: None, resource_version_id: Some("newer".into()),
            },
            ..create
        };
        control.set_retry(&task, Some(RetryRequest::Resource { request: existing.clone() }));
        // Read back as a restarted launcher would, while the task is still live.
        let reloaded = journal.load();
        let row = job(&reloaded, &task);
        assert_eq!(row.status, "interrupted");
        assert_eq!(row.retry_request(), Some(RetryRequest::Resource { request: existing }));
        assert!(row.retryable);
        control.cancel(&task);
    }

    #[test]
    fn c12_a_curseforge_modpack_retry_round_trips_and_is_offered() {
        let journal = Journal::new(serde_json::Value::Null);
        let control = journal.load();
        let request = RetryRequest::CurseforgeModpack {
            project_id: "90210".into(),
            file_id: 42,
            name: Some("Pack".into()),
            include_optional: true,
        };
        let task = control
            .begin_recorded("modpack", "90210", "安装 CurseForge 整合包", Some("Pack"), request.clone())
            .unwrap();
        control.finish(&task, Some("synthetic failure"));
        let row = job(&control, &task);
        assert_eq!(row.retry_request(), Some(request.clone()));
        assert!(row.retryable);
        assert_eq!(retry_job(&request), ("modpack", "90210".into(), "安装 CurseForge 整合包".into(), Some("Pack".into())));
        let (_, planned) = control.queue_retry(&task).unwrap();
        assert_eq!(planned, request);
    }

    #[test]
    fn u0256_payloads_hold_only_ids_and_names() {
        let requests = [
            RetryRequest::Install { version_id: "1.20.1".into() },
            RetryRequest::Loader { loader: "forge".into(), game_version: "1.20.1".into(), loader_version: "47.2.0".into() },
            RetryRequest::ModrinthModpack { project_id: "1KVo5zza".into(), modpack_version_id: "abc".into(), name: Some("Pack".into()), include_optional: true },
            RetryRequest::CurseforgeModpack { project_id: "90210".into(), file_id: 42, name: Some("Pack".into()), include_optional: true },
        ];
        for request in requests {
            let stored = request.stored().to_string();
            for forbidden in ["http", "\\\\", ":/", "key", "token", "password", "path"] {
                assert!(!stored.to_ascii_lowercase().contains(forbidden), "{stored}");
            }
            let round: RetryEnvelope = serde_json::from_str(&stored).unwrap();
            assert_eq!(round.request, request);
        }
    }

    #[test]
    fn connections_limit_two_lets_a_third_wait_for_a_permit() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let connections = Connections::new(2);
            let first = connections.acquire().await;
            let second = connections.acquire().await;
            assert_eq!((connections.limit(), connections.in_use()), (2, 2));
            let third = connections.acquire();
            tokio::pin!(third);
            assert!(
                tokio::time::timeout(Duration::from_millis(50), &mut third).await.is_err(),
                "a third transfer must wait at the limit"
            );
            drop(first);
            let third = tokio::time::timeout(Duration::from_secs(1), &mut third)
                .await
                .expect("dropping a permit must let the waiter in");
            assert_eq!(connections.in_use(), 2);
            drop(third);
            drop(second);
            assert_eq!(connections.in_use(), 0);
        });
    }

    #[test]
    fn spare_connections_yield_to_a_waiting_transfer() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let connections = Connections::new(1);
            let held = connections.acquire().await;
            assert!(connections.try_acquire_spare().is_none(), "none at the limit");
            let mut waiting = Box::pin(connections.acquire());
            assert!(
                waiting.as_mut().now_or_never().is_none(),
                "the acquire registers as waiting"
            );
            // The limit now has room, but the waiting transfer must go first.
            connections.set_limit(2);
            assert!(
                connections.try_acquire_spare().is_none(),
                "a waiting transfer goes first even below the limit"
            );
            drop(waiting);
            assert!(
                connections.try_acquire_spare().is_some(),
                "below the limit a spare is free"
            );
            assert_eq!(connections.in_use(), 1);
            drop(held);
            assert_eq!(connections.in_use(), 0);
        });
    }

    #[test]
    fn lowering_the_limit_waits_until_use_drops_below_it() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let connections = Connections::new(3);
            let first = connections.acquire().await;
            let second = connections.acquire().await;
            let third = connections.acquire().await;
            connections.set_limit(1);
            assert_eq!((connections.limit(), connections.in_use()), (1, 3));
            let next = connections.acquire();
            tokio::pin!(next);
            assert!(
                tokio::time::timeout(Duration::from_millis(50), &mut next).await.is_err(),
                "three permits in use are above the lowered limit"
            );
            drop(first);
            assert!(
                tokio::time::timeout(Duration::from_millis(30), &mut next).await.is_err(),
                "two permits still fill the lowered limit"
            );
            drop(second);
            assert!(
                tokio::time::timeout(Duration::from_millis(30), &mut next).await.is_err(),
                "the last permit still fills the lowered limit"
            );
            drop(third);
            let next = tokio::time::timeout(Duration::from_secs(1), &mut next)
                .await
                .expect("in use below the lowered limit lets the waiter in");
            assert_eq!(connections.in_use(), 1);
            drop(next);
        });
    }

    #[test]
    fn cancelling_a_wait_removes_it_from_the_waiting_count() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let connections = Connections::new(1);
            let held = connections.acquire().await;
            let mut cancelled = Box::pin(connections.acquire());
            assert!(cancelled.as_mut().now_or_never().is_none());
            connections.set_limit(2);
            assert!(
                connections.try_acquire_spare().is_none(),
                "the wait still reserves its turn"
            );
            drop(cancelled);
            assert!(
                connections.try_acquire_spare().is_some(),
                "a cancelled wait no longer blocks a spare"
            );
            drop(held);
            assert_eq!(connections.in_use(), 0);
        });
    }

    #[test]
    fn peak_tracks_the_high_water_mark_and_limits_are_clamped() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let connections = Connections::new(0);
            assert_eq!(connections.limit(), 1, "a limit of zero clamps to one");
            connections.set_limit(99);
            assert_eq!(connections.limit(), 16, "a limit above sixteen clamps to sixteen");
            connections.set_limit(0);
            assert_eq!(connections.limit(), 1);
            connections.set_limit(16);
            connections.reset_peak();
            assert_eq!(connections.peak(), 0);

            let mut permits = Vec::new();
            for _ in 0..3 {
                permits.push(connections.acquire().await);
            }
            assert_eq!(connections.peak(), 3);
            drop(permits.pop());
            permits.push(connections.acquire().await);
            assert_eq!(connections.peak(), 3, "the peak stays the high-water mark");
            assert_eq!(connections.in_use(), 3);
            drop(permits);
            assert_eq!(connections.in_use(), 0);
        });
    }

    #[test]
    fn connection_futures_and_permits_are_send() {
        fn assert_send<T: Send>(value: T) -> T {
            value
        }
        let connections = Connections::new(1);
        let _future = assert_send(connections.acquire());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let permit = assert_send(connections.acquire().await);
            drop(permit);
        });
    }

    #[test]
    fn connection_waits_are_cancelled_with_the_active_task() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            assert_eq!(control.connections().limit(), 8, "the default concurrency");
            control.set_concurrency(1);
            let task = control.begin("install", "fixture", "Fixture").unwrap();
            let held = control.connections().acquire().await;
            let waiting = control.connection();
            tokio::pin!(waiting);
            assert!(
                tokio::time::timeout(Duration::from_millis(50), &mut waiting).await.is_err(),
                "the connection waits while its only slot is held"
            );
            control.cancel(&task);
            match waiting.await {
                Err(error) => assert_eq!(error, CANCELLED),
                Ok(_) => panic!("a cancelled task must not get a connection"),
            }
            assert_eq!(control.connections().in_use(), 1);
            drop(held);
            assert_eq!(control.connections().in_use(), 0);
            control.finish(&task, Some(CANCELLED));
            assert_eq!(control.list()[0].status, "cancelled");
        });
    }

    #[test]
    fn a_connection_freed_during_a_pause_waits_for_the_resume() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let control = DownloadControl::default();
            control.set_concurrency(1);
            let task = control.begin("install", "fixture", "Fixture").unwrap();
            let held = control.connections().acquire().await;
            let waiting = control.connection();
            tokio::pin!(waiting);
            assert!(tokio::time::timeout(Duration::from_millis(50), &mut waiting).await.is_err());
            control.set_paused(&task, true);
            drop(held);
            assert!(
                tokio::time::timeout(Duration::from_millis(150), &mut waiting).await.is_err(),
                "a paused task sends nothing, even with a connection"
            );
            control.set_paused(&task, false);
            let permit = tokio::time::timeout(Duration::from_secs(1), &mut waiting)
                .await
                .expect("the resume lets it go on")
                .unwrap();
            drop(permit);
            control.finish(&task, None);
        });
    }
}
