//! The update check (ported from HSRUnlocker `UpdateChecker.cs`): GitHub API
//! first with a tag-bound update.json fallback when rate limited (Beta finds
//! its tag in the release feed), the Gitee release list with its "latest
//! release" link behind it, and both at once in Auto mode.
//! Same version with different installer bytes is an error.
use super::manifest::{
    parse_release_for_channel, pick_gitee_release_for_channel, pick_github_release, strict_json, Release, SemVer,
};
#[cfg(test)]
use super::manifest::Version;
use super::sources::{file_url, get_file, gitee_latest_tag, manifest_location_tag, newest_feed_tag, newest_page_tag, read_body, Request, Response, Transport};
use super::{
    Channel, Preference, Source, API_LATEST, API_RELEASES, GITEE_LATEST, GITEE_PAGE, GITEE_RELEASES, MANIFEST_LATEST, RELEASE_FEED,
    MAX_METADATA_BYTES, MAX_RELEASE_LIST_BYTES,
};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use std::sync::Mutex;
use std::time::Duration;

const GITHUB_DEADLINE: Duration = Duration::from_secs(5);
const GITEE_DEADLINE: Duration = Duration::from_secs(8);
const SECOND_ANSWER_WINDOW: Duration = Duration::from_secs(1);

/// The API quota is exhausted until this time; until then the GitHub side
/// reads the static files instead.
#[derive(Default)]
pub(crate) struct RateLimit(Mutex<Option<DateTime<Utc>>>);

impl RateLimit {
    /// The cooldown deadline, if it is still in the future.
    pub(crate) fn until(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.0.lock().ok().and_then(|value| *value).filter(|until| *until > now)
    }
    fn set(&self, until: DateTime<Utc>) {
        if let Ok(mut value) = self.0.lock() {
            *value = Some(until);
        }
    }
}

/// HSR `ReadRateLimit`. Retry-After is unsigned delta-seconds capped at a
/// day before any arithmetic, or an HTTP date; anything else is ignored, so
/// no header value can overflow (a panic would abort the release build).
pub(crate) fn rate_limited_until(response: &Response, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let exhausted = response.rate_remaining.as_deref().map(str::trim) == Some("0");
    if response.status != 429 && (response.status != 403 || (!exhausted && response.retry_after.is_none())) {
        return None;
    }
    let day = ChronoDuration::hours(24);
    let mut retry = response.retry_after.as_deref().map(str::trim).and_then(|value| {
        match value.parse::<u32>() {
            Ok(seconds) => Some(now + ChronoDuration::seconds(i64::from(seconds).min(86_400))),
            Err(_) => DateTime::parse_from_rfc2822(value).ok().map(|date| date.with_timezone(&Utc)),
        }
    });
    if let Some(reset) = response
        .rate_reset
        .as_deref()
        .and_then(|value| value.trim().parse::<i64>().ok())
        .and_then(|seconds| DateTime::<Utc>::from_timestamp(seconds, 0))
    {
        retry = Some(retry.map_or(reset, |current| current.max(reset)));
    }
    Some(retry.unwrap_or(now + ChronoDuration::minutes(1)).clamp(now + ChronoDuration::seconds(1), now + day))
}

async fn json_of(response: Response, limit: usize) -> Result<serde_json::Value, String> {
    strict_json(&read_body(response, limit).await?, limit)
}

/// The start of the quota diagnosis, so the renderer can name it (update.rateLimited).
pub(crate) const QUOTA_EXHAUSTED: &str = "GitHub API 调用次数已用完";
/// The same for Gitee, whose limit counts every device behind one outgoing address.
pub(crate) const GITEE_LIMITED: &str = "Gitee 限制了当前网络的访问";
/// The end of a source's deadline message (update.timedOut).
pub(crate) const TIMED_OUT: &str = "更新检查超时";

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Answer {
    Release(Release),
    NoStableRelease(Source),
}

async fn in_time<T>(
    source: Source,
    deadline: Duration,
    read: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(deadline, read).await.unwrap_or_else(|_| Err(format!("{} {TIMED_OUT}", source.label())))
}

/// The API's answer, or the time until which its quota is exhausted.
async fn ask_github(
    transport: &dyn Transport,
    channel: Channel,
    now: DateTime<Utc>,
) -> Result<Result<Answer, DateTime<Utc>>, String> {
    let api_url = if channel.includes_prerelease() { API_RELEASES } else { API_LATEST };
    let response = transport.send(Request { url: api_url.into(), api: true }).await?;
    if let Some(until) = rate_limited_until(&response, now) {
        return Ok(Err(until));
    }
    if channel == Channel::Stable && response.status == 404 {
        return Ok(Ok(Answer::NoStableRelease(Source::GitHub)));
    }
    if !(200..300).contains(&response.status) {
        return Err(format!("GitHub 更新检查失败（HTTP {}）", response.status));
    }
    let release = if channel.includes_prerelease() {
        pick_github_release(&json_of(response, MAX_RELEASE_LIST_BYTES).await?, channel)?
    } else {
        parse_release_for_channel(&json_of(response, MAX_METADATA_BYTES).await?, Source::GitHub, None, Channel::Stable)?
    };
    Ok(Ok(Answer::Release(release)))
}

async fn read_github(
    transport: &dyn Transport,
    channel: Channel,
    limit: &RateLimit,
    now: DateTime<Utc>,
) -> Result<Answer, String> {
    let until = match limit.until(now) {
        Some(until) => until,
        None => match in_time(Source::GitHub, GITHUB_DEADLINE, ask_github(transport, channel, now)).await? {
            Ok(answer) => return Ok(answer),
            Err(until) => {
                limit.set(until);
                until
            }
        },
    };
    // The fallback has its own deadline, so running out of time keeps the diagnosis too.
    let fallback = async {
        if channel.includes_prerelease() {
            read_github_feed(transport, channel).await
        } else {
            read_github_fallback(transport).await
        }
    };
    // As in HSR, a failed fallback still reports the quota diagnosis and when it ends.
    in_time(Source::GitHub, GITHUB_DEADLINE, fallback).await.map(Answer::Release).map_err(|error| {
        // A proxy that refuses is the cause to solve, and waiting for the quota would not.
        if crate::errors::network::Error::is_code(&error) { return error; }
        let local = until.with_timezone(&chrono::Local).format("%H:%M");
        format!("{QUOTA_EXHAUSTED}（{local} 后恢复），改读更新信息也失败：{error}")
    })
}

/// GitHub's `releases/latest` leaves pre-releases out, so the Beta channel takes
/// the highest version from the release feed and reads that release's update.json.
async fn read_github_feed(transport: &dyn Transport, channel: Channel) -> Result<Release, String> {
    let response = transport.send(Request { url: RELEASE_FEED.into(), api: false }).await?;
    if !(200..300).contains(&response.status) {
        return Err(format!("GitHub 发布订阅读取失败（HTTP {}）", response.status));
    }
    let feed = read_body(response, MAX_RELEASE_LIST_BYTES).await?;
    let tag = newest_feed_tag(&String::from_utf8_lossy(&feed)).ok_or("GitHub 发布订阅里没有可用的发布版本")?;
    if super::manifest::parse_semver(&tag).is_none_or(|version| version < super::current_semver()) {
        return Err("GitHub 发布订阅里的最新发布早于当前版本，无法确认最新测试版".into());
    }
    read_tagged_manifest(transport, Source::GitHub, &tag, channel).await
}

/// The static manifest, with the tag bound across the whole redirect chain.
async fn read_github_fallback(transport: &dyn Transport) -> Result<Release, String> {
    let mut url = MANIFEST_LATEST.to_owned();
    let mut expected: Option<String> = None;
    for _ in 0..=5 {
        if let Some(tag) = manifest_location_tag(&url)? {
            if expected.as_ref().is_some_and(|current| *current != tag) {
                return Err("更新信息跳转改变了发布标签".into());
            }
            expected = Some(tag);
        }
        let response = transport.send(Request { url: url.clone(), api: false }).await?;
        if matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            let next = response.location.as_deref().ok_or("更新跳转缺少目标")?;
            let base = reqwest::Url::parse(&url).map_err(|_| "更新地址无效")?;
            url = base.join(next).map_err(|_| "更新跳转目标无效")?.to_string();
            continue;
        }
        if !(200..300).contains(&response.status) {
            return Err(format!("GitHub 更新信息读取失败（HTTP {}）", response.status));
        }
        // The answer's own tag is checked against the one GitHub redirected to,
        // so a chain that never named a release binds nothing.
        let tag = expected.as_deref().ok_or("更新信息跳转没有经过任何发布标签")?;
        let json = json_of(response, MAX_METADATA_BYTES).await?;
        return parse_release_for_channel(&json, Source::GitHub, Some(tag), Channel::Stable);
    }
    Err("更新跳转次数过多".into())
}

async fn read_gitee(transport: &dyn Transport, channel: Channel, limited: &mut bool) -> Result<Answer, String> {
    let response = transport.send(Request { url: GITEE_RELEASES.into(), api: false }).await?;
    if matches!(response.status, 403 | 429) {
        *limited = true;
        return read_limited_gitee(transport, channel).await.map(Answer::Release);
    }
    if !(200..300).contains(&response.status) {
        return Err(format!("Gitee 更新检查失败（HTTP {}）", response.status));
    }
    let list = json_of(response, MAX_RELEASE_LIST_BYTES).await?;
    let Some((tag, notes)) = pick_gitee_release_for_channel(&list, channel)? else {
        return Ok(Answer::NoStableRelease(Source::Gitee));
    };
    let mut release = read_tagged_manifest(transport, Source::Gitee, &tag, channel).await?;
    // update.json carries the notes from 0.7.1 on; before that only the release list did.
    release.notes = notes_or(release.notes, notes);
    Ok(Answer::Release(release))
}

async fn read_tagged_manifest(transport: &dyn Transport, source: Source, tag: &str, channel: Channel) -> Result<Release, String> {
    let manifest = get_file(transport, &file_url(source, tag, "update.json"), "update.json", source, Some(tag)).await?;
    let json = json_of(manifest, MAX_METADATA_BYTES).await?;
    parse_release_for_channel(&json, source, Some(tag), channel)
}

/// Gitee without its API. `releases/latest` answers for the stable channel but
/// leaves pre-releases out, so the Beta channel reads the release page first.
async fn read_limited_gitee(transport: &dyn Transport, channel: Channel) -> Result<Release, String> {
    if !channel.includes_prerelease() {
        return read_gitee_latest(transport, channel).await;
    }
    match gitee_page_tag(transport).await {
        // The page named the newest release, so nothing older may stand in for it.
        Ok(tag) => read_tagged_manifest(transport, Source::Gitee, &tag, channel).await,
        Err(page) => read_gitee_latest(transport, channel).await.map_err(|error| format!("{page}；{error}")),
    }
}

/// The newest release on Gitee's release page, unless the page cannot be complete.
async fn gitee_page_tag(transport: &dyn Transport) -> Result<String, String> {
    let response = transport.send(Request { url: GITEE_PAGE.into(), api: false }).await?;
    if !(200..300).contains(&response.status) {
        return Err(format!("Gitee 发布页读取失败（HTTP {}）", response.status));
    }
    let page = read_body(response, MAX_RELEASE_LIST_BYTES).await?;
    let tag = newest_page_tag(&String::from_utf8_lossy(&page)).ok_or("Gitee 发布页里没有可用的发布版本")?;
    if super::manifest::parse_semver(&tag).is_none_or(|version| version < super::current_semver()) {
        return Err("Gitee 发布页里的最新发布早于当前版本".into());
    }
    Ok(tag)
}

/// The newest release without the API. It knows one release only, so an answer
/// that leaves the channel's newest version open is an error, not "up to date".
async fn read_gitee_latest(transport: &dyn Transport, channel: Channel) -> Result<Release, String> {
    let response = transport.send(Request { url: GITEE_LATEST.into(), api: false }).await?;
    let (tag, version) = response
        .location
        .as_deref()
        .filter(|_| matches!(response.status, 301 | 302 | 303 | 307 | 308))
        .and_then(gitee_latest_tag)
        .ok_or_else(|| format!("没有得到发布标签（HTTP {}）", response.status))?;
    if channel == Channel::Stable && version.is_prerelease() {
        return Err("最新发布是测试版，无法确认最新正式版".into());
    }
    if channel.includes_prerelease() && !version.is_prerelease() {
        return Err("最新发布是正式版，无法确认最新测试版".into());
    }
    if channel.includes_prerelease() && version < super::current_semver() {
        return Err("最新发布早于当前版本，无法确认最新测试版".into());
    }
    read_tagged_manifest(transport, Source::Gitee, &tag, channel).await
}

async fn read_source(
    transport: &dyn Transport,
    source: Source,
    channel: Channel,
    limit: &RateLimit,
    now: DateTime<Utc>,
) -> Result<Answer, String> {
    if source == Source::GitHub {
        return read_github(transport, channel, limit, now).await;
    }
    // The deadline can drop the fallback before it returns an error.
    let mut gitee_limited = false;
    let answer = in_time(source, GITEE_DEADLINE, read_gitee(transport, channel, &mut gitee_limited)).await;
    if gitee_limited {
        answer.map_err(|error| format!("{GITEE_LIMITED}，不走接口读取也失败：{error}"))
    } else {
        answer
    }
}

/// Picks between the two answers (HSR `Select`): a higher version wins; the
/// same version must have the same installer bytes, or the check fails. A
/// higher version without an installer yields to a lower one that is an
/// update with an installer: that one can be installed.
pub(crate) fn select(first: Result<Answer, String>, second: Option<Result<Answer, String>>) -> Result<Answer, String> {
    use Answer::Release as Found;
    let (a, b) = match (first, second.and_then(Result::ok)) {
        (Ok(Found(a)), Some(Found(b))) => (a, b),
        (Ok(a @ Found(_)), _) => return Ok(a),
        (_, Some(b)) => return Ok(b),
        (first, None) => return first,
    };
    if a.version != b.version {
        let (higher, lower) = if a.version > b.version { (a, b) } else { (b, a) };
        let installable = higher.package.is_none() && lower.package.is_some() && lower.version > super::current_semver();
        return Ok(Found(if installable { lower } else { higher }));
    }
    let (mut kept, other) = match (&a.package, &b.package) {
        (Some(x), Some(y)) if x.size != y.size || x.sha256 != y.sha256 => {
            return Err("GitHub 和 Gitee 上同一版本的安装包不一致，已停止更新".into());
        }
        (None, Some(_)) => (b, a),
        _ => (a, b),
    };
    // A fallback reads update.json only, so the other answer may be the one with notes.
    kept.notes = notes_or(kept.notes, other.notes);
    Ok(Found(kept))
}

fn notes_or(first: Option<String>, second: Option<String>) -> Option<String> {
    first
        .filter(|notes| !notes.trim().is_empty())
        .or_else(|| second.filter(|notes| !notes.trim().is_empty()))
}

/// Runs the check on the Stable channel.
#[cfg(test)]
pub(crate) async fn check(
    transport: &dyn Transport,
    preference: Preference,
    limit: &RateLimit,
    now: DateTime<Utc>,
) -> Result<Answer, String> {
    check_channel(transport, preference, Channel::Stable, None, limit, now).await
}

/// In Auto mode a credible first release gives the other source one more second.
/// A lower answer leaves the other source its original deadline.
pub(crate) async fn check_channel(
    transport: &dyn Transport,
    preference: Preference,
    channel: Channel,
    highest_seen: Option<SemVer>,
    limit: &RateLimit,
    now: DateTime<Utc>,
) -> Result<Answer, String> {
    use futures_util::future::{select as race, Either};
    match preference {
        Preference::GitHub => read_source(transport, Source::GitHub, channel, limit, now).await,
        Preference::Gitee => read_source(transport, Source::Gitee, channel, limit, now).await,
        Preference::Auto => {
            let github = std::pin::pin!(read_source(transport, Source::GitHub, channel, limit, now));
            let gitee = std::pin::pin!(read_source(transport, Source::Gitee, channel, limit, now));
            let (first, other) = match race(github, gitee).await {
                Either::Left((first, other)) => (first, Either::Left(other)),
                Either::Right((first, other)) => (first, Either::Right(other)),
            };
            // A fresh Beta installation may not have recorded its running version yet.
            let floor = match channel {
                Channel::Beta => highest_seen.max(Some(super::current_semver())),
                Channel::Stable => highest_seen,
            };
            let can_finish_early = matches!(&first, Ok(Answer::Release(release))
                if floor.is_none_or(|minimum| release.version >= minimum));
            let second = if can_finish_early {
                tokio::time::timeout(SECOND_ANSWER_WINDOW, other).await.ok()
            } else {
                Some(other.await)
            };
            select(first, second)
        }
    }
}

/// Only a strictly higher version than both the running one and the highest
/// version seen before counts as an update; a lower answer means a source is
/// frozen on an old release.
#[cfg(test)]
pub(crate) fn classify(release: &Release, current: Version, highest_seen: Option<Version>) -> Offer {
    classify_semver(release, SemVer::stable(current), highest_seen.map(SemVer::stable))
}

/// Classifies an offered release against the running build using full SemVer
/// 2.0.0 ordering (`0.7.0-alpha.1 < 0.7.0-beta.1 < 0.7.0-beta.2 < 0.7.0-rc.1 < 0.7.0`).
pub(crate) fn classify_semver(
    release: &Release,
    current: SemVer,
    highest_seen: Option<SemVer>,
) -> Offer {
    if highest_seen.is_some_and(|seen| release.version < seen) {
        Offer::Stale
    } else if release.version > current {
        Offer::Newer
    } else {
        Offer::Current
    }
}

/// Compatibility helper for tests classifying a stable release against a
/// `(base, is_prerelease)` pair.
#[cfg(test)]
pub(crate) fn classify_for_running(
    release: &Release,
    current: Version,
    current_is_prerelease: bool,
    highest_seen: Option<Version>,
) -> Offer {
    let running = if current_is_prerelease {
        SemVer {
            major: current.0,
            minor: current.1,
            patch: current.2,
            pre: Some((super::manifest::PreReleaseStage::Beta, 1)),
        }
    } else {
        SemVer::stable(current)
    };
    classify_semver(release, running, highest_seen.map(SemVer::stable))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Offer {
    Newer,
    Current,
    Stale,
}
