//! Resumable download parts (U0266): one stream per file, and for a large
//! file several Range requests at once.
//!
//! A part is named by the file's expected hash and size, so a later attempt
//! (after a failure, a cancel or a restart of the launcher) continues where the
//! last one stopped. A sidecar records which bytes are in place and the
//! origin and validator they came from; a resume is asked for only from the
//! same origin with `If-Range`, and anything unexpected starts again from zero.
//! The whole part is always hashed before publication, so a part is only ever
//! a hint. Parts live outside every target, staged or journaled directory.

use crate::{part_store::{Mark, OVERRUN, PREFIX_CHUNK, ResumablePart, Validator, write_at}, sources::origin};
use std::{io, sync::atomic::{AtomicBool, Ordering}, time::Duration};

/// Files at least this large are fetched as several ranges at once.
pub(crate) const SEGMENT_MIN: u64 = 16 * 1024 * 1024;
/// Requests per file at most, the first one included.
pub(crate) const SEGMENTS: usize = 4;
/// A segment is never smaller than this.
const SEGMENT_FLOOR: u64 = 4 * 1024 * 1024;
/// The file was received in several ranges and some are still missing.
pub(crate) const SEGMENTS_UNFINISHED: &str = "分段下载未完成";
pub(crate) const RANGE_MISMATCH: &str = "续传响应的范围与请求不符";
/// The answer declares another size than the metadata: no retry changes that.
pub(crate) const SIZE_MISMATCH: &str = "下载大小与元数据不一致";

/// Keeps the wait a refused answer asks for. Its message carries only the
/// status, and the wait holds for every request to that server.
fn keep_wait(response: &reqwest::Response) {
    crate::request_pacing::HttpFailure::from_response(response)
        .record(&origin(response.url()), Duration::from_millis(500));
}

/// Waits, cancellably, for a short wait a server asked for to pass before a
/// request that already holds its connection is sent. A longer wait ends the
/// request with the status that asked for it, so the caller's retry or next
/// source decides.
async fn origin_ready<H: Hooks>(hooks: &H, requested: &reqwest::Url) -> Result<(), String> {
    let origin = origin(requested);
    while crate::request_pacing::cooldown(&origin).is_some() {
        let wait = crate::request_pacing::wait_for_origin(&origin, crate::request_pacing::RETRY_BUDGET);
        hooks.cancellable(wait).await?.map_err(|failure| format!("下载失败（HTTP {}）", failure.status))?;
        // A pause may start during the wait, and another response may set
        // a new deadline before the task resumes.
        hooks.checkpoint().await?;
    }
    Ok(())
}

/// What a response to a part request means for the part.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    /// 206 for exactly the missing bytes: append.
    Continue,
    /// 200 with the whole file: start the part again.
    Restart,
    /// The server disagrees about the bytes kept (another range, or a start
    /// past its file): the part is discarded.
    Discard(String),
    /// Any other failure: the part is kept for the next attempt.
    Fail(String),
}

/// Classifies a response to a request for `offset..` of a `size`-byte file
/// (offset 0: no Range was sent).
pub(crate) fn classify(status: u16, content_range: Option<&str>, offset: u64, size: u64) -> Reply {
    let exact = size > 0 && content_range == Some(format!("bytes {offset}-{}/{size}", size - 1).as_str());
    match status {
        200 => Reply::Restart,
        206 if offset > 0 && exact => Reply::Continue,
        206 | 416 => Reply::Discard(RANGE_MISMATCH.into()),
        status => Reply::Fail(format!("下载失败（HTTP {status}）")),
    }
}

/// Classifies a response to a request for `from..=to` of a `size`-byte file:
/// only a 206 for exactly those bytes continues.
pub(crate) fn classify_range(status: u16, content_range: Option<&str>, from: u64, to: u64, size: u64) -> Reply {
    let exact = size > 0 && to < size && content_range == Some(format!("bytes {from}-{to}/{size}").as_str());
    match status {
        200 => Reply::Restart,
        206 if exact => Reply::Continue,
        206 | 416 => Reply::Discard(RANGE_MISMATCH.into()),
        status => Reply::Fail(format!("下载失败（HTTP {status}）")),
    }
}

/// Replaces a client's total timeout for one file transfer: a large file on a
/// slow link must not fail just for taking long, only for stalling.
pub(crate) const TRANSFER_TIMEOUT: Duration = Duration::from_secs(12 * 60 * 60);
pub(crate) const STALLED: &str = "下载连续 30 秒没有收到数据";

/// How a transfer is cancelled, paced and throttled by its caller.
pub(crate) trait Hooks {
    fn cancellable<F: std::future::Future>(&self, future: F) -> impl std::future::Future<Output = Result<F::Output, String>>;
    fn checkpoint(&self) -> impl std::future::Future<Output = Result<(), String>>;
    fn throttle(&self, bytes: usize) -> impl std::future::Future<Output = Result<(), String>>;
    fn stall_limit(&self) -> Duration;
    fn wait_for_stall(&self) -> impl std::future::Future<Output = ()> {
        tokio::time::sleep(self.stall_limit())
    }
    /// The connections a transfer takes its permits from; None: unlimited,
    /// and never segmented.
    fn connections(&self) -> Option<&crate::connections::Connections> {
        None
    }
    /// The bytes in place after each write, wherever they landed: progress
    /// that does not wait for the in-order hash.
    fn received(&self, _done: u64) {}
    #[cfg(test)]
    fn first_stopped(&self, _at: u64) {}
}

/// `hooks`, reporting the bytes in place to `report`.
pub(crate) struct Reporting<'a, H> {
    pub(crate) hooks: &'a H,
    pub(crate) report: &'a (dyn Fn(u64) + Sync),
}

impl<H: Hooks + Sync> Hooks for Reporting<'_, H> {
    async fn cancellable<F: std::future::Future>(&self, future: F) -> Result<F::Output, String> {
        self.hooks.cancellable(future).await
    }
    async fn checkpoint(&self) -> Result<(), String> {
        self.hooks.checkpoint().await
    }
    async fn throttle(&self, bytes: usize) -> Result<(), String> {
        self.hooks.throttle(bytes).await
    }
    fn stall_limit(&self) -> Duration {
        self.hooks.stall_limit()
    }
    async fn wait_for_stall(&self) {
        self.hooks.wait_for_stall().await
    }
    fn connections(&self) -> Option<&crate::connections::Connections> {
        self.hooks.connections()
    }
    fn received(&self, done: u64) {
        (self.report)(done);
    }
}

/// A permit for one request in flight, waited for cancellably; None when the
/// caller has no connection limit.
pub(crate) async fn connection<H: Hooks>(hooks: &H) -> Result<Option<crate::connections::ConnectionPermit<'_>>, String> {
    let permit = match hooks.connections() {
        Some(connections) => Some(hooks.cancellable(connections.acquire()).await?),
        None => None,
    };
    // A pause that began while waiting holds the request back.
    hooks.checkpoint().await?;
    Ok(permit)
}

/// `future`, cancellable, failing when nothing arrives for the stall limit.
pub(crate) async fn within_stall<H: Hooks, F: std::future::Future>(hooks: &H, future: F) -> Result<F::Output, String> {
    let stall = hooks.wait_for_stall();
    futures_util::pin_mut!(stall, future);
    match hooks.cancellable(futures_util::future::select(future, stall)).await? {
        futures_util::future::Either::Left((value, _)) => Ok(value),
        futures_util::future::Either::Right(_) => Err(STALLED.into()),
    }
}

/// Classify a refused CONNECT and a direct HTTP 407 alike. Strip signed URLs
/// from other request errors before passing them to the transfer's caller.
pub(crate) fn transfer_response(
    result: Result<reqwest::Response, reqwest::Error>,
) -> Result<reqwest::Response, String> {
    let response = result.map_err(|error| crate::network::proxy_auth_code(&error)
        .unwrap_or_else(|| error.without_url().to_string()))?;
    if response.status() == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(crate::errors::network::Error::Authentication.code().into());
    }
    Ok(response)
}

/// One attempt to bring the part in `slot` to `size` bytes from `requested`.
/// Asks for the rest with `Range` and `If-Range` when the part came from the
/// same origin, writes a 206 for exactly that range, starts again on a 200,
/// and discards the part on any other range answer. A file of `SEGMENT_MIN`
/// or more whose server takes ranges is fetched in up to `SEGMENTS` ranges at
/// once, the extra ones only on spare connections. `hash` sees every byte of
/// the finished part in order. The caller checks the hash and publishes.
pub(crate) async fn transfer<H: Hooks>(
    request: reqwest::RequestBuilder,
    requested: &reqwest::Url,
    slot: &mut Option<ResumablePart>,
    size: u64,
    hooks: &H,
    check: &(dyn Fn(&reqwest::Response) -> Result<(), String> + Sync),
    hash: &mut (dyn FnMut(&[u8]) + Send),
) -> Result<(), String> {
    let io = |error: io::Error| error.to_string();
    let part = slot.as_mut().ok_or("下载分片不可用")?;
    // The task this transfer runs for, recorded before any byte is written,
    // so clearing the history keeps the parts a resumable task will reopen.
    if let Some(task) = hooks.connections().and_then(crate::connections::Connections::owner) {
        part.note_owner(&task);
    }
    if part.complete() {
        // Everything arrived last time; only the check is left.
        return hash_kept(part, 0, size, hooks, hash).await;
    }
    let resume = part.resume_for(&origin(requested));
    let offset = resume.as_ref().map_or(0, |(offset, _)| *offset);
    let base = request.timeout(TRANSFER_TIMEOUT);
    // Segments are the same request with another Range.
    let extra = base.try_clone();
    let mut request = base;
    if let Some((offset, validator)) = &resume {
        request = request
            .header(reqwest::header::RANGE, format!("bytes={offset}-"))
            .header(reqwest::header::IF_RANGE, validator.as_str());
    }
    let main = connection(hooks).await?;
    // Another request may have been asked to wait while this one waited for its connection.
    origin_ready(hooks, requested).await?;
    let response = transfer_response(within_stall(hooks, request.send()).await?)?;
    let content_range = response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let status = response.status().as_u16();
    let reply = match &resume {
        // A gap at the start (bytes kept further on): `bytes=0-` was sent.
        Some(_) if offset == 0 => classify_range(status, content_range.as_deref(), 0, size - 1, size),
        _ => classify(status, content_range.as_deref(), offset, size),
    };
    let offset = match reply {
        Reply::Continue => offset,
        Reply::Restart => {
            check(&response)?;
            if response.content_length().is_some_and(|length| length != size) {
                return Err(SIZE_MISMATCH.into());
            }
            part.restart(Validator::of(requested, response.headers())).map_err(io)?;
            0
        }
        Reply::Discard(message) => {
            if let Some(part) = slot.take() {
                part.discard();
            }
            return Err(message);
        }
        Reply::Fail(message) => {
            keep_wait(&response);
            return Err(message);
        }
    };
    let part = slot.as_mut().ok_or("下载分片不可用")?;
    if offset > 0 || part.done() > 0 {
        check(&response)?;
        if response.content_length().is_some_and(|length| length != size - offset) {
            return Err("续传响应的长度与请求不符".into());
        }
    }
    hooks.received(part.done());
    let accepts = status == 206
        || response
            .headers()
            .get(reqwest::header::ACCEPT_RANGES)
            .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"bytes"));
    let helpers = match (hooks.connections(), part.validator.if_range().is_some(), extra) {
        (Some(connections), true, Some(extra)) if size >= SEGMENT_MIN && accepts && !part.whole_only => {
            let missing: u64 = part.missing().iter().map(|(from, to)| to - from).sum();
            let wanted = usize::try_from(missing / SEGMENT_FLOOR).unwrap_or(usize::MAX).saturating_sub(1).min(SEGMENTS - 1);
            let permits: Vec<_> = std::iter::from_fn(|| connections.try_acquire_spare()).take(wanted).collect();
            (!permits.is_empty()).then(|| (permits, extra, part.validator.clone()))
        }
        _ => None,
    };
    if let Some((permits, extra, validator)) = helpers {
        let segmenting = Segmenting { permits, main, extra, validator, requested, check };
        return segmented(part, response, offset, segmenting, hooks, hash).await;
    }
    hash_kept(part, 0, offset, hooks, &mut *hash).await?;
    let mut at = offset;
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = within_stall(hooks, futures_util::StreamExt::next(&mut chunks)).await? {
        hooks.checkpoint().await?;
        let chunk = chunk.map_err(|error| error.without_url().to_string())?;
        part.write(at, &chunk).map_err(io)?;
        at += chunk.len() as u64;
        hooks.throttle(chunk.len()).await?;
        hooks.received(part.done());
        hash(&chunk);
        if part.record_due() {
            durable(part, false).await.map_err(io)?;
        }
    }
    drop(main);
    durable(part, true).await.map_err(io)?;
    if !part.complete() {
        return Err("下载在预期大小之前结束".into());
    }
    // The answer may end where bytes kept from before begin: they are
    // hashed from the part, so the hash still covers every byte in order.
    hash_kept(part, at, size, hooks, &mut *hash).await
}

/// What the extra segments of a transfer are made from.
struct Segmenting<'a, 'c> {
    permits: Vec<crate::connections::ConnectionPermit<'c>>,
    /// The first request's permit, for what is fetched after the segments.
    main: Option<crate::connections::ConnectionPermit<'c>>,
    extra: reqwest::RequestBuilder,
    /// The version the first response belongs to.
    validator: Validator,
    requested: &'a reqwest::Url,
    check: &'a (dyn Fn(&reqwest::Response) -> Result<(), String> + Sync),
}

/// A missing range and who is fetching it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Piece {
    start: u64,
    end: u64,
    state: PieceState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PieceState {
    Free,
    Taken,
    Done,
}

/// Splits the missing ranges into pieces of about an equal share for
/// `workers`, each within one gap; a remainder smaller than `floor` stays
/// with the piece before it.
fn plan_pieces(missing: &[(u64, u64)], workers: usize, floor: u64) -> Vec<Piece> {
    let total: u64 = missing.iter().map(|(from, to)| to - from).sum();
    let share = total.div_ceil(workers.max(1) as u64).max(1);
    let mut pieces = Vec::new();
    for &(from, to) in missing {
        let mut start = from;
        while start < to {
            let mut end = (start + share).min(to);
            if to - end < floor {
                end = to;
            }
            pieces.push(Piece { start, end, state: PieceState::Free });
            start = end;
        }
    }
    pieces
}

/// Whether a segment's answer belongs to the version `stored` describes:
/// the same strong tag, or (for a date) no other date.
fn same_version(stored: &Validator, answered: &Validator) -> bool {
    match &stored.etag {
        Some(tag) => answered.etag.as_deref() == Some(tag.as_str()),
        // A 206 need not repeat the date, but a strong tag where the
        // first answer had none is another version.
        None => {
            stored.last_modified.is_some()
                && answered.etag.is_none()
                && (answered.last_modified.is_none() || answered.last_modified == stored.last_modified)
        }
    }
}

/// The part, the pieces, and whether the server refused a segment.
struct Shared<'p> {
    part: std::sync::Mutex<&'p mut ResumablePart>,
    pieces: std::sync::Mutex<Vec<Piece>>,
    refused: AtomicBool,
    recording: AtomicBool,
    /// A segment's answer failed the caller's check (an untrusted host): the
    /// transfer fails as a single stream would.
    untrusted: std::sync::Mutex<Option<String>>,
}

impl<'p> Shared<'p> {
    fn part(&self) -> std::sync::MutexGuard<'_, &'p mut ResumablePart> {
        self.part.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn pieces(&self) -> std::sync::MutexGuard<'_, Vec<Piece>> {
        self.pieces.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn terminal_error(&self) -> Option<String> {
        self.untrusted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// The first free piece of at least the segment floor, now taken;
    /// smaller ones are left to the first response and what follows it.
    fn take_free(&self) -> Option<(u64, u64)> {
        if self.terminal_error().is_some() {
            return None;
        }
        let mut pieces = self.pieces();
        let piece = pieces.iter_mut().find(|piece| piece.state == PieceState::Free && piece.end - piece.start >= SEGMENT_FLOOR)?;
        piece.state = PieceState::Taken;
        Some((piece.start, piece.end))
    }

    /// The piece starting at `start` stopped at `reached`: what is left of it
    /// is free again.
    fn release(&self, start: u64, reached: u64) {
        let mut pieces = self.pieces();
        if let Some(piece) = pieces.iter_mut().find(|piece| piece.start == start) {
            if reached >= piece.end {
                piece.state = PieceState::Done;
            } else {
                piece.start = reached.max(piece.start);
                piece.state = PieceState::Free;
            }
        }
    }

    /// Writes received bytes and reports the bytes in place.
    fn write<H: Hooks>(&self, at: u64, bytes: &[u8], hooks: &H) -> io::Result<()> {
        let done = {
            let mut part = self.part();
            part.write(at, bytes)?;
            part.done()
        };
        hooks.received(done);
        Ok(())
    }

    /// Records the ranges in place when due, one worker at a time: the
    /// ranges are taken before the flush, so only flushed bytes are recorded.
    async fn record_if_due(&self) -> io::Result<()> {
        let (file, ranges) = {
            let part = self.part();
            if !part.record_due() || self.recording.swap(true, Ordering::SeqCst) {
                return Ok(());
            }
            (part.file().try_clone(), part.received.clone())
        };
        let flushed = match file {
            Ok(file) => tokio::task::spawn_blocking(move || file.sync_data()).await.map_err(io::Error::other).and_then(|result| result),
            Err(error) => Err(error),
        };
        let recorded = flushed.and_then(|()| self.part().record_ranges(&ranges));
        self.recording.store(false, Ordering::SeqCst);
        recorded
    }
}

/// The rest of a transfer in several ranges: the first response carries the
/// first piece and runs on into the next free ones; each extra permit
/// fetches free pieces with a closed `Range` and `If-Range`. A segment the
/// server does not answer exactly is given up without touching the part.
/// What is still missing afterwards comes in one stream on the first
/// connection. Nothing is hashed until every byte is in place (segments land
/// out of order and a piece may be written twice): then the whole part is
/// hashed in order from disk, so the hash covers exactly what is published.
async fn segmented<H: Hooks>(
    part: &mut ResumablePart,
    response: reqwest::Response,
    offset: u64,
    segmenting: Segmenting<'_, '_>,
    hooks: &H,
    hash: &mut (dyn FnMut(&[u8]) + Send),
) -> Result<(), String> {
    let io = |error: io::Error| error.to_string();
    let size = part.size;
    let Segmenting { permits, main, extra, validator, requested, check } = segmenting;
    let mut pieces = plan_pieces(&part.missing(), permits.len() + 1, SEGMENT_FLOOR);
    if let Some(first) = pieces.first_mut() {
        first.state = PieceState::Taken;
    }
    // Writing far past the end makes Windows fill the gap with zeros inside
    // that write: do it once, off the task, before the segments start. The
    // byte lies in a missing range, so a segment overwrites it.
    let last = pieces.iter().map(|piece| piece.start).max().unwrap_or(0);
    if part.file().metadata().map_err(io)?.len() < last {
        let file = part.file().try_clone().map_err(io)?;
        tokio::task::spawn_blocking(move || write_at(&file, last - 1, &[0]))
            .await
            .map_err(|error| error.to_string())?
            .map_err(io)?;
    }
    let shared = Shared {
        part: std::sync::Mutex::new(part),
        pieces: std::sync::Mutex::new(pieces),
        refused: AtomicBool::new(false),
        recording: AtomicBool::new(false),
        untrusted: std::sync::Mutex::new(None),
    };
    let fetcher = Fetcher { shared: &shared, extra: &extra, validator: &validator, requested, check, size };
    let helpers = permits.into_iter().map(|permit| fetcher.helper(permit, hooks));
    let (first, _) = futures_util::future::join(fetcher.first(response, offset, hooks), futures_util::future::join_all(helpers)).await;
    let refused = shared.refused.load(Ordering::SeqCst);
    let untrusted = shared.untrusted.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    let part = shared.part.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    part.whole_only |= refused;
    // A cancel ends every segment and the transfer. Otherwise what is still
    // missing (a refused or broken segment, or a first response that broke
    // off) comes in one more stream; the first response's own failure no
    // longer matters once that has run.
    let _ = first;
    let mut failure = hooks.checkpoint().await.err().or(untrusted);
    if failure.is_none() && !part.complete() {
        failure = continue_rest(part, &extra, &validator, requested, check, hooks).await.err();
        if let Err(cancelled) = hooks.checkpoint().await {
            failure = Some(cancelled);
        }
    }
    drop(main);
    durable(part, true).await.map_err(io)?;
    if let Some(error) = failure {
        return Err(error);
    }
    if !part.complete() {
        return Err(SEGMENTS_UNFINISHED.into());
    }
    hash_kept(part, 0, size, hooks, hash).await
}

/// One stream from the first missing byte to the end (after the segments),
/// as a single-stream transfer would continue; a whole-file answer starts
/// the part again. Nothing is hashed here.
async fn continue_rest<H: Hooks>(
    part: &mut ResumablePart,
    extra: &reqwest::RequestBuilder,
    validator: &Validator,
    requested: &reqwest::Url,
    check: &(dyn Fn(&reqwest::Response) -> Result<(), String> + Sync),
    hooks: &H,
) -> Result<(), String> {
    let io = |error: io::Error| error.to_string();
    let size = part.size;
    let Some(&(from, _)) = part.missing().first() else { return Ok(()) };
    hooks.checkpoint().await?;
    // A segment may have been told to wait: the rest is never asked for sooner.
    origin_ready(hooks, requested).await?;
    let request = extra
        .try_clone()
        .ok_or("下载请求无法复制")?
        .header(reqwest::header::RANGE, format!("bytes={from}-"))
        .header(reqwest::header::IF_RANGE, validator.if_range().unwrap_or_default());
    let response = transfer_response(within_stall(hooks, request.send()).await?)?;
    let content_range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|value| value.to_str().ok()).map(str::to_owned);
    let mut at = match classify_range(response.status().as_u16(), content_range.as_deref(), from, size - 1, size) {
        Reply::Continue => {
            check(&response)?;
            if response.content_length().is_some_and(|length| length != size - from) {
                return Err("续传响应的长度与请求不符".into());
            }
            from
        }
        Reply::Restart => {
            check(&response)?;
            if response.content_length().is_some_and(|length| length != size) {
                return Err(SIZE_MISMATCH.into());
            }
            part.restart(Validator::of(requested, response.headers())).map_err(io)?;
            0
        }
        Reply::Discard(message) => {
            // The server disagrees about the bytes kept: they are thrown away.
            part.restart(Validator::default()).map_err(io)?;
            return Err(message);
        }
        Reply::Fail(message) => {
            keep_wait(&response);
            return Err(message);
        }
    };
    let mut chunks = response.bytes_stream();
    while let Some(chunk) = within_stall(hooks, futures_util::StreamExt::next(&mut chunks)).await? {
        hooks.checkpoint().await?;
        let chunk = chunk.map_err(|error| error.without_url().to_string())?;
        part.write(at, &chunk).map_err(io)?;
        at += chunk.len() as u64;
        hooks.throttle(chunk.len()).await?;
        hooks.received(part.done());
        if part.record_due() {
            durable(part, false).await.map_err(io)?;
        }
    }
    Ok(())
}

/// Fetches the pieces of one segmented transfer.
struct Fetcher<'s, 'p, 'a> {
    shared: &'s Shared<'p>,
    extra: &'a reqwest::RequestBuilder,
    validator: &'a Validator,
    requested: &'a reqwest::Url,
    check: &'a (dyn Fn(&reqwest::Response) -> Result<(), String> + Sync),
    size: u64,
}

impl Fetcher<'_, '_, '_> {
    /// The first response, from `offset`: its piece, then each next piece
    /// while nobody has it. It never writes past the piece it holds.
    async fn first<H: Hooks>(&self, response: reqwest::Response, offset: u64, hooks: &H) -> Result<(), String> {
        let io = |error: io::Error| error.to_string();
        let mut piece = offset;
        let mut end = self.shared.pieces().first().map_or(self.size, |piece| piece.end);
        let mut at = offset;
        let mut rest = None;
        let mut chunks = response.bytes_stream();
        let result = async {
            loop {
                if at >= end {
                    if let Some(error) = self.shared.terminal_error() {
                        return Err(error);
                    }
                    // Run on into the next piece if nobody has it (bytes
                    // before it are already in place and arrive again).
                    let mut pieces = self.shared.pieces();
                    if let Some(done) = pieces.iter_mut().find(|candidate| candidate.start == piece) {
                        done.state = PieceState::Done;
                    }
                    match pieces.iter_mut().find(|candidate| candidate.start >= at && candidate.state != PieceState::Done) {
                        Some(next) if next.state == PieceState::Free => {
                            next.state = PieceState::Taken;
                            piece = next.start;
                            end = next.end;
                        }
                        _ => return Ok(()),
                    }
                }
                let chunk = match rest.take() {
                    Some(chunk) => chunk,
                    None => {
                        let Some(chunk) = within_stall(hooks, futures_util::StreamExt::next(&mut chunks)).await? else {
                            return Err("下载在预期大小之前结束".to_owned());
                        };
                        hooks.checkpoint().await?;
                        chunk.map_err(|error| error.without_url().to_string())?
                    }
                };
                // Up to the end of this piece; the rest waits for the next one.
                let room = usize::try_from(end - at).unwrap_or(usize::MAX);
                let chunk = if chunk.len() > room {
                    rest = Some(chunk.slice(room..));
                    chunk.slice(..room)
                } else {
                    chunk
                };
                hooks.throttle(chunk.len()).await?;
                self.shared.write(at, &chunk, hooks).map_err(io)?;
                at += chunk.len() as u64;
                self.shared.record_if_due().await.map_err(io)?;
            }
        }
        .await;
        if result.is_err() {
            self.shared.release(piece, at);
        }
        #[cfg(test)]
        hooks.first_stopped(at);
        result
    }

    /// An extra segment: free pieces, one after another, on its own permit.
    /// A failed piece is free again unless a terminal error stops all helpers.
    async fn helper<H: Hooks>(&self, permit: crate::connections::ConnectionPermit<'_>, hooks: &H) {
        while let Some((from, to)) = self.shared.take_free() {
            if self.fetch(from, to, hooks).await < to {
                break;
            }
        }
        drop(permit);
    }

    /// Fetches `[from, to)` (a taken piece) with a closed Range; returns how
    /// far it got. A failure only ends this piece (a cancel is reported by
    /// the transfer's own checkpoint).
    async fn fetch<H: Hooks>(&self, from: u64, to: u64, hooks: &H) -> u64 {
        let mut at = from;
        if let Err(error) = self.fetch_into(from, to, &mut at, hooks).await {
            if error == crate::errors::network::Error::Authentication.code() {
                self.shared.untrusted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert(error);
            }
        }
        self.shared.release(from, at);
        at
    }

    /// Only an exact 206 from the same version is written; any other answer
    /// marks the server as refusing ranges.
    async fn fetch_into<H: Hooks>(&self, from: u64, to: u64, at: &mut u64, hooks: &H) -> Result<(), String> {
        let refuse = |message: &str| -> Result<(), String> {
            self.shared.refused.store(true, Ordering::SeqCst);
            Err(message.to_owned())
        };
        let request = self
            .extra
            .try_clone()
            .ok_or("下载请求无法复制")?
            .header(reqwest::header::RANGE, format!("bytes={from}-{}", to - 1))
            .header(reqwest::header::IF_RANGE, self.validator.if_range().unwrap_or_default());
        hooks.checkpoint().await?;
        // Another helper can have received a terminal response while we were paused.
        if let Some(error) = self.shared.terminal_error() {
            return Err(error);
        }
        // A server that asked to wait gets no more segments; the piece is left
        // to the stream that finishes the transfer.
        if let Some(failure) = crate::request_pacing::cooldown(&origin(self.requested)) {
            return Err(format!("下载失败（HTTP {}）", failure.status));
        }
        let response = transfer_response(within_stall(hooks, request.send()).await?)?;
        let content_range = response.headers().get(reqwest::header::CONTENT_RANGE).and_then(|value| value.to_str().ok()).map(str::to_owned);
        match classify_range(response.status().as_u16(), content_range.as_deref(), from, to - 1, self.size) {
            Reply::Continue => {}
            // A failed request (a 5xx, a 429) says nothing about ranges.
            Reply::Fail(message) => {
                keep_wait(&response);
                return Err(message);
            }
            Reply::Restart | Reply::Discard(_) => return refuse(RANGE_MISMATCH),
        }
        if response.content_length().is_some_and(|length| length != to - from) {
            return refuse(RANGE_MISMATCH);
        }
        if let Err(error) = (self.check)(&response) {
            self.shared.untrusted.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert(error.clone());
            return Err(error);
        }
        // Another version answers If-Range with the whole file; a validator
        // that differs anyway is refused too.
        if !same_version(self.validator, &Validator::of(self.requested, response.headers())) {
            return refuse(RANGE_MISMATCH);
        }
        let mut chunks = response.bytes_stream();
        while let Some(chunk) = within_stall(hooks, futures_util::StreamExt::next(&mut chunks)).await? {
            hooks.checkpoint().await?;
            let chunk = chunk.map_err(|error| error.without_url().to_string())?;
            if *at + chunk.len() as u64 > to {
                return refuse(OVERRUN);
            }
            hooks.throttle(chunk.len()).await?;
            self.shared.write(*at, &chunk, hooks).map_err(|error| error.to_string())?;
            *at += chunk.len() as u64;
            self.shared.record_if_due().await.map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

/// Flushes the part on a blocking thread (the clone shares the open file, so
/// every write is covered), then records it; the task's other downloads keep
/// running. The record follows only a successful flush.
async fn durable(part: &mut ResumablePart, all: bool) -> io::Result<()> {
    let file = part.file().try_clone()?;
    tokio::task::spawn_blocking(move || if all { file.sync_all() } else { file.sync_data() })
        .await
        .map_err(io::Error::other)??;
    part.record()
}

/// Whether an attempt continued the part and added bytes. A restart does not
/// count; bytes now from another origin than before count from zero.
pub(crate) fn progressed(before: Option<&Mark>, after: Option<&Mark>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => {
            let base = if after.origin == before.origin { before.done } else { 0 };
            after.restarts == before.restarts && after.done > base
        }
        _ => false,
    }
}

/// Whether an attempt left bytes in the part (to be protected from another
/// origin for the rest of the same download).
pub(crate) fn wrote(before: Option<&Mark>, after: Option<&Mark>) -> bool {
    after.is_some_and(|after| after.done > 0 && before != Some(after))
}

/// Hashes the kept bytes of `[from, to)` a piece at a time, letting cancel,
/// pause and the other downloads of the task run in between.
async fn hash_kept<H: Hooks>(part: &mut ResumablePart, from: u64, to: u64, hooks: &H, hash: &mut (dyn FnMut(&[u8]) + Send)) -> Result<(), String> {
    let mut from = from;
    while from < to {
        let read = part.hash_chunk(from, to, PREFIX_CHUNK, hash).map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("下载分片比记录短".into());
        }
        from += read;
        hooks.checkpoint().await?;
        tokio::task::yield_now().await;
    }
    Ok(())
}

/// Some antivirus products (Kaspersky's System Watcher, for one) back up a file
/// that a program they do not trust changes, as `<NAME IN CAPITALS>.tmp` next
/// to it, and remove the copy later. A freshly built test binary is such a
/// program, so folder checks in tests leave these copies out. Every name the
/// launcher itself writes has lower-case letters.
#[cfg(test)]
pub(crate) fn scanner_copy(name: &str) -> bool {
    name.strip_suffix(".tmp").is_some_and(|stem| {
        stem.chars().any(|c| c.is_ascii_uppercase()) && !stem.chars().any(|c| c.is_ascii_lowercase())
    })
}

/// How many entries a folder holds, a scanner's copies left out.
#[cfg(test)]
pub(crate) fn file_count(folder: impl AsRef<std::path::Path>) -> usize {
    std::fs::read_dir(folder)
        .unwrap()
        .filter(|entry| !scanner_copy(&entry.as_ref().unwrap().file_name().to_string_lossy()))
        .count()
}

#[cfg(test)]
#[path = "parts-tests.rs"]
mod tests;

#[cfg(test)]
#[path = "parts-range-server.rs"]
pub(crate) mod range_server;

#[cfg(test)]
mod removal_tests {
    use crate::part_store::{Algo, PartKey, PartStore, open_leaf};
    use std::{fs, path::PathBuf};

    fn temp_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/part-removal-probes")
            .join(uuid::Uuid::new_v4().to_string())
    }

    fn key(n: u64, size: u64) -> PartKey {
        PartKey::new(Algo::Sha1, &format!("{n:040x}"), size).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_scanner_that_holds_a_file_for_a_moment_does_not_lose_the_part() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = temp_root();
        let store = PartStore::new(root.join("parts"));
        fs::create_dir_all(store.root()).unwrap();
        let key = key(1, 100);
        fs::write(key.file(store.root(), "lock"), b"").unwrap();
        fs::write(key.file(store.root(), "part"), vec![7u8; 60]).unwrap();
        fs::write(key.file(store.root(), "json"), serde_json::to_vec(&serde_json::json!({
            "version": 1, "size": 100, "done": 50, "validator": { "origin": "http://a", "etag": "\"v\"" }
        })).unwrap()).unwrap();
        for held in ["lock", "part", "json"] {
            let handle = fs::OpenOptions::new().read(true).share_mode(0).open(key.file(store.root(), held)).unwrap();
            let scanner = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(15));
                drop(handle);
            });
            let part = store.open(&key, 100).unwrap_or_else(|error| panic!("{held}: {error}")).expect("nobody else has the part");
            assert_eq!(part.done(), 50, "{held}");
            scanner.join().unwrap();
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn only_unlocked_parts_are_removed_and_their_bytes_are_counted() {
        let root = temp_root();
        let store = PartStore::new(root.join("parts"));
        fs::create_dir_all(store.root()).unwrap();
        let freed = key(1, 100);
        let held = key(2, 50);
        fs::write(freed.file(store.root(), "part"), vec![0u8; 100]).unwrap();
        fs::write(freed.file(store.root(), "json"), b"{}").unwrap();
        fs::write(held.file(store.root(), "part"), vec![0u8; 50]).unwrap();
        fs::write(held.file(store.root(), "json"), b"{}").unwrap();
        let held_lock = open_leaf(&held.file(store.root(), "lock"), true).unwrap();
        held_lock.try_lock().unwrap();
        // Foreign names and directories with part-like names are never touched.
        fs::write(store.root().join("notes.part"), b"keep").unwrap();
        fs::create_dir(store.root().join(format!("{}.part", key(3, 1).0))).unwrap();

        assert_eq!(store.remove_unreferenced(), 100);
        assert!(!freed.file(store.root(), "part").exists());
        assert!(!freed.file(store.root(), "json").exists());
        assert!(held.file(store.root(), "part").is_file(), "a held part stays");
        assert!(store.root().join("notes.part").is_file());
        assert!(store.root().join(format!("{}.part", key(3, 1).0)).is_dir());

        drop(held_lock);
        assert_eq!(store.remove_unreferenced(), 50);
        assert!(!held.file(store.root(), "part").exists());
        assert!(store.root().join("notes.part").is_file());
        fs::remove_dir_all(root).unwrap();
    }
}
