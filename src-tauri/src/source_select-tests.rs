use crate::{models::{Config, Persisted}, source_select::*};
use std::{io::{Read, Write}, net::TcpListener, sync::{Mutex, atomic::{AtomicBool, Ordering}}, thread};

/// A loopback server for the two probe routes. Every connection is answered
/// on its own thread, so one slow route never delays the other.
struct ProbeServer {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

#[derive(Clone, Copy)]
enum Route {
    Status(u16),
    Delay(u16, u64),
    /// Accept and never answer (the connection is held until the server drops).
    Hang,
    /// A 200 HTML page, as a filtering proxy's sign-in page.
    Html,
    Body(&'static str),
    /// This status with `Retry-After` of this many seconds.
    Wait(u16, u64),
}

/// What a successful route answers: a valid version manifest.
const MANIFEST_BODY: &str = r#"{
    "latest":{"release":"1.21","snapshot":"1.21"},
    "versions":[{"id":"1.21","type":"release","url":"https://piston-meta.mojang.com/1.21.json","sha1":"0123456789abcdef0123456789abcdef01234567"}]
}"#;

impl ProbeServer {
    fn new(official: Route, mirror: Route) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, done) = (requests.clone(), stop.clone());
        let worker = thread::spawn(move || {
            let held = Arc::new(Mutex::new(Vec::new()));
            let mut replies = Vec::new();
            while !done.load(Ordering::SeqCst) {
                let Ok((mut socket, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                };
                let (seen, held) = (seen.clone(), held.clone());
                replies.push(thread::spawn(move || {
                    socket.set_nonblocking(false).unwrap();
                    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut received = Vec::new();
                    let mut byte = [0];
                    while received.len() < 8192 && !received.ends_with(b"\r\n\r\n") {
                        if socket.read_exact(&mut byte).is_err() {
                            break;
                        }
                        received.push(byte[0]);
                    }
                    let line = String::from_utf8_lossy(&received).lines().next().unwrap_or_default().to_owned();
                    let route = if line.contains("/official") { official } else { mirror };
                    seen.lock().unwrap().push(line);
                    let (status, headers, body) = match route {
                        Route::Status(status) => (status, String::new(), ""),
                        Route::Delay(status, ms) => {
                            thread::sleep(Duration::from_millis(ms));
                            (status, String::new(), "")
                        }
                        Route::Hang => {
                            held.lock().unwrap().push(socket);
                            return;
                        }
                        Route::Body(body) => (200, String::new(), body),
                        Route::Html => (200, "Content-Type: text/html; charset=utf-8\r\n".into(), "<html><body>Sign in</body></html>"),
                        Route::Wait(status, seconds) => (status, format!("Retry-After: {seconds}\r\n"), ""),
                    };
                    let body = if body.is_empty() && (200..300).contains(&status) { MANIFEST_BODY } else { body };
                    let _ = socket.write_all(
                        format!("HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes(),
                    );
                }));
            }
            for reply in replies {
                let _ = reply.join();
            }
        });
        Self { port, requests, stop, worker: Some(worker) }
    }

    fn resolver(&self) -> impl Fn(&str) -> String + Sync {
        let port = self.port;
        move |url: &str| {
            let route = if url.contains("bmclapi") { "mirror" } else { "official" };
            format!("http://127.0.0.1:{port}/{route}")
        }
    }

    fn requests(&self) -> Vec<String> {
        let mut requests = self.requests.lock().unwrap().clone();
        requests.sort();
        requests
    }
}

impl Drop for ProbeServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Field order matters: the state (and its profile lock) drops before the
/// directory, so the directory can be removed on Windows.
struct Fixture {
    state: LauncherState,
    dir: crate::staging::StagingDirectory,
}

fn fixture(source: &str) -> Fixture {
    let dir = crate::staging::StagingDirectory::create(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/source-select-tests")
            .join(uuid::Uuid::new_v4().to_string()),
    )
    .unwrap();
    let data = Persisted {
        config: Config { download_source: source.into(), ..Config::default() },
        ..Persisted::default()
    };
    let state = LauncherState::test_fixture(dir.path().join("profile"), data, crate::storage::test_client());
    Fixture { state, dir }
}

fn run<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
}

/// A passive caller (no task) with the server's resolver and a fixed clock.
fn passive(fixture: &Fixture, server: &ProbeServer, at: Instant) -> Result<String, String> {
    run(effective_with(&fixture.state, "auto", None, &server.resolver(), || at))
}

fn verdict(fixture: &Fixture) -> Option<Verdict> {
    run(fixture.state.source_verdict.lock()).clone()
}

#[test]
fn u0272_rank_prefers_mirror_only_when_official_fails_or_is_clearly_slower() {
    let at = Instant::now();
    let ms = Duration::from_millis;
    for (official, mirror, mirror_first, conclusive) in [
        (None, Some(ms(200)), true, true),
        (Some(ms(900)), Some(ms(200)), true, true),
        (Some(ms(551)), Some(ms(200)), true, true),
        (Some(ms(550)), Some(ms(200)), false, true),
        (Some(ms(300)), Some(ms(200)), false, true),
        (Some(ms(100)), Some(ms(200)), false, true),
        (Some(ms(100)), None, false, true),
        (None, None, false, false),
    ] {
        let verdict = rank(official, mirror, at);
        assert_eq!((verdict.mirror_first, verdict.conclusive), (mirror_first, conclusive), "{official:?} {mirror:?}");
        assert_eq!(verdict.official_ms, official.map(|value| value.as_millis() as u64));
    }
}

#[test]
fn u0272_probe_targets_are_fixed_trusted_constants() {
    let [official, mirror] = probe_targets().unwrap();
    assert_eq!(official, crate::sources::MANIFEST_URL);
    assert_eq!(mirror, "https://bmclapi2.bangbang93.com/mc/game/version_manifest_v2.json");
    for target in [&official, &mirror] {
        crate::sources::trusted_url(target).unwrap();
    }
}

#[test]
fn u0272_auto_with_unreachable_official_goes_mirror_first_once_per_session() {
    let server = ProbeServer::new(Route::Status(500), Route::Status(200));
    let fixture = fixture("auto");
    let now = Instant::now();
    let first = passive(&fixture, &server, now).unwrap();
    let later = passive(&fixture, &server, now + Duration::from_secs(3600)).unwrap();
    let requests = server.requests();
    let saved = fixture.state.snapshot().unwrap().config.download_source;
    let log = std::fs::read_dir(fixture.dir.path().join("profile/logs"))
        .unwrap()
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
        .collect::<String>();
    assert_eq!((first.as_str(), later.as_str()), ("bmclapi", "bmclapi"));
    assert_eq!(requests.len(), 2, "a conclusive verdict lasts the session: {requests:?}");
    assert_eq!(saved, "auto", "the effective source is never written back");
    assert!(log.contains("下载源自动选择：镜像优先（官方 未响应，镜像 "), "{log}");
    assert!(!log.contains("bangbang93") && !log.contains("mojang") && !log.contains("127.0.0.1"));
}

#[test]
fn u0272_a_slower_but_reachable_official_source_stays_first() {
    let server = ProbeServer::new(Route::Delay(200, 120), Route::Status(200));
    let fixture = fixture("auto");
    assert_eq!(passive(&fixture, &server, Instant::now()).unwrap(), "auto");
    let measured = verdict(&fixture).unwrap();
    let (official, mirror) = (measured.official_ms.unwrap(), measured.mirror_ms.unwrap());
    // The fixture really measured official as slower; the margin keeps it first.
    assert!(official >= 120 && official > mirror, "official {official} ms, mirror {mirror} ms");
}

#[test]
fn aurora_a_quick_official_answer_does_not_wait_for_a_dead_mirror() {
    let server = ProbeServer::new(Route::Status(200), Route::Hang);
    let fixture = fixture("auto");
    // The verdict is timestamped as soon as the probes finish. Exclude
    // runtime setup, logging the decision to disk and runtime shutdown.
    let started = run(async {
        let started = Instant::now();
        assert_eq!(effective_with(&fixture.state, "auto", None, &server.resolver(), Instant::now).await.unwrap(), "auto");
        started
    });
    let measured = verdict(&fixture).unwrap();
    let elapsed = measured.at.duration_since(started);
    assert!(elapsed < MIRROR_GRACE + Duration::from_secs(2), "waited {elapsed:?} for a mirror that cannot change the order");
    assert!(measured.conclusive && !measured.mirror_first && measured.mirror_ms.is_none());
}

#[test]
fn u0272_a_hung_official_probe_times_out_as_unreachable() {
    let server = ProbeServer::new(Route::Hang, Route::Status(200));
    let fixture = fixture("auto");
    let started = Instant::now();
    let resolver = server.resolver();
    let result = run(async {
        tokio::time::timeout(
            PROBE_TIMEOUT + Duration::from_secs(3),
            effective_with(&fixture.state, "auto", None, &resolver, Instant::now),
        )
        .await
    })
    .expect("the per-probe timeout bounds the wait");
    assert_eq!(result.unwrap(), "bmclapi");
    assert!(started.elapsed() >= PROBE_TIMEOUT - Duration::from_millis(200));
}

#[test]
fn a_probe_keeps_a_servers_wait_and_never_probes_a_server_that_asked_to_wait() {
    let official = ProbeServer::new(Route::Wait(429, 60), Route::Wait(429, 60));
    let mirror = ProbeServer::new(Route::Status(500), Route::Status(500));
    let (official_port, mirror_port) = (official.port, mirror.port);
    let resolver = move |url: &str| {
        let port = if url.contains("bmclapi") { mirror_port } else { official_port };
        format!("http://127.0.0.1:{port}/manifest")
    };
    let fixture = fixture("auto");
    let start = Instant::now();
    let first = run(effective_with(&fixture.state, "auto", None, &resolver, || start));
    assert_eq!(first.unwrap(), "auto");
    let wait = crate::request_pacing::cooldown(&format!("http://127.0.0.1:{official_port}")).and_then(|failure| failure.retry_after);
    assert!(wait.is_some_and(|wait| wait > Duration::from_secs(50)), "the metadata request honours the probe's 429: {wait:?}");
    // The inconclusive verdict expired: the next probe leaves the waiting server alone.
    let later = run(effective_with(&fixture.state, "auto", None, &resolver, || start + Duration::from_secs(61)));
    assert_eq!(later.unwrap(), "auto");
    assert_eq!(official.requests().len(), 1);
    assert_eq!(mirror.requests().len(), 2);
}

#[test]
fn a_manifest_redirect_respects_the_destination_cooldown() {
    use crate::parts::range_server::{RangeServer, Scripted};
    use crate::request_pacing::{cooldown, HttpFailure};
    let official = RangeServer::new(vec![Scripted::ok(MANIFEST_BODY.as_bytes(), "test")]);
    let origin = format!("http://{}", official.address);
    HttpFailure { status: 429, retry_after: Some(Duration::from_secs(60)) }.record(&origin, Duration::ZERO);
    let mirror = RangeServer::new(vec![Scripted::status(302).with_headers(vec![("Location", format!("{origin}/official"))])]);
    let client = crate::storage::test_client();
    let url = reqwest::Url::parse(&format!("http://{}/mirror", mirror.address)).unwrap();
    let result = run(probe_manifest(&client, url, PROBE_TIMEOUT));
    assert_eq!(mirror.count(), 1);
    assert_eq!(official.count(), 0, "the redirect destination asked us to wait");
    assert!(result.is_err() && cooldown(&origin).is_some());
}

#[test]
fn a_manifest_redirect_records_the_responding_servers_wait() {
    use crate::parts::range_server::{RangeServer, Scripted};
    use crate::request_pacing::cooldown;
    let official = RangeServer::new(vec![Scripted::status(429).with_headers(vec![("Retry-After", "60".into())])]);
    let origin = format!("http://{}", official.address);
    let mirror = RangeServer::new(vec![Scripted::status(302).with_headers(vec![("Location", format!("{origin}/official"))])]);
    let mirror_origin = format!("http://{}", mirror.address);
    let client = crate::storage::test_client();
    let url = reqwest::Url::parse(&format!("{mirror_origin}/mirror")).unwrap();
    assert!(run(probe_manifest(&client, url, PROBE_TIMEOUT)).is_err());
    assert_eq!(official.count(), 1);
    assert!(cooldown(&origin).and_then(|h| h.retry_after).is_some_and(|t| t > Duration::from_secs(50)));
    assert!(cooldown(&mirror_origin).is_none());
}

#[test]
fn a_probe_requires_a_valid_manifest_even_for_a_json_response() {
    for body in [r#"{"error":"sign in"}"#, "{truncated", r#"{"latest":{},"versions":[]}"#] {
        let server = ProbeServer::new(Route::Body(body), Route::Status(200));
        let fixture = fixture("auto");
        assert_eq!(passive(&fixture, &server, Instant::now()).unwrap(), "bmclapi", "{body}");
        assert!(verdict(&fixture).unwrap().official_ms.is_none());
    }
}

#[test]
fn the_proxy_probe_rejects_an_unlabelled_login_page_and_preserves_auth_errors() {
    use crate::errors::network::Error;
    let server = ProbeServer::new(Route::Body("<html>Sign in</html>"), Route::Status(407));
    let client = crate::storage::test_client();
    let probe = |route| {
        let url = reqwest::Url::parse(&format!("http://127.0.0.1:{}/{route}", server.port)).unwrap();
        run(probe_manifest(&client, url, PROBE_TIMEOUT))
    };
    assert!(matches!(probe("official"), Err(Error::Connection)));
    assert!(matches!(probe("mirror"), Err(Error::Authentication)));
    assert_eq!(server.requests(), ["GET /mirror HTTP/1.1", "GET /official HTTP/1.1"]);
}

#[test]
fn a_server_cooldown_does_not_report_a_broken_proxy() {
    let server = ProbeServer::new(Route::Wait(429, 60), Route::Status(200));
    let client = crate::storage::test_client();
    let url = reqwest::Url::parse(&format!("http://127.0.0.1:{}/official", server.port)).unwrap();
    let first = run(probe_manifest(&client, url.clone(), PROBE_TIMEOUT)).unwrap_err();
    let skipped = run(probe_manifest(&client, url, PROBE_TIMEOUT)).unwrap_err();
    assert_eq!(server.requests().len(), 1);
    assert_eq!(skipped.code(), "proxy.testUnavailable");
    assert_eq!(first, skipped);
    assert!(crate::errors::network::Error::is_code(skipped.code()));
}

#[test]
fn a_change_of_network_settings_discards_the_previous_source_choice() {
    let fixture = fixture("auto");
    let first = ProbeServer::new(Route::Status(500), Route::Status(200));
    assert_eq!(passive(&fixture, &first, Instant::now()).unwrap(), "bmclapi");
    fixture.state.update(|data| {
        data.config.proxy_mode = "none".into();
        Ok(())
    }).unwrap();
    let next = ProbeServer::new(Route::Status(200), Route::Status(500));
    assert_eq!(passive(&fixture, &next, Instant::now()).unwrap(), "auto");
    assert_eq!(next.requests().len(), 2);
}

#[test]
fn an_intercepted_html_page_is_not_a_working_source() {
    let server = ProbeServer::new(Route::Html, Route::Status(200));
    let fixture = fixture("auto");
    assert_eq!(passive(&fixture, &server, Instant::now()).unwrap(), "bmclapi");
    let measured = verdict(&fixture).unwrap();
    assert!(measured.conclusive && measured.official_ms.is_none() && measured.mirror_ms.is_some(), "{measured:?}");
}

#[test]
fn only_an_html_content_type_marks_an_intercepted_answer() {
    let headers = |value: &str| {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(reqwest::header::CONTENT_TYPE, value.parse().unwrap());
        headers
    };
    assert!(html_answer(&headers("text/html; charset=utf-8")));
    assert!(html_answer(&headers("Text/HTML")));
    assert!(!html_answer(&headers("application/json")));
    assert!(!html_answer(&reqwest::header::HeaderMap::new()));
}

#[test]
fn u0272_concurrent_callers_share_one_probe_pair() {
    let server = ProbeServer::new(Route::Status(200), Route::Status(200));
    let fixture = fixture("auto");
    let resolver = server.resolver();
    let results = run(futures_util::future::join_all(
        (0..8).map(|_| effective_with(&fixture.state, "auto", None, &resolver, Instant::now)),
    ));
    assert!(results.iter().all(|result| result.as_deref() == Ok("auto")), "{results:?}");
    assert_eq!(server.requests(), ["GET /mirror HTTP/1.1", "GET /official HTTP/1.1"]);
}

#[test]
fn u0272_official_and_bmclapi_modes_never_probe() {
    let server = ProbeServer::new(Route::Status(200), Route::Status(200));
    let fixture = fixture("official");
    let resolver = server.resolver();
    for configured in ["official", "bmclapi"] {
        for control in [None, Some(&fixture.state.control)] {
            let result = run(effective_with(&fixture.state, configured, control, &resolver, Instant::now));
            assert_eq!(result.unwrap(), configured);
        }
    }
    assert!(server.requests().is_empty());
    assert!(verdict(&fixture).is_none());
}

#[test]
fn u0272_inconclusive_verdict_is_retried_only_by_passive_callers() {
    // A 500 without Retry-After: a 503 would also ask the next probe to wait.
    let server = ProbeServer::new(Route::Status(500), Route::Status(500));
    let fixture = fixture("auto");
    let resolver = server.resolver();
    let start = Instant::now();
    assert_eq!(passive(&fixture, &server, start).unwrap(), "auto");
    assert_eq!(passive(&fixture, &server, start + Duration::from_secs(59)).unwrap(), "auto");
    assert_eq!(server.requests().len(), 2, "still inside the 60 s window");
    // A task (a launch, an install) never waits on a retry, even after it expired.
    let task = run(effective_with(&fixture.state, "auto", Some(&fixture.state.control), &resolver, || {
        start + Duration::from_secs(600)
    }));
    assert_eq!(task.unwrap(), "auto");
    assert_eq!(server.requests().len(), 2, "a task keeps the expired verdict");
    assert_eq!(passive(&fixture, &server, start + Duration::from_secs(61)).unwrap(), "auto");
    assert_eq!(server.requests().len(), 4, "the next passive caller probes again");
}

#[test]
fn u0272_with_effective_source_returns_a_copy_only() {
    let server = ProbeServer::new(Route::Status(500), Route::Status(200));
    let fixture = fixture("auto");
    // Seed the verdict through the resolver path, then use the production entry.
    passive(&fixture, &server, Instant::now()).unwrap();
    let config = fixture.state.snapshot().unwrap().config;
    let effective = run(with_effective_source(&fixture.state, &config)).unwrap();
    assert_eq!(effective.download_source, "bmclapi");
    assert_eq!(fixture.state.snapshot().unwrap().config.download_source, "auto");
    assert_eq!(config.download_source, "auto");
}

#[test]
fn u0272_cancelling_the_task_stops_the_probe_without_a_verdict() {
    let server = ProbeServer::new(Route::Hang, Route::Hang);
    let fixture = fixture("auto");
    let state = &fixture.state;
    let resolver = server.resolver();
    // begin() makes the task the active one, so its signal reaches the probe.
    let task = state.control.begin("install", "1.21.1", "fixture").unwrap();
    let started = Instant::now();
    let result = run(async {
        let probe = effective_with(state, "auto", Some(&state.control), &resolver, Instant::now);
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            state.control.cancel(&task);
        };
        futures_util::future::join(probe, cancel).await.0
    });
    assert!(result.is_err(), "{result:?}");
    assert!(started.elapsed() < PROBE_TIMEOUT, "cancellation, not the probe timeout, ended the wait");
    assert!(verdict(&fixture).is_none(), "a cancelled probe caches nothing");
}

#[test]
fn u0272_a_task_waiting_behind_another_probe_still_cancels() {
    let server = ProbeServer::new(Route::Hang, Route::Hang);
    let fixture = fixture("auto");
    let state = &fixture.state;
    let resolver = server.resolver();
    let started = Instant::now();
    let task = state.control.begin("install", "1.21.1", "fixture").unwrap();
    let result = run(async {
        // A passive probe holds the verdict lock until its 4 s timeout.
        let passive = effective_with(state, "auto", None, &resolver, Instant::now);
        let waiting = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let waiting = effective_with(state, "auto", Some(&state.control), &resolver, Instant::now);
            let cancel = async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                state.control.cancel(&task);
            };
            let (waited, ()) = futures_util::future::join(waiting, cancel).await;
            (waited, started.elapsed())
        };
        futures_util::future::join(passive, waiting).await.1
    });
    assert!(result.0.is_err(), "the waiting task was cancelled: {:?}", result.0);
    assert!(result.1 < PROBE_TIMEOUT, "it did not wait for the other probe: {:?}", result.1);
}

#[test]
fn u0272_a_passive_probe_ignores_an_unrelated_task_finishing() {
    let server = ProbeServer::new(Route::Delay(200, 300), Route::Delay(200, 300));
    let fixture = fixture("auto");
    let state = &fixture.state;
    let resolver = server.resolver();
    let task = state.control.begin("resource", "fixture", "unrelated download").unwrap();
    let result = run(async {
        let probe = effective_with(state, "auto", None, &resolver, Instant::now);
        let finish = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            state.control.finish(&task, None);
        };
        futures_util::future::join(probe, finish).await.0
    });
    assert_eq!(result.unwrap(), "auto");
    assert!(verdict(&fixture).is_some_and(|verdict| verdict.conclusive));
}

#[test]
fn u0272_view_reports_the_preference_and_latencies() {
    let verdict = rank(None, Some(Duration::from_millis(80)), Instant::now());
    assert_eq!(
        serde_json::to_value(view(&verdict)).unwrap(),
        serde_json::json!({"preferred": "mirror", "officialMs": null, "mirrorMs": 80, "conclusive": true})
    );
}

#[test]
fn u0272_every_download_entry_resolves_auto_through_the_session_verdict() {
    let production = |text: &str| {
        let source = crate::storage::executable_source(text);
        source.split("#[cfg(test)]\nmod tests").next().unwrap().to_owned()
    };
    macro_rules! sources {
        ($($file:literal),* $(,)?) => { vec![$(($file, production(include_str!($file)))),*] };
    }
    let mut sources = sources![
        "minecraft.rs", "game_launch.rs", "game_libraries.rs", "installed_versions.rs", "java_runtimes.rs",
        "manifests.rs", "metadata_fetch.rs", "verified_downloads.rs", "version_profiles.rs",
        "loaders.rs", "loader_commands.rs", "loader_installer.rs", "loader_parents.rs", "loader_profiles.rs",
        "loader_versions.rs", "optifine.rs", "authlib_injector.rs", "default_skins.rs", "server_manager.rs",
    ];
    // Takes one function out of a file and hands over its body.
    let mut take = |file: &str, name: &str| {
        let text = &mut sources.iter_mut().find(|(name, _)| *name == file).unwrap().1;
        let start = text.find(name).unwrap_or_else(|| panic!("{file} {name}"));
        let end = start + text[start..].find("\n}").unwrap();
        let body = text[start..end].to_owned();
        text.replace_range(start..end, "");
        body
    };
    // The two operations that pass a config down shadow it with the effective copy first.
    for (file, name) in [
        ("minecraft.rs", "async fn install_with_config("),
        ("java_runtimes.rs", "async fn install_official_java("),
    ] {
        let body = take(file, name);
        let shadow = body.find("let config = &effective;").unwrap();
        assert!(shadow < body.find("download_source").unwrap(), "{name}");
        assert!(body.contains("crate::source_select::with_effective_source(state, config).await?"));
    }
    // Synchronous local library scanning performs no network requests; it only
    // filters which already-cached manifests are trusted for the configured source.
    take("installed_versions.rs", "fn scan_versions_with_data_dir(");
    let body = take("installed_versions.rs", "pub(crate) fn scan_versions_at_root(");
    assert!(body.contains("read_cached_manifests_sync(dir, download_source)"));
    assert!(!body.contains("fetch_") && !body.contains("state.client"));
    for (file, text) in &sources {
        for line in text.lines().filter(|line| line.contains("download_source")) {
            assert!(
                line.contains("crate::source_select::effective_download_source(")
                    || line.contains("crate::source_select::passive_download_source("),
                "{file}: a raw download_source read bypasses the session verdict: {line}"
            );
        }
    }
    // Callers without a task of their own must not tie the probe to another task.
    let passive = |file: &str, function: &str| {
        let text = &sources.iter().find(|(name, _)| *name == file).unwrap().1;
        let start = text.find(function).unwrap();
        let body = &text[start..start + text[start..].find("\n}").unwrap()];
        assert!(body.contains("crate::source_select::passive_download_source("), "{file} {function}");
    };
    passive("manifests.rs", "pub async fn manifest(");
    passive("loader_versions.rs", "pub async fn loader_versions(");
    passive("default_skins.rs", "    let source = crate::source_select::passive_download_source(state, &config.download_source)");
}
