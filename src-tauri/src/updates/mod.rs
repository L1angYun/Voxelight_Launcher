//! Launcher self-update (U0998 / U0932 / U0936), following the HSRUnlocker
//! design: release metadata from GitHub (API first, static files when rate
//! limited) and the Gitee mirror (its release list first, its "latest
//! release" link when rate limited), checked at the same time in Auto mode.
//! Every request is made here in Rust, through the user's proxy, with no
//! automatic redirects.

pub(crate) mod checker;
pub(crate) mod download;
pub(crate) mod helper;
pub(crate) mod install;
pub(crate) mod manifest;
pub(crate) mod sources;
pub(crate) mod sweep;

use crate::{errors::AppResult, state::LauncherState};
use futures_util::{FutureExt, StreamExt};
use manifest::{Release, SemVer, parse_semver};
use serde::Serialize;
use sources::{Request, Response, Transport};
use std::sync::Arc;

#[cfg(test)]
use manifest::Version;
pub(crate) const GITHUB_REPO: &str = "/L1angYun/Voxelight_Launcher";
pub(crate) const GITEE_REPO: &str = "/L1angyun/Voxelight_Launcher";
pub(crate) const API_LATEST: &str = "https://api.github.com/repos/L1angYun/Voxelight_Launcher/releases/latest";
pub(crate) const API_RELEASES: &str = "https://api.github.com/repos/L1angYun/Voxelight_Launcher/releases?per_page=15";
pub(crate) const MANIFEST_LATEST: &str =
    "https://github.com/L1angYun/Voxelight_Launcher/releases/latest/download/update.json";
/// The newest releases with pre-releases, outside the API and its quota.
pub(crate) const RELEASE_FEED: &str = "https://github.com/L1angYun/Voxelight_Launcher/releases.atom";
pub(crate) const GITEE_RELEASES: &str =
    "https://gitee.com/api/v5/repos/L1angyun/Voxelight_Launcher/releases?direction=desc&per_page=100";
/// Redirects to the newest release's tag page. Gitee limits its API per
/// outgoing address, which a campus, an office or a VPN shares; not this link.
pub(crate) const GITEE_LATEST: &str = "https://gitee.com/L1angyun/Voxelight_Launcher/releases/latest";
/// The public page with the newest releases, pre-releases included, which
/// `releases/latest` leaves out. It stays open when the API refuses.
pub(crate) const GITEE_PAGE: &str = "https://gitee.com/L1angyun/Voxelight_Launcher/releases";
pub(crate) const MAX_METADATA_BYTES: usize = 256 * 1024;
pub(crate) const MAX_RELEASE_LIST_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
pub(crate) const MAX_NOTES_CHARS: usize = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Source {
    #[serde(rename = "github")]
    GitHub,
    Gitee,
}

impl Source {
    pub(crate) fn root(self) -> &'static str {
        match self {
            Self::GitHub => "https://github.com/L1angYun/Voxelight_Launcher",
            Self::Gitee => "https://gitee.com/L1angyun/Voxelight_Launcher",
        }
    }
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::Gitee => "Gitee",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Preference {
    Auto,
    GitHub,
    Gitee,
}

impl Preference {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "github" => Some(Self::GitHub),
            "gitee" => Some(Self::Gitee),
            _ => None,
        }
    }
}

/// Checks and staged installers bind to the resolved channel, never to "auto".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Channel {
    Stable,
    Beta,
}

impl Channel {
    pub(crate) fn effective(value: &str) -> Option<Self> {
        Self::for_version(value, current_semver())
    }

    fn for_version(value: &str, running: SemVer) -> Option<Self> {
        match value {
            "auto" => Some(if running.is_prerelease() { Self::Beta } else { Self::Stable }),
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            _ => None,
        }
    }
    pub(crate) const fn includes_prerelease(self) -> bool {
        matches!(self, Self::Beta)
    }

    fn highest_seen(self, stable: Option<SemVer>, beta: Option<SemVer>) -> Option<SemVer> {
        match self {
            Self::Stable => stable,
            Self::Beta => stable.max(beta),
        }
    }
}

/// The fixed, space-free installer asset name used on both release pages.
pub(crate) fn installer_name_for(version: SemVer) -> String {
    format!("VoxelightLauncher-{}-x64-setup.exe", version.display())
}

#[cfg(test)]
pub(crate) fn installer_name(version: Version) -> String {
    installer_name_for(SemVer::stable(version))
}

pub(crate) fn current_semver() -> SemVer {
    let raw = env!("CARGO_PKG_VERSION");
    if raw.starts_with('v') {
        panic!("the crate version must not start with 'v'");
    }
    parse_semver(raw).expect("the crate version is a valid SemVer stable or pre-release version")
}

#[cfg(test)]
pub(crate) fn current_version() -> Version {
    current_semver().base()
}

pub(crate) fn current_is_prerelease() -> bool {
    current_semver().is_prerelease()
}

pub(crate) fn current_version_string() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// The GitHub REST version HSR pins and tested its parser against.
pub(crate) const GITHUB_API_VERSION: &str = "2026-03-10";
const STREAM_ERROR: &str = "更新数据传输中断";
pub(crate) const RESPONSE_ENDED: &str = "安装包在声明的长度之前结束";

/// A body error: a connection that ends before its declared length is an
/// integrity failure (HSR `IsProtocolLengthFailure`), any other error is a
/// transport failure that another source may get past.
pub(crate) fn stream_error(error: &(dyn std::error::Error + 'static)) -> sources::FetchError {
    let mut cause = Some(error);
    while let Some(current) = cause {
        if current
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::UnexpectedEof)
        {
            return sources::FetchError::Invalid(RESPONSE_ENDED.into());
        }
        cause = current.source();
    }
    sources::FetchError::Transport(STREAM_ERROR.into())
}

/// HSR `MetadataRequest`: the API gets its media type and version; other
/// metadata asks for JSON.
pub(crate) fn request_headers(api: bool) -> &'static [(&'static str, &'static str)] {
    if api {
        &[("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", GITHUB_API_VERSION)]
    } else {
        &[("Accept", "application/json")]
    }
}

/// reqwest's error text names the URL, which can carry a signed CDN query;
/// report a fixed message (or the proxy authentication code) instead.
pub(crate) fn transport_error(error: &reqwest::Error) -> String {
    crate::network::proxy_auth_code(error).unwrap_or_else(|| "无法连接更新服务器".into())
}

/// The production transport: HTTPS only, no redirects (every hop is checked
/// by `sources`), the user's proxy, no cookies or credentials, fixed UA.
struct HttpTransport(reqwest::Client);

impl HttpTransport {
    fn new(state: &LauncherState) -> Result<Self, String> {
        let builder = reqwest::Client::builder()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(10))
            .user_agent(concat!("VoxelightLauncher/", env!("CARGO_PKG_VERSION"), " (updater)"));
        crate::state::for_state_builder(state, builder)?
            .build()
            .map(Self)
            .map_err(|_| "无法建立更新网络客户端".into())
    }
}

impl Transport for HttpTransport {
    fn send(&self, request: Request) -> futures_util::future::BoxFuture<'_, Result<Response, String>> {
        async move {
            let mut builder = self.0.get(&request.url);
            for (name, value) in request_headers(request.api) {
                builder = builder.header(*name, *value);
            }
            let response = builder.send().await.map_err(|error| transport_error(&error))?;
            let header = |name: &str| {
                response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned)
            };
            Ok(Response {
                status: response.status().as_u16(),
                location: header("location"),
                retry_after: header("retry-after"),
                rate_remaining: header("x-ratelimit-remaining"),
                rate_reset: header("x-ratelimit-reset"),
                content_length: response.content_length(),
                body: response
                    .bytes_stream()
                    .map(|chunk| chunk.map(|bytes| bytes.to_vec()).map_err(|error| stream_error(&error)))
                    .boxed(),
            })
        }
        .boxed()
    }
}

/// The verified installer and the source/channel preference whose check
/// offered it: the install refuses it once either saved value changed.
struct Staged {
    update: download::StagedUpdate,
    preference: Preference,
    channel: Channel,
}

/// What the newest check left. One lock, so the package that can be
/// downloaded always belongs to the result the window shows.
#[derive(Default)]
struct CheckResult {
    /// Counts checks and everything that clears them: a check that is no
    /// longer the newest publishes nothing.
    run: u64,
    /// The offered package and the source/channel preference its check used
    /// (HSR binds the preference into the package).
    offered: Option<(manifest::Package, Preference, Channel)>,
    /// The last check's view and the source/channel it used, for a window that
    /// reloads (get_launcher_update_state).
    last: Option<(UpdateView, Preference, Channel)>,
}

/// Per-session update state (managed by Tauri). The renderer never supplies
/// a URL, hash or path: the download uses the package of the last check.
#[derive(Default)]
pub(crate) struct UpdateService {
    failure: std::sync::Mutex<Option<&'static str>>,
    rate_limit: checker::RateLimit,
    check: std::sync::Mutex<CheckResult>,
    staged: tokio::sync::Mutex<Option<Staged>>,
    /// IDLE, RUNNING or CANCELLING: one atomic, so a cancel can never land
    /// after a finished download cleared it.
    download_state: std::sync::atomic::AtomicU8,
}

const IDLE: u8 = 0;
const RUNNING: u8 = 1;
const CANCELLING: u8 = 2;
/// The install hand-off owns the service: no download may start.
const INSTALLING: u8 = 3;

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateView {
    current_version: String,
    latest_version: String,
    /// True when `latest_version` is a pre-release (alpha / beta / rc).
    prerelease: bool,
    /// "newer", "current", "stale" (behind a version seen before) or "noStableRelease".
    status: &'static str,
    source: Source,
    release_url: String,
    notes: Option<String>,
    installer_size: Option<u64>,
}

fn view(release: &Release, offer: checker::Offer) -> UpdateView {
    UpdateView {
        current_version: current_version_string(),
        latest_version: release.version.display(),
        prerelease: release.version.is_prerelease(),
        status: match offer {
            checker::Offer::Newer => "newer",
            checker::Offer::Current => "current",
            checker::Offer::Stale => "stale",
        },
        source: release.source,
        release_url: release.release_url(),
        notes: release.notes.clone(),
        installer_size: release.package.as_ref().map(|package| package.size),
    }
}

/// Checks, records the highest version seen (separate monotonic watermarks for
/// stable and beta channels) and returns the offer.
async fn finish_check(
    state: &LauncherState,
    service: &UpdateService,
    run: u64,
    transport: &dyn Transport,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<UpdateView, String> {
    // This snapshot only guides how long Auto waits. Recheck the watermark before offering anything.
    let (preference, channel, seen) = {
        let snap = state.snapshot()?;
        let preference = Preference::parse(&snap.config.update_source).ok_or("更新来源无效")?;
        let channel = Channel::effective(&snap.config.update_channel).ok_or("更新通道无效")?;
        let seen = channel.highest_seen(
            snap.update_highest_seen.as_deref().and_then(parse_semver),
            snap.update_highest_seen_beta.as_deref().and_then(parse_semver),
        );
        (preference, channel, seen)
    };
    let answer = checker::check_channel(transport, preference, channel, seen, &service.rate_limit, now).await?;
    // The watermark and the offer must belong to the same check.
    let mut check = service.check.lock().map_err(|_| "更新状态异常")?;
    if check.run != run {
        return Err(SUPERSEDED.into());
    }
    let snap = state.snapshot()?;
    // Saved another way meanwhile (a factory reset writes the defaults).
    if Preference::parse(&snap.config.update_source) != Some(preference)
        || Channel::effective(&snap.config.update_channel) != Some(channel)
    {
        return Err(SOURCE_CHANGED.into());
    }
    let release = match answer {
        checker::Answer::Release(release) => release,
        checker::Answer::NoStableRelease(source) => {
            let view = UpdateView {
                current_version: current_version_string(),
                latest_version: String::new(),
                prerelease: false,
                status: "noStableRelease",
                source,
                release_url: String::new(),
                notes: None,
                installer_size: None,
            };
            return Ok(check.record_check(preference, channel, view, None));
        }
    };
    let seen_stable = snap.update_highest_seen.as_deref().and_then(parse_semver);
    let seen_beta = snap.update_highest_seen_beta.as_deref().and_then(parse_semver);
    let seen = channel.highest_seen(seen_stable, seen_beta);
    let offer = checker::classify_semver(&release, current_semver(), seen);
    // Only a release that can be installed moves the watermark: one whose
    // installer never appears must not hide the lower versions that have one.
    if offer != checker::Offer::Stale && release.package.is_some() {
        let release_version = release.version;
        let highest = release_version.display();
        let update_stable = !release_version.is_prerelease() && seen_stable.is_none_or(|s| release_version > s);
        let update_beta = channel == Channel::Beta && seen_beta.is_none_or(|s| release_version > s);
        if update_stable || update_beta {
            state.update(|data| {
                if !release_version.is_prerelease() {
                    let current_seen = data.update_highest_seen.as_deref().and_then(parse_semver);
                    if current_seen.is_none_or(|existing| release_version > existing) {
                        data.update_highest_seen = Some(highest.clone());
                    }
                }
                if channel == Channel::Beta {
                    let current_beta = data.update_highest_seen_beta.as_deref().and_then(parse_semver);
                    if current_beta.is_none_or(|existing| release_version > existing) {
                        data.update_highest_seen_beta = Some(highest.clone());
                    }
                }
                Ok(())
            })?;
        }
    }
    let view = view(&release, offer);
    let package = if offer == checker::Offer::Newer { release.package } else { None };
    Ok(check.record_check(preference, channel, view, package))
}

impl CheckResult {
    fn record_check(
        &mut self,
        preference: Preference,
        channel: Channel,
        view: UpdateView,
        package: Option<manifest::Package>,
    ) -> UpdateView {
        self.offered = package.map(|package| (package, preference, channel));
        self.last = Some((view.clone(), preference, channel));
        view
    }
}

impl UpdateService {
    pub(crate) fn on_startup(failure: Option<&'static str>) -> Self {
        Self { failure: std::sync::Mutex::new(failure), ..Self::default() }
    }

    /// A factory reset can commit a new channel while a transfer owns the slot.
    /// Cancel slow reads, then wait for any final publication before dropping it.
    pub(crate) async fn reset_channel(&self, saved: &str) {
        request_cancel(self);
        let _ = self.forget_check();
        let mut slot = self.staged.lock().await;
        if slot.as_ref().is_some_and(|staged| Some(staged.channel) != Channel::effective(saved)) {
            *slot = None;
        }
    }

    /// Clears the result; the returned number identifies a check that starts now.
    fn forget_check(&self) -> Result<u64, String> {
        let mut check = self.check.lock().map_err(|_| "更新状态异常")?;
        *check = CheckResult { run: check.run + 1, ..Default::default() };
        Ok(check.run)
    }
}

/// Stable codes for the renderer; the message stays as the detail.
pub(crate) fn check_error(detail: String) -> crate::errors::AppError {
    use crate::errors::AppError;
    if crate::errors::network::Error::is_code(&detail) {
        return AppError::new(detail);
    }
    let code = if detail.starts_with(checker::QUOTA_EXHAUSTED) || detail.starts_with(checker::GITEE_LIMITED) {
        "update.rateLimited"
    } else if detail.ends_with(checker::TIMED_OUT) {
        "update.timedOut"
    } else if detail == SOURCE_CHANGED {
        "update.sourceChanged"
    } else {
        "update.checkFailed"
    };
    AppError::new(code).with_detail(detail)
}

pub(crate) const ALREADY_DOWNLOADING: &str = "更新已在下载中";
pub(crate) const NOT_OFFERED: &str = "没有可下载的更新，请先检查更新";
pub(crate) const SOURCE_CHANGED: &str = "更新来源已更改，请重新检查更新";
/// A newer check already owns the result; only a window that is gone waits for this one.
pub(crate) const SUPERSEDED: &str = "已有更新的检查，本次结果已忽略";

pub(crate) fn download_error(detail: String) -> crate::errors::AppError {
    use crate::errors::AppError;
    if crate::errors::network::Error::is_code(&detail) {
        return AppError::new(detail);
    }
    let code = match detail.as_str() {
        crate::downloads::CANCELLED => "update.cancelled",
        SOURCE_CHANGED => "update.sourceChanged",
        NOT_OFFERED => "update.notOffered",
        ALREADY_DOWNLOADING => "update.downloading",
        _ => "update.downloadFailed",
    };
    AppError::new(code).with_detail(detail)
}

#[tauri::command]
pub(crate) async fn check_launcher_update(
    state: tauri::State<'_, Arc<LauncherState>>,
    service: tauri::State<'_, Arc<UpdateService>>,
    request_id: Option<String>,
) -> AppResult<UpdateView> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            check_launcher_update_inner(&state, &service).await
        })
        .await
}

async fn check_launcher_update_inner(state: &LauncherState, service: &UpdateService) -> AppResult<UpdateView> {
    let run = service.forget_check().map_err(check_error)?;
    let transport = HttpTransport::new(state).map_err(check_error)?;
    finish_check(state, service, run, &transport, chrono::Utc::now()).await.map_err(check_error)
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StagedView {
    version: String,
    file_name: String,
    size: u64,
}

impl StagedView {
    fn of(package: &manifest::Package) -> Self {
        Self { version: package.version.display(), file_name: package.file_name.clone(), size: package.size }
    }
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent {
    downloaded: u64,
    total: u64,
}

/// Returns the download state to IDLE however the download ends.
struct Downloading<'a>(&'a UpdateService);

impl Drop for Downloading<'_> {
    fn drop(&mut self) {
        self.0.download_state.store(IDLE, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The same installer bytes and name, wherever they were fetched from: in
/// Auto either source may answer a later check first.
fn same_installer(a: &manifest::Package, b: &manifest::Package) -> bool {
    a.version == b.version && a.file_name == b.file_name && a.size == b.size && a.sha256 == b.sha256
}

/// Downloads and verifies the offered package (the renderer supplies
/// nothing). A second call while one runs is refused; an already staged
/// package for the same version is reused.
pub(crate) async fn download_with(
    state: &LauncherState,
    service: &UpdateService,
    transport: &dyn Transport,
    root: &std::path::Path,
    progress: &(dyn Fn(u64, u64) + Sync),
) -> Result<StagedView, String> {
    use std::sync::atomic::Ordering;
    if service.download_state.compare_exchange(IDLE, RUNNING, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return Err(ALREADY_DOWNLOADING.into());
    }
    let _downloading = Downloading(service);
    let (package, checked_with, checked_channel) =
        service.check.lock().map_err(|_| "更新状态异常")?.offered.clone().ok_or(NOT_OFFERED)?;
    let view = StagedView::of(&package);
    let mut staged = service.staged.lock().await;
    // A source or channel change after the check needs a new check (HSR clears the
    // result), so an excluded host or channel is never contacted. Read after taking the
    // slot: a preference change holds it (set_preferences_with).
    let cfg = state.snapshot()?.config;
    let preference = Preference::parse(&cfg.update_source).ok_or("更新来源无效")?;
    let channel = Channel::effective(&cfg.update_channel).ok_or("更新通道无效")?;
    if preference != checked_with || channel != checked_channel {
        return Err(SOURCE_CHANGED.into());
    }
    let cancelled = || service.download_state.load(Ordering::SeqCst) == CANCELLING;
    match staged.as_mut().filter(|current| {
        current.channel == channel && same_installer(&current.update.package, &package)
            // A previous hand-off may have left its helper behind. Never replace it.
            && std::fs::symlink_metadata(current.update.directory.join(helper::HELPER_EXE))
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }) {
        // Reused for this check, which may have used another source.
        Some(current) => current.preference = preference,
        // The earlier verified file goes only once its replacement is verified.
        None => {
            let update = download::download(transport, &package, preference, root, progress, &cancelled).await?;
            *staged = Some(Staged { update, preference, channel });
        }
    }
    // A cancel that arrived while the file was being published and re-checked
    // still wins (HSR checks the token after DownloadAsync); the verified file
    // stays staged for the next attempt.
    if cancelled() {
        return Err(crate::downloads::CANCELLED.into());
    }
    Ok(view)
}

#[tauri::command]
pub(crate) async fn download_launcher_update(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<LauncherState>>,
    service: tauri::State<'_, Arc<UpdateService>>,
    request_id: Option<String>,
) -> AppResult<StagedView> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            use tauri::Emitter;
            let transport = HttpTransport::new(&state).map_err(download_error)?;
            let root = download::updates_root().map_err(download_error)?;
            let last = std::sync::atomic::AtomicU64::new(u64::MAX);
            let progress = |downloaded: u64, total: u64| {
                // At most one event per percent.
                let percent = downloaded.saturating_mul(100) / total.max(1);
                if last.swap(percent, std::sync::atomic::Ordering::Relaxed) != percent {
                    let _ = app.emit("launcher://update-progress", ProgressEvent { downloaded, total });
                }
            };
            download_with(&state, &service, &transport, &root, &progress).await.map_err(download_error)
        })
        .await
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UpdateState {
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<&'static str>,
    current_version: String,
    /// The last check, if it used the source saved now.
    check: Option<UpdateView>,
    /// "idle", "downloading", "cancelling" or "installing".
    download: &'static str,
    /// The verified installer waiting for the install (none while a download holds the slot).
    staged: Option<StagedView>,
    /// Why the install would be refused right now (an update.* code), so the
    /// window does not download an installer it cannot use yet.
    busy: Option<&'static str>,
}

pub(crate) fn state_with(
    state: &LauncherState,
    service: &UpdateService,
    servers: &crate::server_manager::ServerRegistry,
) -> Result<UpdateState, String> {
    // A failed hand-off belongs to the previous session. Deliver it even
    // when this session cannot yet determine whether installing is safe.
    if let Some(reason) = service.failure.lock().unwrap_or_else(|e| e.into_inner()).take() {
        return Ok(UpdateState {
            failure: Some(reason), current_version: current_version_string(),
            check: None, download: "idle", staged: None, busy: Some(reason),
        });
    }
    let cfg = state.snapshot()?.config;
    let preference = Preference::parse(&cfg.update_source);
    let channel = Channel::effective(&cfg.update_channel);
    let check = service.check.lock().ok().and_then(|check| {
        check
            .last
            .as_ref()
            .filter(|(_, used_source, used_channel)| Some(*used_source) == preference && Some(*used_channel) == channel)
            .map(|(view, ..)| view.clone())
    });
    let download = match service.download_state.load(std::sync::atomic::Ordering::SeqCst) {
        RUNNING => "downloading",
        CANCELLING => "cancelling",
        INSTALLING => "installing",
        _ => "idle",
    };
    let staged = service.staged.try_lock().ok().and_then(|slot| {
        slot.as_ref()
            .filter(|staged| Some(staged.channel) == channel && Some(staged.preference) == preference)
            .map(|staged| StagedView::of(&staged.update.package))
    });
    // The same order as hold_idle: the operation lock, then what is running.
    let busy = match state.operation.try_lock() {
        Err(_) => Some("update.tasksRunning"),
        Ok(_) => install::busy_reason(activity(state, service, servers)?),
    };
    Ok(UpdateState { failure: None, current_version: current_version_string(), check, download, staged, busy })
}

/// What the backend still holds for this session, for a window that reloads.
#[tauri::command]
pub(crate) fn get_launcher_update_state(
    state: tauri::State<'_, Arc<LauncherState>>,
    service: tauri::State<'_, Arc<UpdateService>>,
    servers: tauri::State<'_, Arc<crate::server_manager::ServerRegistry>>,
) -> AppResult<UpdateState> {
    state_with(&state, &service, &servers).map_err(crate::errors::expected)
}

/// Saves "check on startup", the update source, and the update channel at once.
/// A new source or channel clears the check, and cannot be chosen while a
/// download or the install holds the service.
pub(crate) fn set_preferences_with(
    state: &LauncherState,
    service: &UpdateService,
    check_for_updates: bool,
    update_source: &str,
    update_channel: Option<&str>,
) -> AppResult<crate::models::Config> {
    use crate::errors::AppError;
    Preference::parse(update_source).ok_or_else(|| AppError::new("update.sourceInvalid"))?;
    let current = state.snapshot()?.config;
    let next_channel = update_channel.unwrap_or(&current.update_channel);
    let effective = Channel::effective(next_channel);
    if update_channel.is_some() && effective.is_none() {
        return Err(AppError::new("update.channelInvalid"));
    }
    let channel_changed = Channel::effective(&current.update_channel) != effective;
    let changed = current.update_source != update_source || channel_changed;
    // Holding the slot orders this against a download that waits for it.
    let slot = if changed {
        let busy = service.download_state.load(std::sync::atomic::Ordering::SeqCst) != IDLE;
        let slot = service.staged.try_lock().ok().filter(|_| !busy);
        Some(slot.ok_or_else(|| AppError::new("update.downloading"))?)
    } else {
        None
    };
    let config = state.update(|data| {
        data.config.check_for_updates = check_for_updates;
        data.config.update_source = update_source.to_owned();
        data.config.update_channel = next_channel.to_owned();
        Ok(data.config.clone())
    })?;
    if let Some(mut slot) = slot {
        if channel_changed {
            *slot = None;
        }
        service.forget_check()?;
    }
    Ok(config)
}

#[tauri::command]
pub(crate) fn set_launcher_update_preferences(
    state: tauri::State<'_, Arc<LauncherState>>,
    service: tauri::State<'_, Arc<UpdateService>>,
    check_for_updates: bool,
    update_source: String,
    update_channel: Option<String>,
) -> AppResult<crate::models::Config> {
    set_preferences_with(&state, &service, check_for_updates, &update_source, update_channel.as_deref())
        .map(crate::models::Config::with_folder_availability)
}

/// Asks a running update download to stop; it removes its own files.
#[tauri::command]
pub(crate) fn cancel_launcher_update(service: tauri::State<'_, Arc<UpdateService>>) {
    request_cancel(&service);
}

/// Only a running download can be cancelled; IDLE stays IDLE, so a late
/// cancel can never stop the next download.
pub(crate) fn request_cancel(service: &UpdateService) {
    use std::sync::atomic::Ordering;
    let _ = service.download_state.compare_exchange(RUNNING, CANCELLING, Ordering::SeqCst, Ordering::SeqCst);
}

/// What is running right now, for the install gate.
pub(crate) fn activity(
    state: &LauncherState,
    service: &UpdateService,
    servers: &crate::server_manager::ServerRegistry,
) -> Result<install::Activity, String> {
    Ok(install::Activity {
        games: state.games.snapshot()?.len(),
        servers: servers.any_running_with_records(state),
        tasks: !state.control.is_idle(),
        update_download: service.download_state.load(std::sync::atomic::Ordering::SeqCst) != IDLE,
    })
}

/// Everything the install holds until the process exits: the operation and
/// server locks and the INSTALLING download state. Dropping it (any refusal
/// after the gate) gives all of them back.
pub(crate) struct InstallGate<'a> {
    _operation: tokio::sync::MutexGuard<'a, ()>,
    _servers: tokio::sync::MutexGuard<'a, ()>,
    service: &'a UpdateService,
}

impl Drop for InstallGate<'_> {
    fn drop(&mut self) {
        self.service.download_state.store(IDLE, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Installation requires an idle launcher and exclusive use of its executable.
/// A failed process check also blocks the hand-off.
pub(crate) fn hold_idle<'a>(
    state: &'a LauncherState,
    service: &'a UpdateService,
    servers: &'a crate::server_manager::ServerRegistry,
    executable: &std::path::Path,
    me: crate::process_identity::Identity,
    others: impl Fn(&std::path::Path, Option<crate::process_identity::Identity>) -> Result<crate::process_identity::ExecutableUse, String>,
) -> AppResult<InstallGate<'a>> {
    use crate::errors::AppError;
    use std::sync::atomic::Ordering;
    let operation = state.operation.try_lock().map_err(|_| AppError::new("update.tasksRunning"))?;
    let server_lock = servers.try_hold().ok_or_else(|| AppError::new("update.serverRunning"))?;
    if let Some(code) = install::busy_reason(activity(state, service, servers)?) {
        return Err(AppError::new(code));
    }
    service
        .download_state
        .compare_exchange(IDLE, INSTALLING, Ordering::SeqCst, Ordering::SeqCst)
        .map_err(|_| AppError::new("update.downloading"))?;
    let gate = InstallGate { _operation: operation, _servers: server_lock, service };
    use crate::process_identity::ExecutableUse;
    match others(executable, Some(me)) {
        Ok(ExecutableUse::Free) => Ok(gate),
        Ok(ExecutableUse::Launcher) => Err(AppError::new("update.otherInstance")),
        Ok(ExecutableUse::Busy) => Err(AppError::new("update.fileBusy")),
        Err(detail) => Err(AppError::new("update.otherInstanceUnknown").with_detail(detail)),
    }
}

/// Takes the re-verified installer once the helper is ready. The saved source
/// or channel may have changed since its check (a factory reset during the
/// download): that installer is refused, so a beta never installs on Stable.
/// The caller holds the operation lock, so neither can change after this.
fn prepare_hand_off(
    state: &LauncherState,
    slot: &mut Option<Staged>,
    executable: &std::path::Path,
) -> AppResult<(Staged, std::path::PathBuf)> {
    use crate::errors::AppError;
    let staged = slot.as_mut().ok_or_else(|| AppError::new("update.notStaged"))?;
    let config = state.snapshot()?.config;
    if Preference::parse(&config.update_source) != Some(staged.preference)
        || Channel::effective(&config.update_channel) != Some(staged.channel)
    {
        return Err(AppError::new("update.sourceChanged"));
    }
    // A failed re-check drops the staged update, which removes its files.
    if let Err(error) = staged.update.verify() {
        *slot = None;
        return Err(error.into());
    }
    let helper_exe = install::copy_helper(executable, &staged.update)?;
    let staged = slot.take().ok_or_else(|| AppError::new("update.notStaged"))?;
    Ok((staged, helper_exe))
}

/// Installs the staged update on exit. Refused unless the launcher is idle:
/// no game, no managed server, no download or launch task, no update
/// download. The operation and server locks are taken here and never
/// released, so nothing can start between the check and the exit.
/// `error_text` and `logs_text` are the helper's localized failure texts.
#[tauri::command]
pub(crate) async fn install_launcher_update_and_exit(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<LauncherState>>,
    service: tauri::State<'_, Arc<UpdateService>>,
    servers: tauri::State<'_, Arc<crate::server_manager::ServerRegistry>>,
    error_text: String,
    logs_text: String,
    request_id: Option<String>,
) -> AppResult<()> {
    state
        .request_ledger
        .once(request_id.as_deref(), async {
            use crate::errors::AppError;
            let bounded = |text: String| -> AppResult<String> {
                (!text.trim().is_empty() && text.chars().count() <= 4096)
                    .then_some(text)
                    .ok_or_else(|| AppError::new("update.invalidText"))
            };
            let (error_text, logs_text) = (bounded(error_text)?, bounded(logs_text)?);
            let executable = std::env::current_exe().map_err(|_| AppError::new("update.handOffFailed"))?;
            let parent = install::current_identity()?;
            let saves = crate::exit_saves::prepare(state.inner(), |_| {}).await
                .ok_or_else(|| AppError::new("update.tasksRunning"))?;
            let gate = hold_idle(&state, &service, &servers, &executable, parent, |path, except| {
                helper::check_users(&helper::System::default(), path, except)
            })?;
            let mut slot = service.staged.lock().await;
            let (staged, helper_exe) = prepare_hand_off(&state, &mut slot, &executable)?;
            let command = install::helper_command(&helper_exe, &staged.update, parent, &executable, &error_text, &logs_text);
            if let Err(error) = install::hand_off(command).await {
                let removed = crate::storage::retry_transient_io(|| std::fs::remove_file(&helper_exe));
                if removed.is_ok() || removed.is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound) {
                    *slot = Some(staged);
                }
                return Err(AppError::new("update.handOffFailed").with_detail(error));
            }
            staged.update.hand_off();
            // Keep the locks and the INSTALLING state for the rest of this process's life.
            saves.commit();
            std::mem::forget(gate);
            app.exit(0);
            Ok(())
        })
        .await
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

#[cfg(test)]
#[path = "handoff-tests.rs"]
mod handoff_tests;
